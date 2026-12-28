//! The last word on the pump and the group valve.
//!
//! Everything that opens the group or runs the pump -- a shot, a backflush, hot water, a boiler
//! fill, a service action, a command from the web page -- ends up as one set of wanted outputs.
//! [`PumpGuard::step`] turns that into the outputs that are actually switched. Because there is
//! only one such place, a rule written here holds for everything, including what is added later.
//!
//! # Why the group needs guarding at all
//!
//! On a machine whose group restrictor was removed, group and coffee boiler are wide open to
//! each other. Open the group without the pump running and the boiler empties itself as steam,
//! even at 93 °C. And during a backflush the exhaust is dirty: water may leave the boiler, never
//! enter it. So the group opens only when the pump is turning and, below 1 bar, only once there
//! is pressure behind it.
//!
//! Closing is the same rule the other way round: the group shuts first, or together with the pump,
//! never after it. That way water only ever flows out of the boiler past the group valve. A pump
//! that stops first leaves a moment in which it can come back in.
//!
//! # Time
//!
//! In milliseconds passed in by the caller, so the rules can be tested without a clock.

/// The pump runs on 0-255 here, the scale the hardware takes.
const FULL: u32 = 255;

/// Tacho speed at which the pump counts as moving water.
///
/// An estimate: 1.5 ml/s without counter-pressure, about nothing against 0.7 bar.
pub const MIN_RPM: f32 = 300.0;
/// Below this boiler pressure the group waits for pressure as well as for the pump.
pub const LOW_PRESSURE_BAR: f32 = 1.0;
/// From this pressure on the group opens together with the pump.
pub const HIGH_PRESSURE_BAR: f32 = 3.0;
/// How long the pump may take to reach [`MIN_RPM`] once the group is already open.
pub const SPIN_UP_MS: u64 = 1_000;
/// How long the group may wait before the attempt is given up.
///
/// Long, because a shot that begins with a low pressure or flow builds the first bar slowly. The
/// group is still shut while it waits.
pub const OPEN_TIMEOUT_MS: u64 = 10_000;
/// From this boiler pressure on, the pump stops at the same moment the group closes.
///
/// There is enough pressure behind the valve to keep the water moving outwards while it shuts, and
/// a pump that kept going would only push it up further.
pub const STOP_TOGETHER_BAR: f32 = 4.0;
/// Below [`STOP_TOGETHER_BAR`] the pump keeps running this long after the group has closed.
pub const PUMP_TAIL_MS: u64 = 200;
/// How long the tacho must stay under [`MIN_RPM`] before an open group closes.
///
/// Two readings. The tacho is an average over 0.2 s, so one low value can be a counting artefact.
pub const SLOW_CONFIRM_MS: u64 = 200;
/// Slowest pump command while the group is open or waiting to open: 15%, by calculation 570 rpm.
///
/// Well above [`MIN_RPM`], so that a shot asking for very little is not mistaken for a pump that
/// slowed down. Slower could also never build the first bar.
pub const MIN_GROUP_DUTY: u8 = (FULL * 15).div_ceil(100) as u8;

/// The pump stops here in every mode. The manual's limit is 12 bar.
pub const MAX_PRESSURE_BAR: f32 = 11.5;
/// How long pressure left over from heating may escape before it counts against the pump.
pub const PRESSURE_GRACE_MS: u64 = 1_000;
/// Commands below this may leave the pump standing still without anything being wrong.
pub const STALL_DUTY: u8 = (FULL * 10 / 100) as u8;
/// How long a commanded pump may show no speed.
pub const STALL_MS: u64 = 2_000;
/// Anything under this is a pump standing still.
const STALLED_RPM: f32 = 30.0;

/// What is asked for, and what comes out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Outputs {
    /// Pump command, 0-255.
    pub pump: u8,
    /// The group valve.
    pub group: bool,
    /// The hot water valve.
    pub water: bool,
    /// The steam boiler's fill valve.
    pub fill: bool,
}

/// What the sensors say.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Readings {
    /// Pump speed. `None` when the tacho is not answering, which counts as standing still.
    pub rpm: Option<f32>,
    /// Coffee boiler pressure. `None` counts as no pressure when deciding to open the group.
    pub pressure: Option<f32>,
}

/// Which rules apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rules {
    /// The user's `BOILER GUARD` setting.
    pub guard_group: bool,
    /// Whether this machine has a pump tacho at all. Without one the group could never open and
    /// every pump would look stalled, so both rules that need it are off.
    pub has_tacho: bool,
    /// A cold coffee boiler is being filled, so the group need not wait for pressure.
    ///
    /// An empty boiler cannot build any: its air has to leave through the group first. And water
    /// this cold does not turn to steam when the group opens, which is what the wait is for. The
    /// pump must still turn.
    pub cold_fill: bool,
}

/// Why the pump was stopped. Latched until whatever asked for it lets go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Fault {
    /// Commanded, and not turning.
    PumpStopped,
    /// [`MAX_PRESSURE_BAR`] was reached with the pump running.
    OverPressure,
    /// The pump turns, and the boiler did not reach [`LOW_PRESSURE_BAR`] in time.
    NoPressure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Group {
    Closed,
    /// Pump running, valve shut, waiting for the conditions.
    Waiting { since: u64 },
    /// Valve open. `proven` once the tacho has shown [`MIN_RPM`].
    Open { since: u64, proven: bool, slow_since: Option<u64> },
    /// Valve shut, pump still running for [`PUMP_TAIL_MS`].
    Closing { since: u64 },
}

/// See the module documentation.
#[derive(Debug, Clone)]
pub struct PumpGuard {
    group: Group,
    fault: Option<Fault>,
    /// The pump command given last, which is the one to keep up while the group closes.
    pump: u8,
    /// When the pump was last switched on, for the stall and pressure rules.
    pump_since: Option<u64>,
    /// Since when a commanded pump has shown no speed.
    stalled_since: Option<u64>,
}

impl Default for PumpGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl PumpGuard {
    /// Everything shut and off.
    pub const fn new() -> Self {
        Self { group: Group::Closed, fault: None, pump: 0, pump_since: None, stalled_since: None }
    }

    /// The fault holding everything off, if any.
    pub fn fault(&self) -> Option<Fault> {
        self.fault
    }

    /// Whether the group valve is open. False while waiting for pressure.
    pub fn group_open(&self) -> bool {
        matches!(self.group, Group::Open { .. })
    }

    /// Decide this moment's outputs.
    ///
    /// Call it whenever a request changes and at least every 100 ms, because half of what it
    /// watches for is something *not* happening.
    pub fn step(&mut self, now: u64, wanted: Outputs, readings: Readings, rules: Rules) -> Outputs {
        let pumping_wanted = wanted.pump > 0 || wanted.group;

        // A fault holds until the request that led to it is withdrawn. Clearing it any sooner
        // would start the same pump again a tenth of a second later.
        if self.fault.is_some() && !pumping_wanted {
            self.fault = None;
        }
        let wanted = if self.fault.is_some() { Outputs::default() } else { wanted };

        let guarded = rules.guard_group && rules.has_tacho;
        let mut out = if guarded || matches!(self.group, Group::Closing { .. }) {
            self.step_group(now, wanted, readings, rules.cold_fill)
        } else {
            // Kept in step so that switching the guard on mid-shot finds the group open.
            self.group = match (wanted.group, self.group) {
                (false, _) => Group::Closed,
                (true, open @ Group::Open { .. }) => open,
                (true, _) => Group::Open { since: now, proven: false, slow_since: None },
            };
            wanted
        };

        self.watch_pump(now, &mut out, readings, rules);

        if self.fault.is_some() {
            // Everything at once. A pump that failed, or that went over the limit, is not one to
            // keep running for a moment longer.
            self.group = Group::Closed;
            out = Outputs::default();
        }
        self.pump = out.pump;
        self.pump_since = match (out.pump > 0, self.pump_since) {
            (true, Some(since)) => Some(since),
            (true, None) => Some(now),
            (false, _) => None,
        };
        out
    }

    fn step_group(&mut self, now: u64, wanted: Outputs, readings: Readings, cold_fill: bool) -> Outputs {
        // No reading counts as enough pressure: without one there is no telling what a pump behind
        // a closed valve is doing.
        let stop_together = readings.pressure.is_none_or(|pressure| pressure >= STOP_TOGETHER_BAR);

        // Until the pump has stopped, nothing new is served, not even a new shot.
        if let Group::Closing { since } = self.group {
            if !stop_together && now.saturating_sub(since) < PUMP_TAIL_MS {
                return Outputs { pump: self.pump, ..Outputs::default() };
            }
            self.group = Group::Closed;
        }

        if !wanted.group {
            if !self.group_open() {
                self.group = Group::Closed;
                return wanted;
            }
            if stop_together {
                self.group = Group::Closed;
                return Outputs::default();
            }
            self.group = Group::Closing { since: now };
            return Outputs { pump: self.pump, ..Outputs::default() };
        }

        if self.group == Group::Closed {
            self.group = Group::Waiting { since: now };
        }

        let rpm = readings.rpm.unwrap_or(0.0);
        let pressure = readings.pressure.unwrap_or(0.0);
        let turning = rpm >= MIN_RPM;

        if let Group::Waiting { since } = self.group {
            let enough = cold_fill || pressure >= LOW_PRESSURE_BAR;
            if pressure >= HIGH_PRESSURE_BAR || (turning && enough) {
                self.group = Group::Open { since: now, proven: turning, slow_since: None };
            } else if now.saturating_sub(since) >= OPEN_TIMEOUT_MS {
                self.fault = Some(if turning { Fault::NoPressure } else { Fault::PumpStopped });
                return Outputs::default();
            } else {
                return Outputs { pump: wanted.pump.max(MIN_GROUP_DUTY), ..Outputs::default() };
            }
        }

        if let Group::Open { since, proven, slow_since } = self.group {
            let slow_since = if turning { None } else { Some(slow_since.unwrap_or(now)) };
            let too_slow = match slow_since {
                None => false,
                Some(slow) if proven => now.saturating_sub(slow) >= SLOW_CONFIRM_MS,
                Some(_) => now.saturating_sub(since) >= SPIN_UP_MS,
            };
            if too_slow {
                self.fault = Some(Fault::PumpStopped);
                return Outputs::default();
            }
            self.group = Group::Open { since, proven: proven || turning, slow_since };
        }

        Outputs { pump: wanted.pump.max(MIN_GROUP_DUTY), group: true, water: false, fill: false }
    }

    /// The two pump rules that hold whatever the pump is feeding.
    fn watch_pump(&mut self, now: u64, out: &mut Outputs, readings: Readings, rules: Rules) {
        let running_for = self.pump_since.map_or(0, |since| now.saturating_sub(since));

        if out.pump > 0
            && running_for >= PRESSURE_GRACE_MS
            && readings.pressure.is_some_and(|pressure| pressure >= MAX_PRESSURE_BAR)
        {
            self.fault = Some(Fault::OverPressure);
        }

        let stalled = rules.has_tacho
            && out.pump >= STALL_DUTY
            && readings.rpm.unwrap_or(0.0) < STALLED_RPM;
        self.stalled_since = if stalled { Some(self.stalled_since.unwrap_or(now)) } else { None };
        if self.stalled_since.is_some_and(|since| now.saturating_sub(since) >= STALL_MS) {
            self.stalled_since = None;
            self.fault = Some(Fault::PumpStopped);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: Rules = Rules { guard_group: true, has_tacho: true, cold_fill: false };
    const OFF: Rules = Rules { guard_group: false, has_tacho: true, cold_fill: false };
    const COLD_FILL: Rules = Rules { guard_group: true, has_tacho: true, cold_fill: true };
    const SHOT: Outputs = Outputs { pump: 100, group: true, water: false, fill: false };

    fn read(rpm: f32, pressure: f32) -> Readings {
        Readings { rpm: Some(rpm), pressure: Some(pressure) }
    }

    /// Run at the control loop's own pace.
    fn run(guard: &mut PumpGuard, from: u64, to: u64, wanted: Outputs, readings: Readings, rules: Rules) -> Outputs {
        let mut out = Outputs::default();
        let mut now = from;
        while now <= to {
            out = guard.step(now, wanted, readings, rules);
            // The rule all others serve.
            if rules.guard_group && rules.has_tacho && out.group {
                assert!(out.pump > 0, "group open without pump at {now}");
            }
            now += 100;
        }
        out
    }

    #[test]
    fn a_cold_boiler_needs_pressure_and_speed() {
        let mut guard = PumpGuard::new();
        assert!(!run(&mut guard, 0, 500, SHOT, read(600.0, 0.5), ON).group);
        assert!(!run(&mut guard, 600, 700, SHOT, read(200.0, 1.2), ON).group);
        assert!(run(&mut guard, 800, 800, SHOT, read(600.0, 1.0), ON).group);
    }

    #[test]
    fn an_empty_cold_boiler_can_be_filled_without_pressure() {
        let mut guard = PumpGuard::new();
        // The pump still comes first ...
        assert!(!run(&mut guard, 0, 500, SHOT, read(200.0, 0.0), COLD_FILL).group);
        // ... and then the air may leave, for as long as it takes.
        assert!(run(&mut guard, 600, 60_000, SHOT, read(800.0, 0.0), COLD_FILL).group);
        assert_eq!(guard.fault(), None);
        // A pump that stops still shuts the group.
        run(&mut guard, 60_100, 60_400, SHOT, read(0.0, 0.0), COLD_FILL);
        assert_eq!(guard.fault(), Some(Fault::PumpStopped));
    }

    #[test]
    fn a_hot_boiler_opens_at_once_but_the_pump_must_follow() {
        let mut guard = PumpGuard::new();
        assert_eq!(guard.step(0, SHOT, read(0.0, 3.0), ON), SHOT);
        assert_eq!(run(&mut guard, 100, 900, SHOT, read(100.0, 3.0), ON), SHOT);
        run(&mut guard, 1_000, 1_000, SHOT, read(100.0, 3.0), ON);
        assert_eq!(guard.fault(), Some(Fault::PumpStopped));
        assert!(!run(&mut guard, 1_100, 1_300, SHOT, read(100.0, 3.0), ON).group);
    }

    #[test]
    fn the_wait_ends_with_the_right_message() {
        let mut turning = PumpGuard::new();
        run(&mut turning, 0, OPEN_TIMEOUT_MS, SHOT, read(800.0, 0.2), ON);
        assert_eq!(turning.fault(), Some(Fault::NoPressure));

        let mut standing = PumpGuard::new();
        run(&mut standing, 0, OPEN_TIMEOUT_MS, SHOT, read(0.0, 0.2), ON);
        assert_eq!(standing.fault(), Some(Fault::PumpStopped));
    }

    #[test]
    fn a_missing_reading_never_opens_the_group() {
        let mut guard = PumpGuard::new();
        let blind = Readings { rpm: Some(900.0), pressure: None };
        assert!(!run(&mut guard, 0, 5_000, SHOT, blind, ON).group);
    }

    #[test]
    fn an_open_group_ignores_pressure_and_closes_on_speed() {
        let mut guard = PumpGuard::new();
        run(&mut guard, 0, 0, SHOT, read(900.0, 2.0), ON);
        assert!(run(&mut guard, 100, 3_000, SHOT, read(400.0, 0.0), ON).group);
        // One low reading is an artefact, two are a pump that slowed down.
        assert!(guard.step(3_100, SHOT, read(250.0, 0.0), ON).pump > 0);
        assert!(guard.step(3_200, SHOT, read(400.0, 0.0), ON).pump > 0);
        run(&mut guard, 3_300, 3_500, SHOT, read(250.0, 0.0), ON);
        assert_eq!(guard.fault(), Some(Fault::PumpStopped));
        assert!(!run(&mut guard, 3_600, 3_800, SHOT, read(250.0, 0.0), ON).group);
    }

    #[test]
    fn under_pressure_group_and_pump_stop_together() {
        // Without a reading too: then nobody watches what the pump does behind a closed valve.
        let blind = Readings { rpm: Some(900.0), pressure: None };
        for end in [read(900.0, STOP_TOGETHER_BAR), read(900.0, 9.0), blind] {
            let mut guard = PumpGuard::new();
            run(&mut guard, 0, 1_000, SHOT, read(900.0, 9.0), ON);
            assert_eq!(guard.step(1_100, Outputs::default(), end, ON), Outputs::default());
            assert_eq!(guard.fault(), None);
        }
    }

    #[test]
    fn at_low_pressure_the_group_closes_first() {
        let mut guard = PumpGuard::new();
        run(&mut guard, 0, 1_000, SHOT, read(900.0, 2.0), ON);
        let idle = Outputs::default();
        let tail = Outputs { pump: SHOT.pump, ..idle };
        assert_eq!(guard.step(1_100, idle, read(900.0, 2.0), ON), tail);
        assert!(!guard.group_open());
        assert_eq!(guard.step(1_200, idle, read(900.0, 3.0), ON), tail);
        assert_eq!(guard.step(1_300, idle, read(900.0, 3.5), ON), idle);
        assert_eq!(guard.fault(), None);
    }

    #[test]
    fn the_pump_does_not_build_pressure_behind_a_closed_group() {
        let mut guard = PumpGuard::new();
        run(&mut guard, 0, 1_000, SHOT, read(900.0, 2.0), ON);
        assert!(guard.step(1_100, Outputs::default(), read(900.0, 2.0), ON).pump > 0);
        assert_eq!(guard.step(1_150, Outputs::default(), read(900.0, 4.0), ON), Outputs::default());
    }

    /// Hot water asked for in the moment after a shot waits until the pump has let go.
    #[test]
    fn nothing_new_starts_while_the_group_is_closing() {
        let mut guard = PumpGuard::new();
        run(&mut guard, 0, 1_000, SHOT, read(900.0, 2.0), ON);
        let water = Outputs { pump: 255, water: true, ..Outputs::default() };
        let tail = Outputs { pump: SHOT.pump, ..Outputs::default() };
        assert_eq!(guard.step(1_100, water, read(900.0, 2.0), ON), tail);
        assert_eq!(guard.step(1_200, SHOT, read(900.0, 2.0), ON), tail);
        assert_eq!(guard.step(1_300, water, read(600.0, 2.0), ON), water);
    }

    #[test]
    fn a_fault_shuts_everything_at_once() {
        let mut guard = PumpGuard::new();
        run(&mut guard, 0, 1_000, SHOT, read(900.0, 2.0), ON);
        guard.step(1_100, SHOT, read(0.0, 2.0), ON);
        assert_eq!(guard.step(1_300, SHOT, read(0.0, 2.0), ON), Outputs::default());
        assert_eq!(guard.fault(), Some(Fault::PumpStopped));
    }

    #[test]
    fn a_step_at_zero_keeps_the_pump_turning() {
        let mut guard = PumpGuard::new();
        run(&mut guard, 0, 0, SHOT, read(900.0, 9.0), ON);
        let rest = Outputs { pump: 0, ..SHOT };
        let out = run(&mut guard, 100, 5_000, rest, read(380.0, 3.0), ON);
        assert_eq!(out, Outputs { pump: MIN_GROUP_DUTY, ..SHOT });
        // And without the guard it does what the step says.
        assert_eq!(PumpGuard::new().step(0, rest, read(0.0, 3.0), OFF), rest);
    }

    #[test]
    fn without_the_guard_the_group_simply_switches() {
        let mut guard = PumpGuard::new();
        assert_eq!(guard.step(0, SHOT, read(0.0, 0.0), OFF), SHOT);
        assert_eq!(guard.step(100, Outputs::default(), read(500.0, 0.0), OFF), Outputs::default());
        // No tacho fitted: the setting cannot lock the group for good.
        let no_tacho = Rules { guard_group: true, has_tacho: false, cold_fill: false };
        assert!(run(&mut guard, 200, 9_000, SHOT, read(0.0, 0.0), no_tacho).group);
        assert_eq!(guard.fault(), None);
    }

    #[test]
    fn over_pressure_stops_the_pump_in_every_mode() {
        for rules in [ON, OFF] {
            let mut guard = PumpGuard::new();
            run(&mut guard, 0, 2_000, SHOT, read(900.0, 9.0), rules);
            run(&mut guard, 2_100, 2_400, SHOT, read(900.0, 11.5), rules);
            assert_eq!(guard.fault(), Some(Fault::OverPressure));
            assert_eq!(run(&mut guard, 2_500, 2_600, SHOT, read(0.0, 9.0), rules), Outputs::default());
        }
    }

    #[test]
    fn pressure_from_heating_gets_a_second_to_escape() {
        let mut guard = PumpGuard::new();
        run(&mut guard, 0, 900, SHOT, read(900.0, 13.0), ON);
        assert_eq!(guard.fault(), None);
        // And without the pump it is nobody's fault, however long it lasts.
        run(&mut guard, 1_000, 60_000, Outputs::default(), read(0.0, 13.0), ON);
        assert_eq!(guard.fault(), None);
    }

    #[test]
    fn a_pump_that_does_not_turn_is_stopped() {
        let fill = Outputs { pump: 255, fill: true, ..Outputs::default() };
        let mut guard = PumpGuard::new();
        assert_eq!(run(&mut guard, 0, 1_900, fill, read(0.0, 1.0), OFF), fill);
        assert_eq!(run(&mut guard, 2_000, 2_000, fill, read(0.0, 1.0), OFF), Outputs::default());
        assert_eq!(guard.fault(), Some(Fault::PumpStopped));

        // Too slow a command to expect anything.
        let crawl = Outputs { pump: STALL_DUTY - 1, ..fill };
        let mut guard = PumpGuard::new();
        run(&mut guard, 0, 9_000, crawl, read(0.0, 1.0), OFF);
        assert_eq!(guard.fault(), None);
    }

    #[test]
    fn a_fault_clears_when_the_request_ends() {
        let mut guard = PumpGuard::new();
        run(&mut guard, 0, OPEN_TIMEOUT_MS, SHOT, read(0.0, 0.0), ON);
        assert_eq!(run(&mut guard, 3_100, 9_000, SHOT, read(900.0, 5.0), ON), Outputs::default());
        guard.step(9_100, Outputs::default(), read(0.0, 5.0), ON);
        assert_eq!(guard.fault(), None);
        assert!(guard.step(9_200, SHOT, read(0.0, 5.0), ON).group);
    }
}
