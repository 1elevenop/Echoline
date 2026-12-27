//! ASIO devices (docs/PLAN-M12-ASIO.md). ASIO is a registered trademark of Steinberg Media
//! Technologies GmbH.

pub mod beat;
pub mod session;
#[cfg(windows)]
pub mod win;

use crate::format::Sample;
use echoline_asio_abi::sample_type as t;

/// The format of a channel. `None` = one that the engine does not support.
pub fn sample(asio_type: i32) -> Option<Sample> {
    Some(match asio_type {
        t::INT16 => Sample::Int16,
        t::INT24 => Sample::Int24,
        t::INT32 => Sample::Int32,
        t::FLOAT32 => Sample::Float32,
        t::FLOAT64 => Sample::Float64,
        t::INT32_LOW16 => Sample::Int32Low(16),
        t::INT32_LOW18 => Sample::Int32Low(18),
        t::INT32_LOW20 => Sample::Int32Low(20),
        t::INT32_LOW24 => Sample::Int32Low(24),
        _ => return None,
    })
}

/// The buffer sizes that a driver offers, in frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sizes {
    pub min: i32,
    pub max: i32,
    pub preferred: i32,
    /// The step between two sizes. -1 = each size is twice the one before; 0 = only `preferred`.
    pub granularity: i32,
}

impl Sizes {
    /// The smallest size that is not below `want`, or else the largest one. Without a wish, the
    /// driver's own choice. `None` = the driver's answer makes no sense.
    pub fn choose(&self, want: Option<u32>) -> Option<i32> {
        let (min, max) = (i64::from(self.min), i64::from(self.max));
        if min < 1 || max < min || !(min..=max).contains(&i64::from(self.preferred)) {
            return None;
        }
        let Some(want) = want else { return Some(self.preferred) };
        let want = i64::from(want).clamp(min, max);
        let size = match self.granularity {
            step @ 1.. => {
                let step = i64::from(step);
                min + ((want - min + step - 1) / step).min((max - min) / step) * step
            }
            -1 => {
                let mut size = min;
                while size < want && size * 2 <= max {
                    size *= 2;
                }
                size
            }
            _ => i64::from(self.preferred),
        };
        Some(size as i32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sizes(min: i32, max: i32, preferred: i32, granularity: i32) -> Sizes {
        Sizes {
            min,
            max,
            preferred,
            granularity,
        }
    }

    #[test]
    fn a_buffer_size_is_always_one_that_the_driver_offers() {
        let powers = sizes(64, 2048, 256, -1);
        for (want, size) in [(1, 64), (64, 64), (65, 128), (480, 512), (2048, 2048), (9999, 2048)] {
            assert_eq!(powers.choose(Some(want)), Some(size), "{want}");
        }
        assert_eq!(powers.choose(None), Some(256));
        // The largest size need not be in the row of doubles.
        assert_eq!(sizes(48, 1000, 96, -1).choose(Some(1000)), Some(768));
        let steps = sizes(32, 1000, 480, 32);
        for (want, size) in [(1, 32), (33, 64), (480, 480), (1000, 992), (u32::MAX, 992)] {
            assert_eq!(steps.choose(Some(want)), Some(size), "{want}");
        }
        assert_eq!(sizes(1, i32::MAX, 1, i32::MAX).choose(Some(5)), Some(1));
        assert_eq!(sizes(512, 512, 512, 0).choose(Some(64)), Some(512));
        assert_eq!(sizes(64, 1024, 512, 0).choose(Some(64)), Some(512));
        assert_eq!(sizes(64, 1024, 512, -7).choose(Some(64)), Some(512));
    }

    #[test]
    fn an_impossible_answer_of_a_driver_is_refused() {
        for s in [
            sizes(0, 0, 0, 0),
            sizes(-1, 64, 64, 0),
            sizes(128, 64, 64, -1),
            sizes(64, 128, 256, -1),
            sizes(64, 128, 0, -1),
        ] {
            assert_eq!(s.choose(None), None, "{s:?}");
            assert_eq!(s.choose(Some(64)), None, "{s:?}");
        }
    }

    #[test]
    fn only_formats_that_the_engine_reads_are_accepted() {
        let known: Vec<i32> = (-1..64).filter(|&t| sample(t).is_some()).collect();
        assert_eq!(known, [16, 17, 18, 19, 20, 24, 25, 26, 27]);
    }
}
