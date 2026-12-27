//! Whether each heater may run at all.
//!
//! This only says "may". How hard a heater works is the temperature control's business, and the
//! existing limits on temperature, pressure and water level still apply after this.

use variegated_controller_types::HeatWithoutTank;

/// A boiler at least this warm when the machine is switched on is a hot machine, which had water
/// in it moments ago.
pub const HOT_C: f32 = 80.0;

/// What the sensors and settings say now.
#[derive(Clone, Copy, Debug)]
pub struct HeatingInputs {
    pub on: bool,
    /// Emptying or first start. A backflush doesn't stop the heaters.
    pub paused_by_procedure: bool,
    pub disabled: bool,
    /// The first start question is open, or the coffee boiler was found not to be full.
    pub not_filled: bool,
    pub fill_timed_out: bool,
    pub level_probe_bad: bool,
    pub steam_wet: bool,
    /// `None` on a machine without a tank, or on a water line.
    pub tank_empty: Option<bool>,
    pub without_tank: HeatWithoutTank,
    pub brew_temperature: Option<f32>,
    pub steam_temperature: Option<f32>,
}

/// Which heaters may run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeatingPermit {
    pub brew: bool,
    pub steam: bool,
}

#[derive(Clone, Copy, Debug)]
struct SinceOn {
    brew_was_hot: bool,
    steam_was_hot: bool,
    /// No tank and a dry steam boiler: nothing says there is any water in the machine.
    maybe_empty: bool,
    steam_wet_seen: bool,
    tank_seen: bool,
}

/// Remembers how the machine was when it was switched on, which half of these rules are about.
#[derive(Clone, Copy, Debug, Default)]
pub struct HeatingRules {
    since_on: Option<SinceOn>,
}

impl HeatingRules {
    pub fn update(&mut self, inputs: HeatingInputs) -> HeatingPermit {
        if !inputs.on {
            self.since_on = None;
            return HeatingPermit::default();
        }
        // No reading is not hot. A broken sensor must not be what lets a cold boiler heat.
        let hot = |temperature: Option<f32>| temperature.is_some_and(|t| t >= HOT_C);
        let tank_empty = inputs.tank_empty == Some(true);
        let since_on = self.since_on.get_or_insert(SinceOn {
            brew_was_hot: hot(inputs.brew_temperature),
            steam_was_hot: hot(inputs.steam_temperature),
            maybe_empty: tank_empty && !inputs.steam_wet,
            steam_wet_seen: false,
            tank_seen: false,
        });
        since_on.steam_wet_seen |= inputs.steam_wet;
        since_on.tank_seen |= !tank_empty;

        if inputs.paused_by_procedure || inputs.disabled || inputs.not_filled {
            return HeatingPermit::default();
        }

        let tank_allows = |was_hot: bool| match (inputs.tank_empty, inputs.without_tank) {
            (None, _) => true,
            _ if since_on.maybe_empty && !since_on.tank_seen => false,
            (Some(empty), HeatWithoutTank::Off) => !empty,
            // Once a tank has been seen, taking it away doesn't stop a boiler any more.
            (Some(_), HeatWithoutTank::Hot) => was_hot || since_on.tank_seen,
            (Some(_), HeatWithoutTank::On) => true,
        };
        HeatingPermit {
            // The coffee boiler has no level probe. From cold, water in the steam boiler is the
            // best sign there is that the machine has been filled.
            brew: (since_on.brew_was_hot || since_on.steam_wet_seen)
                && tank_allows(since_on.brew_was_hot),
            steam: inputs.steam_wet
                && !inputs.fill_timed_out
                && !inputs.level_probe_bad
                && tank_allows(since_on.steam_was_hot),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: HeatingPermit = HeatingPermit { brew: true, steam: true };
    const NONE: HeatingPermit = HeatingPermit { brew: false, steam: false };

    fn cold() -> HeatingInputs {
        HeatingInputs {
            on: true,
            paused_by_procedure: false,
            disabled: false,
            not_filled: false,
            fill_timed_out: false,
            level_probe_bad: false,
            steam_wet: true,
            tank_empty: Some(false),
            without_tank: HeatWithoutTank::Hot,
            brew_temperature: Some(20.0),
            steam_temperature: Some(20.0),
        }
    }

    fn hot() -> HeatingInputs {
        HeatingInputs { brew_temperature: Some(93.0), steam_temperature: Some(120.0), ..cold() }
    }

    fn first(inputs: HeatingInputs) -> HeatingPermit {
        HeatingRules::default().update(inputs)
    }

    #[test]
    fn a_normal_start_heats_both() {
        assert_eq!(first(cold()), BOTH);
        assert_eq!(first(HeatingInputs { on: false, ..cold() }), NONE);
    }

    #[test]
    fn a_cold_coffee_boiler_waits_for_a_wet_steam_boiler() {
        let mut rules = HeatingRules::default();
        assert_eq!(rules.update(HeatingInputs { steam_wet: false, ..cold() }), NONE);
        assert_eq!(rules.update(cold()), BOTH);
        // Later on a refill only holds the steam heater.
        assert_eq!(
            rules.update(HeatingInputs { steam_wet: false, ..cold() }),
            HeatingPermit { brew: true, steam: false }
        );
    }

    #[test]
    fn a_hot_machine_keeps_heating_without_a_tank_and_a_cold_one_does_not_start() {
        let without = |inputs| HeatingInputs { tank_empty: Some(true), ..inputs };
        assert_eq!(first(without(hot())), BOTH);
        assert_eq!(first(without(cold())), NONE);

        // The check is per boiler.
        let coffee_only = HeatingInputs { brew_temperature: Some(90.0), ..cold() };
        assert_eq!(first(without(coffee_only)), HeatingPermit { brew: true, steam: false });
    }

    #[test]
    fn a_held_back_boiler_starts_once_the_tank_is_there_and_then_keeps_going() {
        let mut rules = HeatingRules::default();
        let without = HeatingInputs { tank_empty: Some(true), ..cold() };
        assert_eq!(rules.update(without), NONE);
        assert_eq!(rules.update(cold()), BOTH);
        assert_eq!(rules.update(without), BOTH);
    }

    #[test]
    fn the_three_settings_without_a_tank() {
        let without = |setting, inputs| {
            first(HeatingInputs { tank_empty: Some(true), without_tank: setting, ..inputs })
        };
        assert_eq!(without(HeatWithoutTank::Off, hot()), NONE);
        assert_eq!(without(HeatWithoutTank::On, cold()), BOTH);
    }

    #[test]
    fn no_tank_and_a_dry_boiler_never_starts_by_itself() {
        let nothing = HeatingInputs {
            tank_empty: Some(true),
            steam_wet: false,
            without_tank: HeatWithoutTank::On,
            ..hot()
        };
        let mut rules = HeatingRules::default();
        assert_eq!(rules.update(nothing), NONE);
        assert_eq!(rules.update(HeatingInputs { steam_wet: true, ..nothing }), NONE);
        assert_eq!(rules.update(HeatingInputs { steam_wet: true, tank_empty: Some(false), ..nothing }), BOTH);
    }

    #[test]
    fn on_a_water_line_the_tank_does_not_matter() {
        assert_eq!(first(HeatingInputs { tank_empty: None, without_tank: HeatWithoutTank::Off, ..cold() }), BOTH);
    }

    #[test]
    fn every_stop_stops() {
        assert_eq!(first(HeatingInputs { disabled: true, ..hot() }), NONE);
        assert_eq!(first(HeatingInputs { not_filled: true, ..hot() }), NONE);
        assert_eq!(first(HeatingInputs { paused_by_procedure: true, ..hot() }), NONE);
        let coffee = HeatingPermit { brew: true, steam: false };
        assert_eq!(first(HeatingInputs { fill_timed_out: true, ..hot() }), coffee);
        assert_eq!(first(HeatingInputs { level_probe_bad: true, ..hot() }), coffee);
    }

    #[test]
    fn a_missing_temperature_is_not_hot() {
        let blind = HeatingInputs { brew_temperature: None, tank_empty: Some(true), ..hot() };
        assert_eq!(first(blind), HeatingPermit { brew: false, steam: true });
    }
}
