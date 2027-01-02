//! The flow meter's calibration, as the machine is running it.
//!
//! A meter counts pulses; how many of them make a millilitre differs from meter to meter, and
//! the owner measures it. The controller keeps the stored value here and the meter's pulse
//! counter reads it on every conversion, so a new calibration applies at once, without a
//! restart.

use core::sync::atomic::{AtomicU32, Ordering};

/// Pulses per millilitre, shared between the controller that sets it and the counter that uses it.
pub struct FlowMeterCalibration {
    /// `f32` bits. An atomic rather than a mutex: it is read from inside the counter's task on
    /// every sample and written by another task on another core.
    pulses_per_ml: AtomicU32,
    /// What the meter is assumed to do when nobody has calibrated it.
    default_pulses_per_ml: f32,
}

impl FlowMeterCalibration {
    pub const fn new(default_pulses_per_ml: f32) -> Self {
        Self { pulses_per_ml: AtomicU32::new(default_pulses_per_ml.to_bits()), default_pulses_per_ml }
    }

    /// Set from the stored setting, in pulses per litre. `None`, zero or a value that is no
    /// number is the default.
    pub fn set(&self, pulses_per_liter: Option<f32>) {
        let pulses_per_ml = pulses_per_liter
            .map(|per_liter| per_liter / 1000.0)
            .filter(|per_ml| per_ml.is_finite() && *per_ml > 0.0)
            .unwrap_or(self.default_pulses_per_ml);
        self.pulses_per_ml.store(pulses_per_ml.to_bits(), Ordering::Relaxed);
    }

    pub fn pulses_per_ml(&self) -> f32 {
        f32::from_bits(self.pulses_per_ml.load(Ordering::Relaxed))
    }
}
