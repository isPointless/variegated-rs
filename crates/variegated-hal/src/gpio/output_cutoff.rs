//! Switching everything off when the program itself has crashed.
//!
//! A pin keeps its last level for as long as nobody changes it, also when the code that was going
//! to change it is gone. Until the watchdog restarts the chip, which takes seconds, a heater that
//! was on would stay on. So a firmware registers its output pins here once, at start-up, and its
//! crash handler calls [`all_off`] before it does anything else. In normal use nothing here runs.
//!
//! Only for outputs that are off when low.

use core::sync::atomic::{AtomicU32, Ordering};

use embassy_rp::gpio::Pin;
use embassy_rp::pac;
use embassy_rp::Peri;

/// One bit per pin: 0-31, and 32 and up.
static PINS: [AtomicU32; 2] = [AtomicU32::new(0), AtomicU32::new(0)];

/// Have [`all_off`] switch this pin off. Doesn't touch it now.
pub fn register(pin: &Peri<'static, impl Pin>) {
    let pin = pin.pin() as usize;
    PINS[pin / 32].fetch_or(1 << (pin % 32), Ordering::Relaxed);
}

/// Pull every registered pin low, until the chip restarts.
///
/// For a crash handler: it takes no lock, allocates nothing and waits for nothing. The pins are
/// taken away from whatever drove them, the pump's PWM included.
pub fn all_off() {
    for (index, pins) in PINS.iter().enumerate() {
        let pins = pins.load(Ordering::Relaxed);
        // The level first, so that no pin goes high on the way.
        pac::SIO.gpio_out(index).value_clr().write_value(pins);
        pac::SIO.gpio_oe(index).value_set().write_value(pins);
        for pin in (0..32).filter(|pin| pins & (1 << pin) != 0) {
            pac::IO_BANK0.gpio(index * 32 + pin).ctrl().write(|ctrl| {
                ctrl.set_funcsel(pac::io::vals::Gpio0ctrlFuncsel::SIOB_PROC_0 as _);
            });
        }
    }
}
