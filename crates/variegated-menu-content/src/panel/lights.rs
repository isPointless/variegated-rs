//! What the light behind each of a panel's six buttons shows.
//!
//! One rule for both kinds of light: the original keypad's single-colour LEDs, and the RGB ones on
//! the EyeSPI HMI board. All six show how the machine is doing, in the way the owner chose under
//! Settings > Advanced. While something runs, the button it belongs to blinks and the others are
//! dark, like on the original machine.
//!
//! The caller measures and this decides. The colours, brightnesses and animation shapes belong to
//! the firmware, which is the only place that knows the LEDs -- a [`Tone`] is a role, not a
//! colour.

use variegated_controller_types::{
    BoilerControlMode, DualBoilerSingleGroupControllerBoilers, MachineMode, OperatorSettings,
    PanelLight, Status,
};

/// Buttons on the panel. Index *n* is button *n + 1*.
pub const BUTTONS: usize = 6;
/// The function buttons, 1-4, run routine slots 0-3 on the idle screen.
pub const FUNCTION_BUTTONS: usize = 4;
/// The button that starts and stops a brew, and opens the menu when held: button 5.
pub const BREW_BUTTON: usize = 4;
/// The water button, which captures the dose when held on the idle screen: button 6.
pub const WATER_BUTTON: usize = 5;

/// Whether the machine can be pulled on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Readiness {
    /// At temperature.
    Ready,
    /// Still heating.
    Heating {
        /// How long until ready, if anything knows.
        eta_seconds: Option<u32>,
    },
}

/// Whether the machine is ready to pull, from its boilers.
///
/// **Every boiler on temperature control, not just the brew one**: a steam boiler still
/// climbing means no steam, and a panel that said READY would be answering a narrower
/// question than the word does.
///
/// This is the moment's answer. The screens and the button lights ask [`ReadinessLatch`],
/// which builds on it so that a hot machine stays hot.
pub fn readiness(status: &Status) -> Readiness {
    /// How far below its setpoint a boiler is still heating rather than ready.
    ///
    /// Two degrees, and asymmetric: a boiler above its setpoint is overshooting, which is what
    /// a PID does on the way to settling, and is not a reason to withhold the word.
    const HEATING_BAND_C: f32 = 2.0;

    let boilers = [
        DualBoilerSingleGroupControllerBoilers::BrewBoiler,
        DualBoilerSingleGroupControllerBoilers::SteamBoiler,
    ];
    let heating = boilers.into_iter().filter_map(|b| status.get_boiler_status(b.as_index())).any(|boiler| {
        matches!(boiler.control_state.mode, BoilerControlMode::Temperature)
            && boiler.temperature.is_some_and(|temperature| {
                temperature < boiler.control_state.values.target_temperature - HEATING_BAND_C
            })
    });

    if heating {
        // No estimate: nothing in the firmware models a boiler's approach, and a number
        // invented here would be read as one that had been measured.
        Readiness::Heating { eta_seconds: None }
    } else {
        Readiness::Ready
    }
}

/// How far below its setpoint the brew boiler has to fall before a hot machine is heating again.
const COOLED_DOWN_BAND_C: f32 = 10.0;

/// Whether the machine is ready, remembered: **once hot, it stays hot.**
///
/// [`readiness`] alone answers "is every boiler within 2 °C of its setpoint right now", and a
/// steam boiler gives up more than that every time the wand is opened. A machine that was
/// warmed up an hour ago is not warming up again because somebody steamed milk, so the
/// lights and the screen stay on "hot" through it.
///
/// It goes back to "heating" in two cases only:
/// - the machine is switched off (or goes to standby), and
/// - the brew boiler is more than 10 °C under its setpoint, which is what a boiler does
///   when its heater has been stopped, for instance by an empty tank.
///
/// Becoming hot asks more than [`readiness`] does: every boiler on temperature control
/// must have a reading. A boiler without one is not heating as far as [`readiness`] can
/// tell, and remembering "hot" from that would keep a machine whose probe answered late
/// on "hot" from cold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadinessLatch {
    hot: bool,
}

impl ReadinessLatch {
    /// Take a new status, and say whether the machine is ready.
    pub fn update(&mut self, status: &Status) -> Readiness {
        if status.mode != MachineMode::On {
            self.hot = false;
            return readiness(status);
        }
        if self.hot && brew_boiler_cooled_down(status) {
            self.hot = false;
        }
        if !self.hot {
            self.hot = readiness(status) == Readiness::Ready && every_controlled_boiler_reads(status);
        }
        if self.hot { Readiness::Ready } else { readiness(status) }
    }
}

/// The brew boiler is on temperature control and more than [`COOLED_DOWN_BAND_C`] under it.
fn brew_boiler_cooled_down(status: &Status) -> bool {
    status
        .get_boiler_status(DualBoilerSingleGroupControllerBoilers::BrewBoiler.as_index())
        .filter(|boiler| matches!(boiler.control_state.mode, BoilerControlMode::Temperature))
        .and_then(|boiler| {
            let target = boiler.control_state.values.target_temperature;
            boiler.temperature.map(|temperature| temperature < target - COOLED_DOWN_BAND_C)
        })
        .unwrap_or(false)
}

/// Every boiler on temperature control has a temperature.
fn every_controlled_boiler_reads(status: &Status) -> bool {
    status
        .boiler_statuses
        .values()
        .filter(|boiler| matches!(boiler.control_state.mode, BoilerControlMode::Temperature))
        .all(|boiler| boiler.temperature.is_some())
}

/// Whether the machine is running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Power {
    /// Off: the machine is not heating.
    Sleep,
    /// On, heating or ready.
    On(Readiness),
}

/// The role a light is playing, which the firmware turns into a colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Tone {
    /// The machine is asleep.
    Sleep,
    /// On and still heating.
    Heating,
    /// On and ready to brew.
    Ready,
    /// The button of whatever is running, which also stops it.
    Stop,
}

/// How a light shows its tone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Effect {
    /// Dark.
    Off,
    /// Steadily lit, faintly.
    Dimmed,
    /// Steadily lit.
    Solid,
    /// Slowly up and down.
    Breathing,
    /// On and off: this button is the one in use.
    Blinking,
    /// A hold is under way: fading up over `ramp_ms`, when the hold fires.
    HoldRising {
        /// How long the hold still has to go, from the moment it was recognised.
        ramp_ms: u16,
    },
    /// The hold just fired: a double flash.
    HoldConfirmed,
}

impl From<PanelLight> for Effect {
    fn from(light: PanelLight) -> Self {
        match light {
            PanelLight::Off => Effect::Off,
            PanelLight::Dimmed => Effect::Dimmed,
            PanelLight::Breathing => Effect::Breathing,
            PanelLight::On => Effect::Solid,
        }
    }
}

/// What one button's light shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ButtonLight {
    /// How.
    pub effect: Effect,
    /// In which role.
    pub tone: Tone,
}

impl ButtonLight {
    /// Dark.
    pub const OFF: ButtonLight = ButtonLight { effect: Effect::Off, tone: Tone::Sleep };
}

/// Where a hold is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum HoldPhase {
    /// Held, and `ramp_ms` from firing.
    Rising {
        /// See [`Effect::HoldRising`].
        ramp_ms: u16,
    },
    /// Fired just now.
    Confirmed,
}

/// A hold that will do something when it fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Hold {
    /// The button being held, 0-5.
    pub button: usize,
    /// How far along.
    pub phase: HoldPhase,
}

/// Everything the lights depend on, resolved by the caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Scene {
    /// Whether the machine is running, and if so whether it is ready.
    pub power: Power,
    /// What the owner chose for each of those.
    pub settings: OperatorSettings,
    /// The button in use, and whether pressing it stops something.
    pub active: Option<(usize, bool)>,
    /// A hold under way or just fired, if it is one that does something.
    pub hold: Option<Hold>,
}

/// The six lights for `scene`.
pub fn button_lights(scene: &Scene) -> [ButtonLight; BUTTONS] {
    let tone = match scene.power {
        Power::On(Readiness::Ready) => Tone::Ready,
        Power::On(Readiness::Heating { .. }) => Tone::Heating,
        Power::Sleep => Tone::Sleep,
    };
    let mut lights = match scene.active {
        // A button in use goes before whatever the settings say, "off" included.
        Some((active, stops)) => core::array::from_fn(|button| {
            if button == active {
                ButtonLight { effect: Effect::Blinking, tone: if stops { Tone::Stop } else { tone } }
            } else {
                ButtonLight::OFF
            }
        }),
        None => {
            let effect = match scene.power {
                Power::Sleep => scene.settings.light_when_off,
                Power::On(Readiness::Heating { .. }) => scene.settings.light_when_heating,
                Power::On(Readiness::Ready) => scene.settings.light_when_hot,
            };
            [ButtonLight { effect: effect.into(), tone }; BUTTONS]
        }
    };
    if let Some(hold) = scene.hold
        && let Some(light) = lights.get_mut(hold.button)
    {
        light.effect = match hold.phase {
            HoldPhase::Rising { ramp_ms } => Effect::HoldRising { ramp_ms },
            HoldPhase::Confirmed => Effect::HoldConfirmed,
        };
        light.tone = tone;
    }
    lights
}

#[cfg(test)]
mod tests {
    use super::*;

    const RESTING: Scene = Scene {
        power: Power::On(Readiness::Ready),
        settings: OperatorSettings {
            light_when_off: PanelLight::Off,
            light_when_heating: PanelLight::Breathing,
            light_when_hot: PanelLight::On,
            ..DEFAULTS
        },
        active: None,
        hold: None,
    };
    const DEFAULTS: OperatorSettings = OperatorSettings {
        boiler_guard: true,
        heat_without_tank: variegated_controller_types::HeatWithoutTank::Hot,
        heat_disabled: false,
        fill_while_dispensing: false,
        light_when_off: PanelLight::Off,
        light_when_heating: PanelLight::Off,
        light_when_hot: PanelLight::Off,
        hot_water_seconds: 12,
        release_idle_scale: true,
        scale_idle_minutes: 3,
    };

    #[test]
    fn all_six_follow_the_setting_for_the_state_the_machine_is_in() {
        let heating = Power::On(Readiness::Heating { eta_seconds: None });
        for (power, effect) in [
            (Power::Sleep, Effect::Off),
            (heating, Effect::Breathing),
            (Power::On(Readiness::Ready), Effect::Solid),
        ] {
            let lights = button_lights(&Scene { power, ..RESTING });
            assert!(lights.iter().all(|light| light.effect == effect), "{power:?}");
        }
    }

    #[test]
    fn the_button_in_use_blinks_alone_whatever_the_settings() {
        let lights = button_lights(&Scene { active: Some((2, true)), ..RESTING });
        for (button, light) in lights.iter().enumerate() {
            let expected = if button == 2 { Effect::Blinking } else { Effect::Off };
            assert_eq!(light.effect, expected, "button {button}");
        }
        assert_eq!(lights[2].tone, Tone::Stop);
    }

    /// A machine that is on, with both boilers on temperature control at these readings.
    fn machine(brew: Option<f32>, steam: Option<f32>) -> Status {
        use variegated_controller_types::{BoilerControlState, BoilerStatus};
        let mut status = Status { mode: MachineMode::On, ..Status::default() };
        for (index, temperature, target) in [(0, brew, 93.0), (1, steam, 120.0)] {
            let mut control_state = BoilerControlState::default();
            control_state.mode = BoilerControlMode::Temperature;
            control_state.values.target_temperature = target;
            let _ = status
                .boiler_statuses
                .insert(index, BoilerStatus { temperature, control_state, ..BoilerStatus::default() });
        }
        status
    }

    const HEATING: Readiness = Readiness::Heating { eta_seconds: None };

    #[test]
    fn once_hot_a_machine_stays_hot_while_steaming() {
        let mut latch = ReadinessLatch::default();
        assert_eq!(latch.update(&machine(Some(60.0), Some(80.0))), HEATING);
        assert_eq!(latch.update(&machine(Some(92.5), Some(119.0))), Readiness::Ready);
        // Steaming pulls the steam boiler well down, and a shot the brew boiler a little.
        assert_eq!(latch.update(&machine(Some(90.0), Some(105.0))), Readiness::Ready);
        assert_eq!(latch.update(&machine(Some(84.0), Some(100.0))), Readiness::Ready);
    }

    #[test]
    fn a_brew_boiler_ten_degrees_under_is_heating_again() {
        let mut latch = ReadinessLatch::default();
        assert_eq!(latch.update(&machine(Some(93.0), Some(120.0))), Readiness::Ready);
        assert_eq!(latch.update(&machine(Some(82.9), Some(120.0))), HEATING);
        // And it needs the 2 °C band again to be hot, not just less than 10 under.
        assert_eq!(latch.update(&machine(Some(88.0), Some(120.0))), HEATING);
        assert_eq!(latch.update(&machine(Some(91.5), Some(120.0))), Readiness::Ready);
    }

    #[test]
    fn switching_off_forgets_that_it_was_hot() {
        let mut latch = ReadinessLatch::default();
        assert_eq!(latch.update(&machine(Some(93.0), Some(120.0))), Readiness::Ready);
        let off = Status { mode: MachineMode::Off, ..machine(Some(93.0), Some(120.0)) };
        latch.update(&off);
        assert_eq!(latch.update(&machine(Some(89.0), Some(110.0))), HEATING);
    }

    #[test]
    fn a_boiler_without_a_reading_does_not_make_it_hot() {
        let mut latch = ReadinessLatch::default();
        assert_eq!(latch.update(&machine(None, Some(120.0))), Readiness::Ready);
        // Shown as ready, as before, but not remembered: the reading that arrives decides.
        assert_eq!(latch.update(&machine(Some(40.0), Some(120.0))), HEATING);
    }

    #[test]
    fn a_hold_shows_on_its_own_button_even_when_the_lights_are_off() {
        let hold = Hold { button: BREW_BUTTON, phase: HoldPhase::Rising { ramp_ms: 950 } };
        let lights = button_lights(&Scene { power: Power::Sleep, hold: Some(hold), ..RESTING });
        assert_eq!(lights[BREW_BUTTON].effect, Effect::HoldRising { ramp_ms: 950 });
        assert_eq!(lights[WATER_BUTTON].effect, Effect::Off);
    }
}
