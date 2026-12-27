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
    BoilerControlMode, DualBoilerSingleGroupControllerBoilers, OperatorSettings, PanelLight, Status,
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
/// question than the word does. One function, so the GS3's screen and its button lights --
/// which both ask -- cannot give two answers.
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

    #[test]
    fn a_hold_shows_on_its_own_button_even_when_the_lights_are_off() {
        let hold = Hold { button: BREW_BUTTON, phase: HoldPhase::Rising { ramp_ms: 950 } };
        let lights = button_lights(&Scene { power: Power::Sleep, hold: Some(hold), ..RESTING });
        assert_eq!(lights[BREW_BUTTON].effect, Effect::HoldRising { ramp_ms: 950 });
        assert_eq!(lights[WATER_BUTTON].effect, Effect::Off);
    }
}
