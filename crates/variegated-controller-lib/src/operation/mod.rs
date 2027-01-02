//! The rules behind running the machine from its own panel.
//!
//! Nothing in here touches hardware or reads a clock. The controller hands in what the sensors
//! say and what time it is, once per pass of its loop, and gets back what may heat, fill and pump.
//! That is what lets the rules that keep a boiler from running dry be tested on a computer.
//!
//! | module | decides |
//! |---|---|
//! | [`water`] | when the tank counts as empty, and when the steam boiler fills |
//! | [`heating`] | whether each heater may run at all |
//! | [`startup`] | what is asked after a power cut |
//! | [`procedure`] | emptying, backflush and first start, step by step |
//! | [`auto_scale`] | which scale to connect to when none was saved |
//! | [`scale_release`] | when to let go of a scale nobody is using |
//! | [`clock`] | the time set by hand, and the next planned start |
//! | [`volume`] | how much water went in, finer than the flow meter counts |
//! | [`operator`] | all of it together, once per pass |

pub mod auto_scale;
pub mod clock;
pub mod heating;
pub mod operator;
pub mod procedure;
pub mod scale_release;
pub mod startup;
pub mod volume;
pub mod water;

/// No shot runs longer than this, whatever started it.
pub const LONGEST_SHOT_MS: u64 = 120_000;
/// A scheduled switch-off waits until the machine has been left alone this long.
pub const REST_BEFORE_SCHEDULED_OFF_MS: u64 = 60_000;
/// During a shot, no weight for this long means the scale is gone.
pub const SCALE_SILENT_MS: u64 = 1_000;

/// Follows a yes/no reading, but only once it has held for a while. Any change back restarts the
/// wait.
#[derive(Clone, Copy, Debug, Default)]
pub struct Settled {
    state: Option<bool>,
    changing_since: Option<u64>,
}

impl Settled {
    pub const fn new() -> Self {
        Self { state: None, changing_since: None }
    }

    /// `rise` is how long the reading must be `true` before that is believed, `fall` the same for
    /// `false`. The very first reading is believed at once.
    pub fn update(&mut self, now: u64, reading: bool, rise: u64, fall: u64) -> bool {
        let Some(state) = self.state else {
            self.state = Some(reading);
            return reading;
        };
        if state == reading {
            self.changing_since = None;
            return state;
        }
        let since = *self.changing_since.get_or_insert(now);
        if now.saturating_sub(since) >= if reading { rise } else { fall } {
            self.state = Some(reading);
            self.changing_since = None;
            return reading;
        }
        state
    }

    /// Forget everything; the next reading is believed at once.
    pub fn reset(&mut self) {
        *self = Self::new();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_has_to_hold() {
        let mut settled = Settled::new();
        assert!(!settled.update(0, false, 3000, 1000));
        assert!(!settled.update(100, true, 3000, 1000));
        assert!(!settled.update(2900, true, 3000, 1000));
        // One wobble starts the wait again.
        assert!(!settled.update(3000, false, 3000, 1000));
        assert!(!settled.update(3100, true, 3000, 1000));
        assert!(!settled.update(6000, true, 3000, 1000));
        assert!(settled.update(6100, true, 3000, 1000));
        // And the way back takes less time.
        assert!(settled.update(6200, false, 3000, 1000));
        assert!(!settled.update(7200, false, 3000, 1000));
    }
}
