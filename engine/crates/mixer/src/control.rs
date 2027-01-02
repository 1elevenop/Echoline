//! The app's half of the mixer.

use crate::meters::Meters;
use crate::mix::Mixer;
use crate::params::{self, Id, ParamError};
use crate::state::{LoadError, State};
use rtrb::{Producer, RingBuffer};
use std::sync::Arc;

/// Checks, stores and sends settings. Never blocks, and never makes the audio wait.
pub struct Controller {
    state: State,
    queue: Producer<(Id, f32)>,
    /// Changes that did not fit in the queue; [`Controller::flush`] sends them.
    waiting: Vec<bool>,
    waiting_count: usize,
    meters: Arc<Meters>,
}

/// Makes a mixer for one sample rate, with `state` already applied.
pub fn create(state: State, rate: f32) -> (Controller, Mixer) {
    let (tx, rx) = RingBuffer::new(8192);
    let meters = Arc::new(Meters::default());
    let mixer = Mixer::new(&state, rate, rx, meters.clone());
    let waiting = vec![false; params::count()];
    (
        Controller {
            state,
            queue: tx,
            waiting,
            waiting_count: 0,
            meters,
        },
        mixer,
    )
}

impl Controller {
    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn meters(&self) -> &Arc<Meters> {
        &self.meters
    }

    pub fn set(&mut self, id: Id, value: f32) -> Result<(), ParamError> {
        let mut changes = Vec::new();
        self.state.set(id, value, |id, _| changes.push(id))?;
        self.send(changes);
        Ok(())
    }

    /// Names a strip or a bus. Control characters are removed and long names are cut.
    pub fn set_label(&mut self, bus: bool, index: usize, label: &str) {
        let labels: &mut [String] = if bus {
            &mut self.state.bus_labels
        } else {
            &mut self.state.strip_labels
        };
        labels[index] = crate::state::clean_label(label);
    }

    /// Sets by name: `Strip[0].Gain`, `Bus[1].mode.Amix`.
    /// The automation limit applies to strip and bus faders, including per-bus layers.
    pub fn set_remote(&mut self, name: &str, value: f32) -> Result<(), ParamError> {
        use crate::P;
        if value > 0.0
            && self.state.get(P::RemoteGainLimit.id(&[])) != 0.0
            && let Some(id) = params::find(name)
            && matches!(params::decode(id).0, P::StripGain | P::BusGain | P::StripLayer)
        {
            return Err(ParamError::Range {
                name: name.into(),
                value,
                min: -60.0,
                max: 0.0,
            });
        }
        self.set_by_name(name, value)
    }

    pub fn set_by_name(&mut self, name: &str, value: f32) -> Result<(), ParamError> {
        if let Some(id) = params::find(name) {
            return self.set(id, value);
        }
        let (id, mode) = params::find_mode(name).ok_or_else(|| ParamError::Unknown(name.into()))?;
        // Switching a mode off means "back to normal", but only if that mode was the active one.
        if value != 0.0 {
            self.set(id, mode)
        } else if self.state.get(id) == mode {
            self.set(id, 0.0)
        } else {
            Ok(())
        }
    }

    pub fn get_by_name(&self, name: &str) -> Result<f32, ParamError> {
        if let Some(id) = params::find(name) {
            return Ok(self.state.get(id));
        }
        let (id, mode) = params::find_mode(name).ok_or_else(|| ParamError::Unknown(name.into()))?;
        Ok(f32::from(u8::from(self.state.get(id) == mode)))
    }

    /// Replaces all settings. On an error the old settings stay.
    pub fn load(&mut self, json: &str) -> Result<(), LoadError> {
        let new = State::from_json(json)?;
        self.replace_state(new);
        Ok(())
    }

    pub fn recall_scene(&mut self, scene: &serde_json::Value) -> Result<(), LoadError> {
        let new = self.state.recall_scene(scene)?;
        self.replace_state(new);
        Ok(())
    }

    fn replace_state(&mut self, new: State) {
        let changes: Vec<Id> = new.changes_from(&self.state).map(|(id, _)| id).collect();
        self.state = new;
        self.send(changes);
    }

    fn send(&mut self, ids: Vec<Id>) {
        for id in ids {
            let w = &mut self.waiting[usize::from(id)];
            if !*w {
                *w = true;
                self.waiting_count += 1;
            }
        }
        self.flush();
    }

    /// Sends changes that are still waiting because the queue was full (the audio stopped, or a
    /// big scene). Call it regularly. Returns how many still wait. Only the newest value is sent.
    pub fn flush(&mut self) -> usize {
        if self.waiting_count > 0 {
            for id in 0..self.waiting.len() {
                if self.waiting[id] {
                    if self.queue.push((id as Id, self.state.get(id as Id))).is_err() {
                        break;
                    }
                    self.waiting[id] = false;
                    self.waiting_count -= 1;
                }
            }
        }
        self.waiting_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_gain_limit_caps_gains_but_not_the_app_or_other_controls() {
        let (mut c, _) = create(State::default(), 48000.0);
        c.set_remote("Strip[0].Gain", 6.0).unwrap(); // off by default
        c.set_by_name("Strip[0].Gain", 0.0).unwrap();

        c.set_by_name("Option.RemoteGainLimit", 1.0).unwrap();
        for name in ["Strip[0].Gain", "Strip[4].GainLayer[2]", "Bus[3].Gain"] {
            let err = c.set_remote(name, 0.5).unwrap_err().to_string();
            assert!(err.contains("between -60 and 0"), "{name}: {err}");
            c.set_remote(name, 0.0).unwrap();
            c.set_remote(name, -30.0).unwrap();
            assert_eq!(c.get_by_name(name).unwrap(), -30.0);
            // The app's own fader is not limited.
            c.set_by_name(name, 6.0).unwrap();
            assert_eq!(c.get_by_name(name).unwrap(), 6.0);
            c.set_by_name(name, 0.0).unwrap();
        }
        // Controls that are not gains keep their own range.
        c.set_remote("Strip[0].Comp", 10.0).unwrap();
        assert_eq!(c.get_by_name("Strip[0].Comp").unwrap(), 10.0);
        assert!(c.set_remote("No[such].Gain", 1.0).is_err());

        c.set_by_name("Option.RemoteGainLimit", 0.0).unwrap();
        c.set_remote("Strip[0].Gain", 6.0).unwrap();
        assert_eq!(c.get_by_name("Strip[0].Gain").unwrap(), 6.0);
    }
}
