//! The six lights in the original keypad, driven by the TLC59108 on the carrier.
//!
//! What each light shows is decided by the panel host on the button task, and published on
//! [`BUTTON_LIGHTS`]; the rule is [`variegated_menu_content::panel::lights`], where it is tested.
//! This task turns that into brightness, thirty times a second.
//!
//! These lights have one colour, so a light's tone is ignored: what it says is in how it moves.

use defmt;
use embassy_embedded_hal::shared_bus::asynch::i2c::I2cDevice;
use embassy_rp::i2c::{Async, I2c};
use embassy_sync::blocking_mutex::raw::NoopRawMutex;
use embassy_time::{Duration, Instant, Timer};
use num_traits::float::Float;
use variegated_menu_content::panel::lights::{ButtonLight, Effect, BUTTONS};
use variegated_tlc59108::{LedState, Tlc59108};

use crate::menu::BUTTON_LIGHTS;

/// Between two updates. Thirty a second is smooth to the eye.
const UPDATE_INTERVAL: Duration = Duration::from_millis(33);

/// The driver's outputs. The board uses 0-5 for the buttons; 6 and 7 are not connected.
const CHANNELS: usize = 8;

const FULL: u8 = 255;
/// Visible in a kitchen, not annoying in a dark one.
const DIMMED: u8 = 16;
/// The lowest and highest point of a breath, and how long one takes. It never goes dark, so a
/// machine that is on can't be mistaken for one that is off.
const BREATH_LOW: f32 = 6.0;
const BREATH_HIGH: f32 = 160.0;
const BREATH_MS: u64 = 5_000;
/// One blink, on and off.
const BLINK_MS: u64 = 1_000;
/// Each of the four parts of the double flash that says a hold did something.
const FLASH_MS: u64 = 100;

/// The output a button's light is on. They run the other way round: button 1 is on output 5.
const fn channel(button: usize) -> usize {
    BUTTONS - 1 - button
}

/// How bright a light is, `since_ms` after it was given its effect. Breaths run on the clock
/// instead, so that all buttons breathe together whenever each of them started.
fn brightness(effect: Effect, since_ms: u64, now_ms: u64) -> u8 {
    match effect {
        Effect::Off => 0,
        Effect::Dimmed => DIMMED,
        Effect::Solid => FULL,
        Effect::Breathing => {
            let turn = (now_ms % BREATH_MS) as f32 / BREATH_MS as f32;
            let height = (1.0 - (turn * core::f32::consts::TAU).cos()) / 2.0;
            // Squared, because an eye sees the low half of a straight ramp as most of it.
            (BREATH_LOW + (BREATH_HIGH - BREATH_LOW) * height * height) as u8
        }
        Effect::Blinking => {
            if since_ms % BLINK_MS < BLINK_MS / 2 { FULL } else { 0 }
        }
        Effect::HoldRising { ramp_ms } => {
            let ramp_ms = u64::from(ramp_ms.max(1));
            (since_ms.min(ramp_ms) * u64::from(FULL) / ramp_ms) as u8
        }
        Effect::HoldConfirmed => {
            if matches!(since_ms / FLASH_MS, 0 | 2) { FULL } else { 0 }
        }
    }
}

/// Embassy task for the keypad's lights.
#[embassy_executor::task]
pub async fn led_controller_task(
    mut tlc59108: Tlc59108<I2cDevice<'static, NoopRawMutex, I2c<'static, embassy_rp::peripherals::I2C1, Async>>, embassy_time::Delay>,
    checkin: variegated_checkin::CheckinHandle,
) {
    let mut receiver = BUTTON_LIGHTS
        .receiver()
        .expect("the button lights watch has a receiver slot for the LED task");
    let mut lights = [ButtonLight::OFF; BUTTONS];
    // When each light was given its effect.
    let mut since = [0; BUTTONS];
    let mut written = None;

    defmt::info!("LED controller task started");

    loop {
        // Reports that the body ran, which is more than poll-liveness would say: this loop
        // shares I2C1 with the buttons and the LCD, so a wedged bus stops it here.
        checkin.good();

        let now = Instant::now().as_millis();
        if let Some(wanted) = receiver.try_changed() {
            for button in 0..BUTTONS {
                if wanted[button].effect != lights[button].effect {
                    since[button] = now;
                }
            }
            lights = wanted;
        }

        let mut levels = [0; CHANNELS];
        for (button, light) in lights.iter().enumerate() {
            levels[channel(button)] = brightness(light.effect, now.saturating_sub(since[button]), now);
        }

        // A steady light needs writing once.
        if written != Some(levels) {
            match tlc59108.set_all_leds(&levels, &[LedState::Pwm; CHANNELS]).await {
                Ok(()) => written = Some(levels),
                Err(e) => defmt::error!("Failed to update LEDs: {:?}", e),
            }
        }

        Timer::after(UPDATE_INTERVAL).await;
    }
}
