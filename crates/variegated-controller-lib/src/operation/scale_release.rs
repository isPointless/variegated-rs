//! Letting go of a scale that nobody is using, so that it can switch itself off.
//!
//! A Bluetooth scale stays awake for as long as something is connected to it. When its weight
//! has stayed within a gram and the machine has not been used, both for the time the owner chose,
//! the machine lets go of it. It does not connect again while the scale goes on advertising, or
//! the scale would never get to switch off. Using the machine (a button, a shot, hot water,
//! steam) makes it look for the scale straight away.
//!
//! None of the scales in this firmware has a command to switch it off over Bluetooth, so letting
//! go is all there is.

/// A weight that moves less than this is a scale sitting still.
const STILL_G: f32 = 1.0;

#[derive(Clone, Copy, Debug)]
pub struct ScaleReleaseInputs {
    pub now: u64,
    /// The setting, and the machine being on: while off, every scale is let go anyway.
    pub enabled: bool,
    /// How long both have to be still.
    pub idle_ms: u64,
    pub connected: bool,
    pub weight: Option<f32>,
    /// When the machine was last used, by the operator's count.
    pub last_use: u64,
}

/// See the module documentation.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScaleRelease {
    /// The weight the scale has stayed near, and since when.
    still: Option<(f32, u64)>,
    /// When the scale was let go. It stays let go until the machine is used after that.
    released_at: Option<u64>,
}

impl ScaleRelease {
    /// Whether the scale is to be let go now.
    pub fn update(&mut self, inputs: ScaleReleaseInputs) -> bool {
        let now = inputs.now;
        if !inputs.enabled {
            *self = Self::default();
            return false;
        }
        if let Some(at) = self.released_at {
            if inputs.last_use <= at {
                return true;
            }
            // Used again: look for the scale, and give it the whole time again.
            *self = Self::default();
        }
        let (Some(weight), true) = (inputs.weight, inputs.connected) else {
            self.still = None;
            return false;
        };
        let since = match self.still {
            Some((reference, since)) if (weight - reference).abs() < STILL_G => since,
            _ => {
                self.still = Some((weight, now));
                now
            }
        };
        let idle = |since: u64| now.saturating_sub(since) >= inputs.idle_ms;
        if idle(since) && idle(inputs.last_use) {
            self.released_at = Some(now);
            self.still = None;
            return true;
        }
        false
    }

    /// The scale is let go at the moment.
    pub fn released(&self) -> bool {
        self.released_at.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: u64 = 60_000;

    fn at(now: u64, weight: f32, last_use: u64) -> ScaleReleaseInputs {
        ScaleReleaseInputs {
            now,
            enabled: true,
            idle_ms: 3 * MINUTE,
            connected: true,
            weight: Some(weight),
            last_use,
        }
    }

    #[test]
    fn a_still_scale_on_an_unused_machine_is_let_go_after_the_wait() {
        let mut release = ScaleRelease::default();
        assert!(!release.update(at(0, 0.0, 0)));
        assert!(!release.update(at(2 * MINUTE, 0.4, 0)));
        assert!(!release.update(at(3 * MINUTE - 1, -0.3, 0)));
        assert!(release.update(at(3 * MINUTE, 0.2, 0)));
        // And it stays let go, also once the link has gone.
        let gone = ScaleReleaseInputs { connected: false, weight: None, ..at(4 * MINUTE, 0.0, 0) };
        assert!(release.update(gone));
    }

    #[test]
    fn a_weight_that_moves_starts_the_wait_again() {
        let mut release = ScaleRelease::default();
        release.update(at(0, 0.0, 0));
        assert!(!release.update(at(2 * MINUTE, 18.0, 0)));
        assert!(!release.update(at(4 * MINUTE, 18.2, 0)));
        assert!(release.update(at(5 * MINUTE, 18.4, 0)));
    }

    #[test]
    fn using_the_machine_keeps_the_scale_and_brings_it_back() {
        let mut release = ScaleRelease::default();
        release.update(at(0, 0.0, 0));
        // A button two minutes in: the machine was not left alone long enough.
        assert!(!release.update(at(3 * MINUTE, 0.0, 2 * MINUTE)));
        assert!(release.update(at(5 * MINUTE, 0.0, 2 * MINUTE)));
        // Pressed again: look for it at once.
        let pressed = 6 * MINUTE;
        let gone = ScaleReleaseInputs { connected: false, weight: None, ..at(pressed, 0.0, pressed) };
        assert!(!release.update(gone));
        assert!(!release.released());
    }

    #[test]
    fn switched_off_in_the_settings_it_never_lets_go() {
        let mut release = ScaleRelease::default();
        let off = |now| ScaleReleaseInputs { enabled: false, ..at(now, 0.0, 0) };
        release.update(off(0));
        assert!(!release.update(off(30 * MINUTE)));
    }
}
