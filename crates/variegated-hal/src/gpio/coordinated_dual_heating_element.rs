use alloc::boxed::Box;
use core::sync::atomic::{AtomicBool, Ordering};
use variegated_log::log_info;
use embassy_sync::blocking_mutex::raw::RawMutex;
use embassy_sync::signal::Signal;
use embassy_time::{Duration, Timer};
use embedded_hal::digital::OutputPin;
use variegated_controller_types::HeatingElementContentionStrategy;
use variegated_instrumentation::async_task_loop;
use crate::{DutyCycleType, HeatingElement, WithTask};

/// One heater's output, as the rest of the machine sees it.
///
/// A duty cycle only takes effect when the next cycle starts, seconds later. That is fine for
/// holding a temperature and not for switching off, so permission travels separately: taking it
/// away switches the heater off at once.
pub struct HeaterLine {
    allowed: AtomicBool,
    on: AtomicBool,
}

impl HeaterLine {
    /// Not allowed until somebody says so.
    pub const fn new() -> Self {
        Self { allowed: AtomicBool::new(false), on: AtomicBool::new(false) }
    }

    pub fn allow(&self, allowed: bool) {
        self.allowed.store(allowed, Ordering::Relaxed);
    }

    /// Whether the heater is powered at this moment, pulse by pulse.
    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::Relaxed)
    }

    /// Drive the pin, but never on without permission.
    fn drive(&self, pin: &mut impl OutputPin, on: bool) {
        let on = on && self.allowed.load(Ordering::Relaxed);
        let _ = if on { pin.set_high() } else { pin.set_low() };
        self.on.store(on, Ordering::Relaxed);
    }
}

impl Default for HeaterLine {
    fn default() -> Self {
        Self::new()
    }
}

/// How soon a heater follows a withdrawn permission.
const PERMISSION_INTERVAL: Duration = Duration::from_millis(100);

/// State for coordinating two heating elements
struct CoordinatedState {
    interlock_enabled: bool,
    contention_strategy: HeatingElementContentionStrategy,
    brew_duty_cycle: DutyCycleType,
    steam_duty_cycle: DutyCycleType,
}

impl Default for CoordinatedState {
    fn default() -> Self {
        Self {
            interlock_enabled: false,
            contention_strategy: HeatingElementContentionStrategy::default(),
            brew_duty_cycle: DutyCycleType::OFF,
            steam_duty_cycle: DutyCycleType::OFF,
        }
    }
}

/// Timing schedule for one complete PWM cycle
#[derive(Debug, Clone, Copy)]
struct HeatingSchedule {
    /// Duration to run brew boiler heating element
    brew_duration: Duration,
    /// Duration to run steam boiler heating element
    steam_duration: Duration,
    /// Duration to idle (neither element on)
    idle_duration: Duration,
}

/// Control interface for one heating element in a coordinated pair
/// This implements the HeatingElement trait and can be used like a normal heating element
pub struct CoordinatedDualHeatingElementControl<M: RawMutex + 'static> {
    last_value: DutyCycleType,
    duty_signal: &'static Signal<M, DutyCycleType>,
}

impl<M: RawMutex + 'static> CoordinatedDualHeatingElementControl<M> {
    pub fn new(duty_signal: &'static Signal<M, DutyCycleType>) -> Self {
        CoordinatedDualHeatingElementControl {
            last_value: DutyCycleType::OFF,
            duty_signal,
        }
    }
}

#[async_trait::async_trait]
impl<M: RawMutex + 'static + Sync> HeatingElement for CoordinatedDualHeatingElementControl<M> {
    async fn set_duty_cycle(&mut self, duty_cycle_percent: DutyCycleType) {
        self.last_value = duty_cycle_percent;
        self.duty_signal.signal(duty_cycle_percent);
    }

    async fn get_duty_cycle(&self) -> DutyCycleType {
        self.last_value
    }
}

/// Device that coordinates two heating elements to avoid simultaneous operation
/// This runs as a background task and manages the actual GPIO pins
pub struct CoordinatedDualHeatingElementDevice<O1: OutputPin, O2: OutputPin, M: RawMutex + 'static> {
    brew_output: O1,
    steam_output: O2,
    cycle_duration: Duration,
    brew_duty_signal: &'static Signal<M, DutyCycleType>,
    steam_duty_signal: &'static Signal<M, DutyCycleType>,
    interlock_enabled_signal: &'static Signal<M, bool>,
    contention_strategy_signal: &'static Signal<M, HeatingElementContentionStrategy>,
    brew_line: &'static HeaterLine,
    steam_line: &'static HeaterLine,
    checkin: variegated_checkin::CheckinHandle,
}

/// The longest this device will go without checking in.
///
/// Deliberately far tighter than the loop's own cadence, and tighter than any other slot in
/// this tree. A cycle is seconds long -- three, on the dual boiler -- so one check-in per
/// iteration would mean a row that cannot report a stall until several seconds after it
/// happened. This is the task holding both elements' interlock, and the failure worth
/// catching is it stopping *between* setting a pin high and setting it low again.
const CHECKIN_INTERVAL: Duration = Duration::from_secs(1);

impl<O1: OutputPin, O2: OutputPin, M: RawMutex + 'static> CoordinatedDualHeatingElementDevice<O1, O2, M> {
    pub fn new(
        brew_output: O1,
        steam_output: O2,
        cycle_duration: Duration,
        brew_duty_signal: &'static Signal<M, DutyCycleType>,
        steam_duty_signal: &'static Signal<M, DutyCycleType>,
        interlock_enabled_signal: &'static Signal<M, bool>,
        contention_strategy_signal: &'static Signal<M, HeatingElementContentionStrategy>,
        brew_line: &'static HeaterLine,
        steam_line: &'static HeaterLine,
    ) -> Self {
        CoordinatedDualHeatingElementDevice {
            brew_output,
            steam_output,
            cycle_duration,
            brew_duty_signal,
            steam_duty_signal,
            interlock_enabled_signal,
            contention_strategy_signal,
            brew_line,
            steam_line,
            checkin: variegated_checkin::CheckinHandle::none(),
        }
    }

    /// Report this device's liveness into a check-in slot.
    ///
    /// A caller that sets this must **not** also wrap [`WithTask::task`] in
    /// `variegated_checkin::watch` -- one writer per slot, and the wrapper would report only
    /// once per cycle where this reports every [`CHECKIN_INTERVAL`].
    pub fn with_checkin(mut self, checkin: variegated_checkin::CheckinHandle) -> Self {
        self.checkin = checkin;
        self
    }

    /// Hold both heaters for `duration`, checking in at least every [`CHECKIN_INTERVAL`] and
    /// following a withdrawn permission within [`PERMISSION_INTERVAL`].
    ///
    /// **Against an absolute deadline, not by repeatedly subtracting from a remainder.** The
    /// point of chunking is to look often; the point of the deadline is that chunking must
    /// not change the timing it is chunking. Each pass recomputes the remaining time from
    /// `deadline`, so the wakeups add no cumulative error -- this is a heating element's
    /// on-phase, and drift here is a duty cycle that is not the one the controller asked for.
    async fn hold(&mut self, brew: bool, steam: bool, duration: Duration) {
        let deadline = embassy_time::Instant::now() + duration;
        loop {
            self.checkin.good();
            self.drive(brew, steam);
            let now = embassy_time::Instant::now();
            if now >= deadline {
                return;
            }
            Timer::after((deadline - now).min(PERMISSION_INTERVAL.min(CHECKIN_INTERVAL))).await;
        }
    }

    fn drive(&mut self, brew: bool, steam: bool) {
        self.brew_line.drive(&mut self.brew_output, brew);
        self.steam_line.drive(&mut self.steam_output, steam);
    }

    /// Calculate the heating schedule for coordinated (interlock enabled) operation
    fn calculate_coordinated_schedule(&self, state: &CoordinatedState) -> HeatingSchedule {
        let brew_duty = state.brew_duty_cycle.value() as f32 / 100.0;
        let steam_duty = state.steam_duty_cycle.value() as f32 / 100.0;

        let total_micros = self.cycle_duration.as_micros() as f32;
        let brew_requested = Duration::from_micros((total_micros * brew_duty) as u64);
        let steam_requested = Duration::from_micros((total_micros * steam_duty) as u64);

        // Check if both demands fit within the cycle
        if brew_requested + steam_requested <= self.cycle_duration {
            // No contention - both get what they want
            let idle = self.cycle_duration - brew_requested - steam_requested;
            HeatingSchedule {
                brew_duration: brew_requested,
                steam_duration: steam_requested,
                idle_duration: idle,
            }
        } else {
            // Contention - apply strategy
            let (final_brew, final_steam) = match state.contention_strategy {
                HeatingElementContentionStrategy::BrewPriority => {
                    // Brew gets full request, steam gets remainder (or 0 if brew >= cycle)
                    if brew_requested >= self.cycle_duration {
                        (self.cycle_duration, Duration::from_micros(0))
                    } else {
                        (brew_requested, self.cycle_duration - brew_requested)
                    }
                },
                HeatingElementContentionStrategy::SteamPriority => {
                    // Steam gets full request, brew gets remainder (or 0 if steam >= cycle)
                    if steam_requested >= self.cycle_duration {
                        (Duration::from_micros(0), self.cycle_duration)
                    } else {
                        (self.cycle_duration - steam_requested, steam_requested)
                    }
                },
                HeatingElementContentionStrategy::Proportional => {
                    // Scale both proportionally
                    let total_requested = brew_requested + steam_requested;
                    let scale = self.cycle_duration.as_micros() as f32 / total_requested.as_micros() as f32;
                    let scaled_brew = Duration::from_micros((brew_requested.as_micros() as f32 * scale) as u64);
                    let scaled_steam = Duration::from_micros((steam_requested.as_micros() as f32 * scale) as u64);
                    (scaled_brew, scaled_steam)
                },
            };

            HeatingSchedule {
                brew_duration: final_brew,
                steam_duration: final_steam,
                idle_duration: Duration::from_micros(0),
            }
        }
    }

    /// Calculate the heating schedule for independent (interlock disabled) operation
    /// Both elements run their PWM cycles independently (may overlap)
    fn calculate_independent_schedule(&self, state: &CoordinatedState) -> HeatingSchedule {
        // In independent mode, we run both simultaneously with their requested duty cycles
        // This means they may overlap, which is the whole point of disabling the interlock
        let brew_duty = state.brew_duty_cycle.value() as f32 / 100.0;
        let steam_duty = state.steam_duty_cycle.value() as f32 / 100.0;

        let total_micros = self.cycle_duration.as_micros() as f32;
        let brew_duration = Duration::from_micros((total_micros * brew_duty) as u64);
        let steam_duration = Duration::from_micros((total_micros * steam_duty) as u64);

        // We'll handle independent timing by running both elements in parallel
        // For now, return durations; execution logic will handle overlap
        HeatingSchedule {
            brew_duration,
            steam_duration,
            idle_duration: Duration::from_micros(0),
        }
    }

    /// Execute the heating schedule by controlling the GPIO pins
    async fn execute_coordinated_schedule(&mut self, schedule: &HeatingSchedule) {
        // Sequential execution - no overlap
        if schedule.brew_duration > Duration::from_millis(1) {
            self.hold(true, false, schedule.brew_duration).await;
        }

        if schedule.steam_duration > Duration::from_millis(1) {
            self.hold(false, true, schedule.steam_duration).await;
        }

        if schedule.idle_duration > Duration::from_millis(1) {
            self.hold(false, false, schedule.idle_duration).await;
        }

        // Ensure both are off at end of cycle
        self.drive(false, false);
    }

    /// Execute independent heating schedule where elements can overlap
    async fn execute_independent_schedule(&mut self, schedule: &HeatingSchedule) {
        let brew_wanted = schedule.brew_duration > Duration::from_millis(1);
        let steam_wanted = schedule.steam_duration > Duration::from_millis(1);

        // Track when each element should turn off
        let cycle_start = embassy_time::Instant::now();
        let brew_off_time = cycle_start + schedule.brew_duration;
        let steam_off_time = cycle_start + schedule.steam_duration;
        let cycle_end = cycle_start + self.cycle_duration;

        // Main timing loop - turn off elements as their time expires
        loop {
            // Already a 10 ms loop, so this only has to be in it -- no chunking needed.
            self.checkin.good();

            let now = embassy_time::Instant::now();
            self.drive(brew_wanted && now < brew_off_time, steam_wanted && now < steam_off_time);

            // Check if cycle is complete
            if now >= cycle_end {
                break;
            }

            // Small delay to avoid busy-waiting
            Timer::after(Duration::from_millis(10)).await;
        }

        // A heater at full power runs through into the next cycle.
        self.drive(
            brew_wanted && schedule.brew_duration >= self.cycle_duration,
            steam_wanted && schedule.steam_duration >= self.cycle_duration,
        );
    }
}

impl<O1: OutputPin, O2: OutputPin, M: RawMutex + 'static> WithTask for CoordinatedDualHeatingElementDevice<O1, O2, M> {
    async fn task(&mut self) {
        let mut state = CoordinatedState::default();

        async_task_loop!("CoordinatedDualHeatingElement", None, {
            // 1. Check for configuration updates
            if let Some(enabled) = self.interlock_enabled_signal.try_take() {
                log_info!("Heating element interlock: {}", enabled);
                state.interlock_enabled = enabled;
            }

            if let Some(strategy) = self.contention_strategy_signal.try_take() {
                log_info!("Heating element contention strategy: {:?}", strategy);
                state.contention_strategy = strategy;
            }

            // 2. Check for duty cycle updates
            // Duty cycles are not logged: both reach the host as
            // `BoilerStatus::output`, and logging them here put two lines on the
            // bus on most control iterations. The interlock and contention-strategy
            // changes above are kept -- those are configuration decisions Status
            // does not express.
            if let Some(duty) = self.brew_duty_signal.try_take() {
                if duty != state.brew_duty_cycle {
                    state.brew_duty_cycle = duty;
                }
            }

            if let Some(duty) = self.steam_duty_signal.try_take() {
                if duty != state.steam_duty_cycle {
                    state.steam_duty_cycle = duty;
                }
            }

            // 3. Calculate and execute heating schedule
            if state.interlock_enabled {
                let schedule = self.calculate_coordinated_schedule(&state);
                self.execute_coordinated_schedule(&schedule).await;
            } else {
                let schedule = self.calculate_independent_schedule(&state);
                self.execute_independent_schedule(&schedule).await;
            }
        })
    }
}
