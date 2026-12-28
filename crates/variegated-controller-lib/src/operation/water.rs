//! When the tank counts as empty, and when the steam boiler fills.

use super::Settled;

/// The tank sensor must read empty this long. Water sloshes, and a tank gets lifted for a moment.
pub const TANK_EMPTY_MS: u64 = 3_000;
/// And full again this long.
pub const TANK_REFILLED_MS: u64 = 1_000;
/// The steam boiler must read dry this long before it fills.
pub const FILL_STARTS_MS: u64 = 2_000;
/// And wet this long before filling stops.
pub const FILL_STOPS_MS: u64 = 2_000;
/// Longest a normal fill may pump.
pub const FILL_LIMIT_MS: u64 = 120_000;
/// Longest the fill after a drain or a first start may pump. Any other keeps to the normal limit.
pub const LONG_FILL_LIMIT_MS: u64 = 300_000;

/// Whether the supply tank is empty.
#[derive(Clone, Copy, Debug, Default)]
pub struct TankWatch {
    empty: Settled,
    is_empty: bool,
}

impl TankWatch {
    /// `reads_empty` is `None` on a machine without a tank sensor, which is never empty.
    pub fn update(&mut self, now: u64, reads_empty: Option<bool>) -> bool {
        self.is_empty = match reads_empty {
            Some(empty) => self.empty.update(now, empty, TANK_EMPTY_MS, TANK_REFILLED_MS),
            None => {
                self.empty.reset();
                false
            }
        };
        self.is_empty
    }

    pub fn is_empty(&self) -> bool {
        self.is_empty
    }
}

/// What [`FillControl`] needs to know.
#[derive(Clone, Copy, Debug)]
pub struct FillInputs {
    pub now: u64,
    /// Whether the boiler's level is below its fill threshold. `None` without a reading, and then
    /// nothing fills: a dead sensor must not pump water into a full boiler.
    pub dry: Option<bool>,
    /// Machine on, tank not empty, nothing else in charge of the water.
    pub allowed: bool,
    /// The fill valve is open and the pump runs, right now. A fill waiting for a shot to end
    /// isn't, and that time doesn't count towards the limit.
    pub pumping: bool,
}

/// Keeps the steam boiler full.
#[derive(Clone, Copy, Debug, Default)]
pub struct FillControl {
    dry: Settled,
    filling: bool,
    pumped_ms: u64,
    last: Option<u64>,
    timed_out: bool,
    /// The boiler was emptied, so this fill may take longer.
    long: bool,
}

impl FillControl {
    /// Whether to fill now.
    pub fn update(&mut self, inputs: FillInputs) -> bool {
        let elapsed = self.last.map_or(0, |last| inputs.now.saturating_sub(last));
        self.last = Some(inputs.now);

        let Some(dry) = inputs.dry else {
            self.dry.reset();
            self.filling = false;
            return false;
        };
        let needs_water = self.dry.update(inputs.now, dry, FILL_STARTS_MS, FILL_STOPS_MS);
        if !needs_water {
            self.filling = false;
            self.pumped_ms = 0;
            self.long = false;
            return false;
        }
        if self.filling && inputs.pumping {
            self.pumped_ms += elapsed;
        }
        if self.pumped_ms >= if self.long { LONG_FILL_LIMIT_MS } else { FILL_LIMIT_MS } {
            self.timed_out = true;
        }
        self.filling = inputs.allowed && !self.timed_out;
        self.filling
    }

    /// The boiler did not get full in time. Also keeps its heater off.
    pub fn timed_out(&self) -> bool {
        self.timed_out
    }

    /// The machine was switched off or on: try again.
    pub fn restart(&mut self) {
        self.timed_out = false;
        self.pumped_ms = 0;
        self.filling = false;
        self.dry.reset();
    }

    /// The boiler was emptied, or this is its first fill.
    pub fn expect_long_fill(&mut self) {
        self.long = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(now: u64, dry: bool) -> FillInputs {
        FillInputs { now, dry: Some(dry), allowed: true, pumping: true }
    }

    #[test]
    fn a_short_dry_reading_does_not_start_a_fill() {
        let mut fill = FillControl::default();
        assert!(!fill.update(inputs(0, false)));
        assert!(!fill.update(inputs(100, true)));
        assert!(!fill.update(inputs(2000, true)));
        assert!(fill.update(inputs(2100, true)));
        // It goes on until the level has held.
        assert!(fill.update(inputs(5000, false)));
        assert!(fill.update(inputs(6900, false)));
        assert!(!fill.update(inputs(7000, false)));
    }

    #[test]
    fn a_dead_level_sensor_fills_nothing() {
        let mut fill = FillControl::default();
        assert!(fill.update(inputs(0, true)));
        assert!(!fill.update(FillInputs { dry: None, ..inputs(100, true) }));
    }

    #[test]
    fn only_pumping_counts_towards_the_limit() {
        let mut fill = FillControl::default();
        fill.update(inputs(0, true));
        // A long shot in between.
        for second in 1..=300 {
            assert!(fill.update(FillInputs { pumping: false, ..inputs(second * 1000, true) }));
        }
        for second in 301..420 {
            assert!(fill.update(inputs(second * 1000, true)), "second {second}");
        }
        assert!(!fill.update(inputs(420_000, true)));
        assert!(fill.timed_out());
        // Nothing but switching off and on clears it.
        assert!(!fill.update(inputs(500_000, true)));
        fill.restart();
        assert!(fill.update(inputs(500_100, true)));
    }

    #[test]
    fn an_emptied_boiler_gets_more_time() {
        let mut fill = FillControl::default();
        fill.expect_long_fill();
        for second in 0..300 {
            assert!(fill.update(inputs(second * 1000, true)));
        }
        assert!(!fill.update(inputs(300_000, true)));
    }

    #[test]
    fn a_machine_without_a_tank_sensor_is_never_empty() {
        let mut tank = TankWatch::default();
        assert!(!tank.update(0, None));
        assert!(!tank.update(100, Some(false)));
        assert!(!tank.update(200, Some(true)));
        assert!(tank.update(3200, Some(true)));
        assert!(tank.update(3300, Some(false)));
        assert!(!tank.update(4300, Some(false)));
    }
}
