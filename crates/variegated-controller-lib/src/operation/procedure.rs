//! Emptying the steam boiler, backflushing, and filling a machine for the first time.
//!
//! One runs at a time, and while it does nothing else gets the pump or the valves. What it asks
//! for still goes through the pump guard, like everything else.

use super::startup::FILLED_ABOVE_C;
use variegated_control_algorithm::pump_guard::{Fault, Outputs};
use variegated_controller_types::{Procedure, ProcedureStatus};

/// Time to change your mind before the steam boiler empties.
const DRAIN_COUNTDOWN_MS: u64 = 5_000;
const DRAIN_MS: u64 = 180_000;
/// It is the steam that pushes the water out.
const DRAIN_MIN_BAR: f32 = 0.3;
/// After this long the level probe should have come out of the water.
const PROBE_CHECK_MS: u64 = 30_000;

const BACKFLUSH_ROUNDS: u8 = 10;
const BACKFLUSH_BAR: f32 = 9.0;
const BACKFLUSH_REST_MS: u64 = 5_000;
/// Longer than this to 9 bar and there is no blind basket in.
const BACKFLUSH_ROUND_MS: u64 = 15_000;
/// The boiler holds its pressure while the group vents, so at the start of a round it can still
/// read 9 bar. It drops as soon as the group opens; only after that does 9 bar mean something.
const BACKFLUSH_IGNORE_MS: u64 = 1_000;

/// Half speed.
const FILL_PUMP: u8 = 128;
/// Longest the coffee boiler is filled in one go.
pub const COFFEE_FILL_MS: u64 = 300_000;
/// Pressure while filling means that the bleed screw is still shut.
const SCREW_SHUT_BAR: f32 = 2.0;
const FULL_CHECK_BAR: f32 = 1.0;
/// A full boiler is there almost at once.
const FULL_CHECK_MS: u64 = 5_000;

/// How long a closing message stays.
const MESSAGE_MS: u64 = 3_000;

#[derive(Clone, Copy, Debug)]
pub struct ProcedureInputs {
    pub now: u64,
    pub machine_on: bool,
    /// Empty, on a machine where that matters.
    pub tank_empty: bool,
    pub brew_temperature: Option<f32>,
    pub brew_pressure: Option<f32>,
    pub steam_pressure: Option<f32>,
    pub steam_wet: bool,
    pub group_open: bool,
    pub fault: Option<Fault>,
}

/// Something the rest of the machine has to act on. At most one per pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// Emptied, or stopped while emptying: switch off, and expect a long fill next time.
    Drained,
    /// The probe stayed wet with enough pressure to empty the boiler.
    ProbeStuckWet,
    /// Filled and checked: switch on.
    Filled,
    /// The full check failed: the coffee boiler must not heat.
    NotFull,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    DrainCountdown,
    Draining { weak: bool, checked: bool },
    BackflushPumping { round: u8, open_since: Option<u64> },
    BackflushResting { round: u8 },
    OpenScrew,
    Filling { pumped: u64, last: u64 },
    ShutScrew,
    Checking,
    NotFull,
    /// A closing message. Nothing runs any more; it leaves by itself.
    Message(ProcedureStatus),
}

/// The running procedure, if any.
#[derive(Clone, Copy, Debug, Default)]
pub struct Procedures {
    running: Option<(State, u64)>,
}

impl Procedures {
    pub fn is_running(&self) -> bool {
        !matches!(self.running, None | Some((State::Message(_), _)))
    }

    /// Emptying or first start, which heating has to wait for.
    pub fn stops_heating(&self) -> bool {
        self.is_running()
            && !matches!(
                self.running,
                Some((State::BackflushPumping { .. } | State::BackflushResting { .. }, _))
            )
    }

    /// Begin. The caller has checked that nothing else is running.
    pub fn start(&mut self, procedure: Procedure, inputs: &ProcedureInputs) {
        let state = match procedure {
            Procedure::Drain if inputs.steam_pressure.unwrap_or(0.0) < DRAIN_MIN_BAR => {
                State::Message(ProcedureStatus::DrainRefused)
            }
            Procedure::Drain => State::DrainCountdown,
            Procedure::Backflush => State::BackflushPumping { round: 1, open_since: None },
            Procedure::FirstStart if inputs.brew_temperature.is_some_and(|t| t > FILLED_ABOVE_C) => {
                State::Message(ProcedureStatus::CoffeeTooHot)
            }
            Procedure::FirstStart => State::OpenScrew,
        };
        self.running = Some((state, inputs.now));
    }

    /// Any button, or whatever else ends it early.
    pub fn stop(&mut self) -> Option<Event> {
        let (state, _) = self.running.take()?;
        // Once water has been let out the machine has to end up off, also when stopped halfway.
        matches!(state, State::Draining { .. }).then_some(Event::Drained)
    }

    /// FN: the next step of a first start.
    pub fn advance(&mut self, now: u64) {
        let Some((state, _)) = self.running else { return };
        let next = match state {
            State::OpenScrew => State::Filling { pumped: 0, last: now },
            State::Filling { .. } => State::ShutScrew,
            State::ShutScrew => State::Checking,
            State::NotFull => State::OpenScrew,
            _ => return,
        };
        self.running = Some((next, now));
    }

    /// Button 4 in a first start: one step back, and out of it from the first one.
    pub fn back(&mut self, now: u64) {
        let Some((state, _)) = self.running else { return };
        let previous = match state {
            State::OpenScrew | State::NotFull => return self.running = None,
            State::Filling { .. } => State::OpenScrew,
            State::ShutScrew => State::Filling { pumped: 0, last: now },
            State::Checking => State::ShutScrew,
            _ => return,
        };
        self.running = Some((previous, now));
    }

    /// One pass. Returns what the outputs should be while something runs, and what happened.
    pub fn update(&mut self, inputs: &ProcedureInputs) -> (Option<Outputs>, Option<Event>) {
        let Some((state, since)) = self.running else { return (None, None) };
        let now = inputs.now;
        let elapsed = now.saturating_sub(since);
        let mut outputs = Outputs::default();
        let mut event = None;
        let mut next = None;

        match state {
            State::DrainCountdown => {
                if elapsed >= DRAIN_COUNTDOWN_MS {
                    next = Some(State::Draining { weak: false, checked: false });
                }
            }
            State::Draining { weak, checked } => {
                outputs.water = true;
                let weak = weak || inputs.steam_pressure.unwrap_or(0.0) < DRAIN_MIN_BAR;
                let check = !checked && elapsed >= PROBE_CHECK_MS;
                // Without pressure the water stays in and the probe is right to read wet.
                if check && !weak && inputs.steam_wet {
                    event = Some(Event::ProbeStuckWet);
                }
                self.running =
                    Some((State::Draining { weak, checked: checked || check }, since));
                if elapsed >= DRAIN_MS {
                    self.running = None;
                    return (Some(Outputs::default()), Some(Event::Drained));
                }
            }
            State::BackflushPumping { round, open_since } => {
                let open_since = open_since.or(inputs.group_open.then_some(now));
                self.running = Some((State::BackflushPumping { round, open_since }, since));
                let settled = open_since.is_some_and(|open| now.saturating_sub(open) >= BACKFLUSH_IGNORE_MS);
                let reached = settled && inputs.brew_pressure.is_some_and(|bar| bar >= BACKFLUSH_BAR);
                match inputs.fault {
                    // Overshooting is not a fault here. Too much pressure ends the round just as
                    // enough pressure does.
                    _ if reached => next = Some(State::BackflushResting { round }),
                    Some(Fault::OverPressure) => next = Some(State::BackflushResting { round }),
                    Some(_) => self.running = None,
                    None if !inputs.machine_on || inputs.tank_empty => self.running = None,
                    None if elapsed >= BACKFLUSH_ROUND_MS => {
                        next = Some(State::Message(ProcedureStatus::BackflushNoPressure))
                    }
                    None => outputs = Outputs { pump: u8::MAX, group: true, ..Outputs::default() },
                }
            }
            State::BackflushResting { round } => {
                if !inputs.machine_on {
                    self.running = None;
                } else if elapsed >= BACKFLUSH_REST_MS {
                    next = Some(if round >= BACKFLUSH_ROUNDS {
                        State::Message(ProcedureStatus::BackflushDone)
                    } else {
                        State::BackflushPumping { round: round + 1, open_since: None }
                    });
                }
            }
            State::OpenScrew | State::ShutScrew | State::NotFull => {}
            State::Filling { pumped, last } => {
                let pumped = pumped + if inputs.tank_empty { 0 } else { now.saturating_sub(last) };
                self.running = Some((State::Filling { pumped, last: now }, since));
                if inputs.brew_pressure.is_some_and(|bar| bar > SCREW_SHUT_BAR)
                    || pumped >= COFFEE_FILL_MS
                    || inputs.fault.is_some()
                {
                    next = Some(State::OpenScrew);
                } else if !inputs.tank_empty {
                    outputs.pump = FILL_PUMP;
                }
            }
            State::Checking => {
                if inputs.brew_pressure.is_some_and(|bar| bar >= FULL_CHECK_BAR) {
                    self.running = None;
                    return (Some(Outputs::default()), Some(Event::Filled));
                }
                if elapsed >= FULL_CHECK_MS || inputs.fault.is_some() || inputs.tank_empty {
                    next = Some(State::NotFull);
                    event = Some(Event::NotFull);
                } else {
                    outputs.pump = FILL_PUMP;
                }
            }
            State::Message(_) => {
                if elapsed >= MESSAGE_MS {
                    self.running = None;
                }
                return (None, None);
            }
        }
        if let Some(next) = next {
            self.running = Some((next, now));
        }
        (Some(outputs), event)
    }

    pub fn status(&self, inputs: &ProcedureInputs) -> Option<ProcedureStatus> {
        let (state, since) = self.running?;
        let elapsed = inputs.now.saturating_sub(since);
        let left = |of: u64| of.saturating_sub(elapsed).div_ceil(1000) as u8;
        Some(match state {
            State::DrainCountdown => ProcedureStatus::DrainCountdown { seconds: left(DRAIN_COUNTDOWN_MS) },
            State::Draining { .. } => ProcedureStatus::Draining { seconds_left: left(DRAIN_MS) },
            State::BackflushPumping { round, .. } => {
                ProcedureStatus::BackflushPumping { round, rounds: BACKFLUSH_ROUNDS }
            }
            State::BackflushResting { round } => ProcedureStatus::BackflushResting {
                round,
                rounds: BACKFLUSH_ROUNDS,
                seconds_left: left(BACKFLUSH_REST_MS),
            },
            State::OpenScrew => ProcedureStatus::OpenBleedScrew,
            State::Filling { .. } => ProcedureStatus::FillingCoffee { paused: inputs.tank_empty },
            State::ShutScrew => ProcedureStatus::ShutBleedScrew,
            State::Checking => ProcedureStatus::CheckingFull,
            State::NotFull => ProcedureStatus::CoffeeNotFull,
            State::Message(message) => message,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(now: u64) -> ProcedureInputs {
        ProcedureInputs {
            now,
            machine_on: true,
            tank_empty: false,
            brew_temperature: Some(20.0),
            brew_pressure: Some(0.0),
            steam_pressure: Some(1.2),
            steam_wet: true,
            group_open: true,
            fault: None,
        }
    }

    fn started(procedure: Procedure) -> Procedures {
        let mut procedures = Procedures::default();
        procedures.start(procedure, &inputs(0));
        procedures
    }

    const NOTHING: Outputs = Outputs { pump: 0, group: false, water: false, fill: false };

    #[test]
    fn emptying_counts_down_then_opens_the_wand_without_the_pump() {
        let mut drain = started(Procedure::Drain);
        assert_eq!(drain.update(&inputs(4_900)), (Some(NOTHING), None));
        assert_eq!(drain.status(&inputs(4_100)), Some(ProcedureStatus::DrainCountdown { seconds: 1 }));
        drain.update(&inputs(5_000));
        assert_eq!(drain.update(&inputs(5_100)), (Some(Outputs { water: true, ..NOTHING }), None));
        assert!(drain.stops_heating());
        let dry = ProcedureInputs { steam_wet: false, ..inputs(185_000) };
        assert_eq!(drain.update(&dry), (Some(NOTHING), Some(Event::Drained)));
        assert!(!drain.is_running());
    }

    #[test]
    fn cancelling_the_countdown_changes_nothing_but_stopping_the_flow_ends_off() {
        let mut drain = started(Procedure::Drain);
        assert_eq!(drain.stop(), None);
        let mut drain = started(Procedure::Drain);
        drain.update(&inputs(5_000));
        assert_eq!(drain.stop(), Some(Event::Drained));
    }

    #[test]
    fn emptying_needs_steam_pressure() {
        let mut drain = Procedures::default();
        drain.start(Procedure::Drain, &ProcedureInputs { steam_pressure: Some(0.2), ..inputs(0) });
        assert!(!drain.is_running());
        assert_eq!(drain.status(&inputs(0)), Some(ProcedureStatus::DrainRefused));
        drain.update(&inputs(3_000));
        assert_eq!(drain.status(&inputs(3_000)), None);
    }

    #[test]
    fn a_stuck_probe_is_only_judged_with_enough_pressure() {
        let run = |bar: f32| {
            let mut drain = started(Procedure::Drain);
            drain.update(&inputs(5_000));
            (0..400u64)
                .filter_map(|tick| {
                    let at = ProcedureInputs { steam_pressure: Some(bar), ..inputs(5_100 + tick * 100) };
                    drain.update(&at).1
                })
                .count()
        };
        assert_eq!(run(1.0), 1);
        assert_eq!(run(0.2), 0);
    }

    #[test]
    fn backflush_runs_ten_rounds() {
        let mut flush = started(Procedure::Backflush);
        assert!(!flush.stops_heating());
        let mut now = 0;
        for round in 1..=10 {
            // Pressure left from the last round doesn't end this one.
            let held = ProcedureInputs { brew_pressure: Some(9.5), ..inputs(now) };
            assert_eq!(flush.update(&held).0, Some(Outputs { pump: 255, group: true, ..NOTHING }));
            assert_eq!(flush.status(&held), Some(ProcedureStatus::BackflushPumping { round, rounds: 10 }));
            now += 4_000;
            flush.update(&ProcedureInputs { brew_pressure: Some(9.0), ..inputs(now) });
            assert_eq!(flush.update(&inputs(now + 100)), (Some(NOTHING), None));
            now += 5_000;
            flush.update(&inputs(now));
        }
        assert_eq!(flush.status(&inputs(now)), Some(ProcedureStatus::BackflushDone));
        assert!(!flush.is_running());
    }

    #[test]
    fn no_blind_basket_stops_a_backflush_and_too_much_pressure_only_ends_the_round() {
        let mut flush = started(Procedure::Backflush);
        flush.update(&inputs(15_000));
        assert_eq!(flush.status(&inputs(15_000)), Some(ProcedureStatus::BackflushNoPressure));

        let mut flush = started(Procedure::Backflush);
        flush.update(&ProcedureInputs { fault: Some(Fault::OverPressure), ..inputs(500) });
        assert!(matches!(flush.status(&inputs(500)), Some(ProcedureStatus::BackflushResting { .. })));

        let mut flush = started(Procedure::Backflush);
        flush.update(&ProcedureInputs { fault: Some(Fault::PumpStopped), ..inputs(500) });
        assert!(!flush.is_running());
    }

    #[test]
    fn a_first_start_fills_and_checks() {
        let mut first = started(Procedure::FirstStart);
        assert_eq!(first.update(&inputs(100)), (Some(NOTHING), None));
        first.advance(200);
        assert_eq!(first.update(&inputs(300)).0, Some(Outputs { pump: FILL_PUMP, ..NOTHING }));
        // An empty tank waits, and says so.
        let empty = ProcedureInputs { tank_empty: true, ..inputs(400) };
        assert_eq!(first.update(&empty).0, Some(NOTHING));
        assert_eq!(first.status(&empty), Some(ProcedureStatus::FillingCoffee { paused: true }));
        first.advance(500);
        assert_eq!(first.update(&inputs(600)).0, Some(NOTHING));
        first.advance(700);
        assert_eq!(first.update(&inputs(800)).0, Some(Outputs { pump: FILL_PUMP, ..NOTHING }));
        let pressed = ProcedureInputs { brew_pressure: Some(1.1), ..inputs(1_500) };
        assert_eq!(first.update(&pressed).1, Some(Event::Filled));
        assert!(!first.is_running());
    }

    #[test]
    fn hurrying_through_a_first_start_is_caught() {
        let mut first = started(Procedure::FirstStart);
        for now in [1, 2, 3] {
            first.advance(now);
        }
        assert_eq!(first.update(&inputs(5_003)), (Some(NOTHING), Some(Event::NotFull)));
        assert_eq!(first.status(&inputs(5_003)), Some(ProcedureStatus::CoffeeNotFull));
        first.advance(6_000);
        assert_eq!(first.status(&inputs(6_000)), Some(ProcedureStatus::OpenBleedScrew));
    }

    #[test]
    fn a_shut_screw_or_five_minutes_goes_back_to_the_first_step() {
        let mut first = started(Procedure::FirstStart);
        first.advance(0);
        first.update(&ProcedureInputs { brew_pressure: Some(2.1), ..inputs(100) });
        assert_eq!(first.status(&inputs(100)), Some(ProcedureStatus::OpenBleedScrew));
        first.advance(200);
        first.update(&inputs(300_200));
        assert_eq!(first.status(&inputs(300_200)), Some(ProcedureStatus::OpenBleedScrew));
    }

    #[test]
    fn a_hot_boiler_is_not_opened() {
        let mut first = Procedures::default();
        first.start(Procedure::FirstStart, &ProcedureInputs { brew_temperature: Some(41.0), ..inputs(0) });
        assert_eq!(first.status(&inputs(0)), Some(ProcedureStatus::CoffeeTooHot));
        assert!(!first.is_running());
    }

    #[test]
    fn button_four_goes_back_and_finally_out() {
        let mut first = started(Procedure::FirstStart);
        first.advance(1);
        first.advance(2);
        first.back(3);
        assert!(matches!(first.status(&inputs(3)), Some(ProcedureStatus::FillingCoffee { .. })));
        first.back(4);
        first.back(5);
        assert_eq!(first.status(&inputs(5)), None);
    }
}
