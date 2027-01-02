//! Portable settings for one channel. Device selection, routing and recording stay local.
use crate::params::{self, Id, P};
use crate::{Controller, State};
use std::collections::BTreeMap;

fn fields(bus: bool, index: usize, eq: bool) -> Vec<(String, Id)> {
    let prefix = if bus { "Bus[]" } else { "Strip[]" };
    let limiter = if bus { P::LimTypeOut } else { P::LimTypeIn };
    let mut result = Vec::new();
    for id in 0..params::count() as Id {
        let (p, [i, ..]) = params::decode(id);
        if i != index {
            continue;
        }
        if p == P::PitchRecall {
            continue;
        }
        if p == limiter && !eq {
            result.push(("LimiterType".into(), id));
            continue;
        }
        if !p.family().path.starts_with(prefix)
            || matches!(
                p,
                P::StripBus | P::StripLayer | P::StripSolo | P::BusMonitor | P::StripEqAb | P::BusEqAb
            )
        {
            continue;
        }
        let name = params::name(id);
        let key = name.split_once('.').unwrap().1;
        if !eq || key.starts_with("EQ.") || key.starts_with("EQGain") {
            result.push((key.to_owned(), id));
        }
    }
    // Simple knobs rewrite the detailed settings, so restore them first.
    result.sort_by_key(|(_, id)| !matches!(params::decode(*id).0, P::StripComp | P::StripGate));
    result
}

impl Controller {
    pub fn preset(&self, bus: bool, index: usize, eq: bool) -> BTreeMap<String, f32> {
        fields(bus, index, eq)
            .into_iter()
            .map(|(key, id)| (key, self.state().get(id)))
            .collect()
    }

    pub fn apply_preset(
        &mut self,
        bus: bool,
        index: usize,
        eq: bool,
        settings: Option<&BTreeMap<String, f32>>,
    ) -> Result<(), String> {
        let fields = fields(bus, index, eq);
        if settings.is_some_and(|s| s.len() != fields.len()) {
            return Err("Choose a preset for the same channel type and scope.".into());
        }
        let defaults = State::default();
        let mut updates = Vec::new();
        for (key, id) in fields {
            let value = match settings {
                Some(s) => *s.get(&key).ok_or_else(|| format!("Missing setting {key}."))?,
                None => defaults.get(id),
            };
            params::check(id, value).map_err(|e| e.to_string())?;
            updates.push((id, value));
        }
        for (id, value) in updates {
            self.set(id, value).map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_preserves_routes_and_validates_before_writing() {
        let (mut c, _mix) = crate::create(State::default(), 48000.0);
        c.set_by_name("Strip[0].Comp", 7.0).unwrap();
        c.set_by_name("Strip[0].Comp.Ratio", 6.0).unwrap();
        c.set_by_name("Strip[1].A1", 0.0).unwrap();
        let mut s = c.preset(false, 0, false);
        c.apply_preset(false, 1, false, Some(&s)).unwrap();
        assert_eq!(c.get_by_name("Strip[1].A1").unwrap(), 0.0);
        assert_eq!(c.get_by_name("Strip[1].Comp.Ratio").unwrap(), 6.0);
        let before = c.state().clone();
        s.insert("Gain".into(), 45.0);
        s.insert("Comp".into(), 0.0);
        assert!(c.apply_preset(false, 1, false, Some(&s)).is_err());
        assert!(c.apply_preset(false, 5, false, Some(&s)).is_err());
        assert_eq!(c.state(), &before);
        c.apply_preset(false, 1, false, None).unwrap();
        assert_eq!(c.get_by_name("Strip[1].Comp.Ratio").unwrap(), 1.0);
    }

    #[test]
    fn eq_only_changes_active_memory_and_keeps_fader() {
        let (mut c, _mix) = crate::create(State::default(), 48000.0);
        c.set_by_name("Bus[0].EQ.channel[7].cell[5].gain", -8.0).unwrap();
        c.set_by_name("Bus[7].Gain", -12.0).unwrap();
        c.set_by_name("Bus[7].EQ.AB", 1.0).unwrap();
        let s = c.preset(true, 0, true);
        c.apply_preset(true, 7, true, Some(&s)).unwrap();
        assert_eq!(c.preset(true, 7, true), s);
        assert_eq!(c.get_by_name("Bus[7].Gain").unwrap(), -12.0);
        c.set_by_name("Bus[7].EQ.AB", 0.0).unwrap();
        assert_eq!(c.get_by_name("Bus[7].EQ.channel[7].cell[5].gain").unwrap(), 0.0);
    }
}
