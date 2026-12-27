//! Water volume with the pump filling in between the flow meter's pulses.

/// What one pulse stands for until the meter has shown it. The GS3's meter.
const USUAL_PULSE_ML: f32 = 0.36;

/// The flow meter counts in steps of about a third of a millilitre. The pump's speed says what
/// happens between two steps.
///
/// The meter stays the base. What the pump adds is never more than one step and starts at zero
/// again with every pulse, so an error in it cannot add up over a shot.
#[derive(Clone, Copy, Debug)]
pub struct CombinedVolume {
    metered: Option<f32>,
    since_pulse: f32,
    pulse: f32,
    last: Option<u64>,
    shown: f32,
}

impl Default for CombinedVolume {
    fn default() -> Self {
        Self { metered: None, since_pulse: 0.0, pulse: USUAL_PULSE_ML, last: None, shown: 0.0 }
    }
}

impl CombinedVolume {
    /// `flow` is `None` without a usable tacho reading; then this is the meter alone.
    pub fn update(&mut self, now: u64, metered: Option<f32>, flow: Option<f32>) -> Option<f32> {
        let elapsed = self.last.map_or(0, |last| now.saturating_sub(last)) as f32 / 1000.0;
        self.last = Some(now);
        let metered = metered?;
        match self.metered {
            Some(before) if metered == before => {
                self.since_pulse += flow.unwrap_or(0.0).max(0.0) * elapsed;
            }
            Some(before) if metered > before => {
                self.since_pulse = 0.0;
                // Several pulses can land in one pass; the smallest step seen is one of them.
                self.pulse = self.pulse.min(metered - before).max(0.05);
            }
            // The first reading, or a counter that started over.
            _ => {
                self.since_pulse = 0.0;
                self.shown = metered;
            }
        }
        self.metered = Some(metered);
        let between = if flow.is_some() { self.since_pulse.min(self.pulse) } else { 0.0 };
        // Never backwards, also when the pump claimed slightly more than the pulse then brought.
        self.shown = self.shown.max(metered + between);
        Some(self.shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pump_fills_in_between_pulses_and_never_runs_ahead_of_one() {
        let mut volume = CombinedVolume::default();
        assert_eq!(volume.update(0, Some(10.0), Some(2.0)), Some(10.0));
        let between = volume.update(100, Some(10.0), Some(2.0)).unwrap();
        assert!((between - 10.2).abs() < 0.001);
        // A meter that stopped counting holds the total within one pulse.
        let stuck = volume.update(5_000, Some(10.0), Some(2.0)).unwrap();
        assert!((stuck - 10.36).abs() < 0.001);
        assert!((volume.update(5_100, Some(10.36), Some(2.0)).unwrap() - 10.36).abs() < 0.001);
    }

    #[test]
    fn without_a_tacho_it_is_the_meter() {
        let mut volume = CombinedVolume::default();
        volume.update(0, Some(5.0), None);
        assert_eq!(volume.update(1_000, Some(5.0), None), Some(5.0));
        assert_eq!(volume.update(2_000, None, None), None);
    }

    #[test]
    fn it_never_goes_back_unless_the_counter_does() {
        let mut volume = CombinedVolume::default();
        volume.update(0, Some(10.0), Some(3.0));
        let ahead = volume.update(100, Some(10.0), Some(3.0)).unwrap();
        assert!(volume.update(200, Some(10.1), Some(3.0)).unwrap() >= ahead);
        assert_eq!(volume.update(300, Some(0.0), Some(3.0)), Some(0.0));
    }
}
