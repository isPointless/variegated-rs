//! Keeps every stored and received number inside what the machine can stand.
//!
//! Values come from flash that may have been written by another firmware, from web pages, home
//! automation, a cloud service and routines that somebody shared. None of those are trusted to
//! have checked anything. Two rules:
//!
//! - A number that is no number (`NaN`, infinity) is replaced by the machine's own default. It
//!   can't be rounded to anything, and some sums turn it into "full power".
//! - Any other number is moved to the nearest one that is allowed.
//!
//! Applied where the values enter: [`dual_boiler`] on every load of the settings,
//! [`group_values`] and [`boiler_state`] on every command, whoever gave it.

use crate::dual_boiler_config::DualBoilerSingleGroupPersistentConfiguration;
use variegated_controller_types::{
    BoilerConfiguration, BoilerControlState, ControlCurve, FillConfiguration, GroupBrewControlState,
    GroupBrewControlTargetValues, PidParameters, PidTerm, PumpConfiguration,
    WaterLevelType,
};

/// Bar at the group. The pump guard steps in at 11.5, whatever was asked for.
const GROUP_BAR: f32 = 15.0;
/// ml/s. More than the pump can move.
const GROUP_FLOW: f32 = 20.0;
/// Percent, in curves.
const FULL_DUTY: f32 = 100.0;
/// The hottest any boiler may be asked to get. Each machine's own limits are lower.
const BOILER_CELSIUS: f32 = 150.0;
const BOILER_BAR: f32 = 15.0;
/// Larger gains than this mean nothing on a scale of 0-255.
const LARGEST_GAIN: f32 = 100_000.0;
const FULL_LEVEL: WaterLevelType = 100;

/// Hard limits of one boiler. The settings can only be stricter.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ceiling {
    pub temperature: f32,
    pub pressure: f32,
}

/// The GS3's coffee boiler.
pub const COFFEE_BOILER: Ceiling = Ceiling { temperature: 105.0, pressure: 15.0 };
/// The GS3's steam boiler. Its safety valve is there for when this fails, not to work with.
pub const STEAM_BOILER: Ceiling = Ceiling { temperature: 130.0, pressure: 2.0 };

/// `value` if it is usable, moved into `min..=max`.
fn within(value: f32, min: f32, max: f32, otherwise: f32) -> f32 {
    if value.is_finite() { value.max(min).min(max) } else { otherwise }
}

fn limit(value: &mut f32, max: f32, otherwise: f32) {
    *value = within(*value, 0.0, max, otherwise);
}

fn curve(curve: &mut ControlCurve, max: f32, otherwise: ControlCurve) {
    let numbers = [curve.a, curve.b, curve.c, curve.min, curve.max];
    if numbers.iter().any(|number| !number.is_finite()) || curve.min > curve.max {
        *curve = otherwise;
        return;
    }
    limit(&mut curve.min, max, 0.0);
    limit(&mut curve.max, max, max);
}

/// What the group is asked for.
pub fn group_values(values: &mut GroupBrewControlTargetValues) {
    let usual = GroupBrewControlTargetValues::default();
    limit(&mut values.flow_rate, GROUP_FLOW, usual.flow_rate);
    limit(&mut values.pressure, GROUP_BAR, usual.pressure);
    limit(&mut values.output_flow_rate, GROUP_FLOW, usual.output_flow_rate);
    limit(&mut values.max_pressure, GROUP_BAR, usual.max_pressure);
    limit(&mut values.max_group_flow_rate, GROUP_FLOW, usual.max_group_flow_rate);
    limit(&mut values.max_output_flow_rate, GROUP_FLOW, usual.max_output_flow_rate);
    curve(&mut values.flow_rate_curve, GROUP_FLOW, usual.flow_rate_curve);
    curve(&mut values.pressure_curve, GROUP_BAR, usual.pressure_curve);
    curve(&mut values.output_flow_rate_curve, GROUP_FLOW, usual.output_flow_rate_curve);
    curve(&mut values.duty_cycle_curve, FULL_DUTY, usual.duty_cycle_curve);
}

/// The free brewing target that was kept through a power cut.
pub fn free_brew(mut state: GroupBrewControlState) -> GroupBrewControlState {
    group_values(&mut state.values);
    state
}

/// What a boiler is asked for, before it is known which boiler it is. A target that is no number
/// leaves `before` standing.
pub fn boiler_state(state: &mut BoilerControlState, before: BoilerControlState) {
    let values = &mut state.values;
    limit(&mut values.target_temperature, BOILER_CELSIUS, before.values.target_temperature);
    limit(&mut values.target_pressure, BOILER_BAR, before.values.target_pressure);
}

/// Whether these can be worked with: gains that are numbers and push the right way, and limits
/// that leave room between them. The limits themselves may be infinite, which means "none".
pub fn usable_pid(parameters: &PidParameters) -> bool {
    let term = |term: &PidTerm| {
        [term.positive_scale, term.negative_scale]
            .iter()
            .all(|gain| (0.0..=LARGEST_GAIN).contains(gain))
            && term.limits.lower() <= term.limits.upper()
    };
    term(&parameters.kp) && term(&parameters.ki) && term(&parameters.kd)
}

fn pid(parameters: &mut PidParameters, otherwise: PidParameters) {
    if !usable_pid(parameters) {
        *parameters = otherwise;
    }
}

/// How the pump may be driven. A slowest speed above the fastest would be neither.
pub fn pump(configuration: &mut PumpConfiguration) {
    if let (Some(min), Some(max)) = (configuration.min_duty_cycle, configuration.max_duty_cycle)
        && min.value() > max.value()
    {
        configuration.min_duty_cycle = None;
    }
    positive(&mut configuration.tacho_pulses_per_liter, None);
}

/// A calibration: any real, positive number, or what the machine came with.
fn positive(value: &mut Option<f32>, otherwise: Option<f32>) {
    if value.is_some_and(|value| !(value.is_finite() && value > 0.0)) {
        *value = otherwise;
    }
}

/// A water level is a percentage. Above it a boiler never counts as full, and a tank never as
/// anything but empty.
pub fn level(value: &mut Option<WaterLevelType>) {
    *value = value.map(|level| level.min(FULL_LEVEL));
}

fn boiler(configuration: &mut BoilerConfiguration, usual: BoilerConfiguration, ceiling: Ceiling) {
    boiler_state(&mut configuration.control_state, usual.control_state);
    let values = &mut configuration.control_state.values;
    values.target_temperature = values.target_temperature.min(ceiling.temperature);
    values.target_pressure = values.target_pressure.min(ceiling.pressure);
    // Without a maximum stored, the ceiling is the maximum. `None` would mean "no limit".
    let maximum = |value: Option<f32>, ceiling: f32| {
        Some(within(value.unwrap_or(ceiling), 0.0, ceiling, ceiling))
    };
    configuration.max_temperature = maximum(configuration.max_temperature, ceiling.temperature);
    configuration.max_pressure = maximum(configuration.max_pressure, ceiling.pressure);
    pid(&mut configuration.temperature_pid_parameters, usual.temperature_pid_parameters);
    pid(&mut configuration.pressure_pid_parameters, usual.pressure_pid_parameters);
    // A boiler that came with protection against running dry keeps it.
    configuration.minimum_safe_level = configuration.minimum_safe_level.or(usual.minimum_safe_level);
    level(&mut configuration.minimum_safe_level);
    if let Some(FillConfiguration { fill_threshold, pump_configuration }) = &mut configuration.fill_config {
        level(fill_threshold);
        if let Some(configuration) = pump_configuration {
            pump(configuration);
        }
    }
}

/// Everything the GS3 stores as its settings.
pub fn dual_boiler(settings: &mut DualBoilerSingleGroupPersistentConfiguration) {
    let usual = DualBoilerSingleGroupPersistentConfiguration::default();
    boiler(&mut settings.brew_boiler, usual.brew_boiler, COFFEE_BOILER);
    boiler(&mut settings.steam_boiler, usual.steam_boiler, STEAM_BOILER);

    let group = &mut settings.group;
    pid(&mut group.flow_rate_pid_parameters, usual.group.flow_rate_pid_parameters);
    pid(&mut group.output_flow_rate_pid_parameters, usual.group.output_flow_rate_pid_parameters);
    pid(&mut group.pressure_pid_parameters, usual.group.pressure_pid_parameters);
    group_values(&mut group.brew_control_state.values);
    positive(&mut group.flow_sensor_pulses_per_liter, usual.group.flow_sensor_pulses_per_liter);
    for configuration in [&mut group.pump_configuration, &mut settings.water_tap.pump_configuration] {
        if let Some(configuration) = configuration {
            pump(configuration);
        }
    }
    group_values(&mut settings.default_group_brew_control_state.values);
    positive(&mut settings.pump_tacho_pulses_per_liter, usual.pump_tacho_pulses_per_liter);
    level(&mut settings.tank.low_level_warning_threshold);
    level(&mut settings.tank.empty_threshold);
}

/// A value a routine worked out. Sums can go wrong even when all that goes in is right.
pub fn resolved(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use variegated_controller_types::{DutyCycleType, PidLimits};

    #[test]
    fn what_the_machine_came_with_is_left_alone() {
        let usual = DualBoilerSingleGroupPersistentConfiguration::default();
        let mut checked = usual.clone();
        dual_boiler(&mut checked);
        assert_eq!(checked, usual);
    }

    #[test]
    fn settings_from_a_broken_flash_can_not_overheat_a_boiler() {
        let mut settings = DualBoilerSingleGroupPersistentConfiguration::default();
        for boiler in [&mut settings.brew_boiler, &mut settings.steam_boiler] {
            boiler.control_state.values.target_temperature = f32::NAN;
            boiler.control_state.values.target_pressure = 1e30;
            boiler.max_temperature = None;
            boiler.max_pressure = Some(f32::INFINITY);
            boiler.minimum_safe_level = None;
            boiler.temperature_pid_parameters.kp.positive_scale = f32::NAN;
        }
        dual_boiler(&mut settings);
        let usual = DualBoilerSingleGroupPersistentConfiguration::default();
        for (boiler, usual, ceiling) in [
            (settings.brew_boiler, usual.brew_boiler, COFFEE_BOILER),
            (settings.steam_boiler, usual.steam_boiler, STEAM_BOILER),
        ] {
            let values = boiler.control_state.values;
            assert_eq!(values.target_temperature, usual.control_state.values.target_temperature);
            assert_eq!(values.target_pressure, ceiling.pressure);
            assert_eq!(boiler.max_temperature, Some(ceiling.temperature));
            assert_eq!(boiler.max_pressure, Some(ceiling.pressure));
            assert_eq!(boiler.minimum_safe_level, usual.minimum_safe_level);
            assert_eq!(boiler.temperature_pid_parameters, usual.temperature_pid_parameters);
        }
    }

    #[test]
    fn a_stricter_maximum_is_kept() {
        let mut settings = DualBoilerSingleGroupPersistentConfiguration::default();
        settings.steam_boiler.max_temperature = Some(118.0);
        dual_boiler(&mut settings);
        assert_eq!(settings.steam_boiler.max_temperature, Some(118.0));
    }

    #[test]
    fn a_curve_that_is_inside_out_is_replaced() {
        let mut values = GroupBrewControlTargetValues::default();
        values.pressure_curve = ControlCurve { a: 0.0, b: 1.0, c: 0.0, min: 9.0, max: 3.0 };
        values.flow_rate_curve.b = f32::NAN;
        values.duty_cycle_curve.max = 900.0;
        values.pressure = -4.0;
        group_values(&mut values);
        let usual = GroupBrewControlTargetValues::default();
        assert_eq!(values.pressure_curve, usual.pressure_curve);
        assert_eq!(values.flow_rate_curve, usual.flow_rate_curve);
        assert_eq!(values.duty_cycle_curve.max, 100.0);
        assert_eq!(values.pressure, 0.0);
    }

    #[test]
    fn pid_limits_may_be_infinite_but_not_nothing() {
        let good = DualBoilerSingleGroupPersistentConfiguration::default().brew_boiler.temperature_pid_parameters;
        assert!(usable_pid(&good));
        let mut wrong_way = good;
        wrong_way.kp.negative_scale = -1.0;
        assert!(!usable_pid(&wrong_way));
        // Built the way a stored one is: past every check.
        let bytes = postcard::to_allocvec(&(10.0f32, f32::NAN)).unwrap();
        let mut no_number = good;
        no_number.ki.limits = postcard::from_bytes::<PidLimits>(&bytes).unwrap();
        assert!(!usable_pid(&no_number));
    }

    #[test]
    fn the_slowest_speed_is_not_above_the_fastest() {
        let mut configuration = PumpConfiguration {
            min_duty_cycle: Some(DutyCycleType::new(80)),
            max_duty_cycle: Some(DutyCycleType::new(20)),
            tacho_pulses_per_liter: Some(0.0),
            ..PumpConfiguration::default()
        };
        pump(&mut configuration);
        assert_eq!(configuration.min_duty_cycle, None);
        assert_eq!(configuration.tacho_pulses_per_liter, None);
    }
}
