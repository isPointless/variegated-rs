//! All the operating rules together, as one thing the controller asks once per pass.
//!
//! [`Operator::tick`] takes what the machine reads and is doing, and returns what the controller
//! has to stop or switch. What may heat, fill and pump in the meantime is asked with the methods
//! next to it.

use super::heating::{HeatingInputs, HeatingPermit, HeatingRules};
use super::procedure::{COFFEE_FILL_MS, Event, ProcedureInputs, Procedures};
use super::startup::{StartupInputs, StartupQuestions};
use super::water::{FillControl, FillInputs, TankWatch, LONG_FILL_LIMIT_MS};
use super::{LONGEST_SHOT_MS, REST_BEFORE_SCHEDULED_OFF_MS, SCALE_SILENT_MS};
use variegated_control_algorithm::pump_guard::{Fault, Outputs};
use variegated_controller_types::{
    HotWaterStatus, OperationStatus, OperatorRecord, OperatorSetting, OperatorSettings, Procedure,
    ProcedureStatus, ServiceAction, StartupQuestion, TeachResult, TeachTarget, Warning, MAX_HOT_WATER_SECONDS,
};

/// Changes to what is stored wait this long, so that holding a button doesn't write to flash
/// for every step along the way.
const SAVE_AFTER_MS: u64 = 2_000;
/// A scale that has reported this regularly for a while is expected to keep doing so.
const STREAMING_AFTER_MS: u64 = 3_000;

/// Everything the rules look at.
#[derive(Clone, Copy, Debug, Default)]
pub struct Situation {
    pub now: u64,
    pub on: bool,
    pub brewing: bool,
    /// The running shot wants the group open. Not in a step that keeps it shut.
    pub group_wanted: bool,
    /// The running shot is a routine with its own steps and stops.
    pub routine: bool,
    pub dispensing: bool,
    /// A service action, or steam: busy, but nobody's shot.
    pub other_use: bool,

    /// The raw sensor. `None` without one.
    pub tank_reads_empty: Option<bool>,
    /// `Tank guard`. Off on a machine with a water line, where the tank doesn't matter.
    pub tank_guard: bool,
    /// `Finish run`.
    pub finish_run: bool,
    /// The steam boiler is below its fill level. `None` without a reading.
    pub steam_dry: Option<bool>,

    pub brew_temperature: Option<f32>,
    pub steam_temperature: Option<f32>,
    pub brew_pressure: Option<f32>,
    pub steam_pressure: Option<f32>,

    // What the pump guard reported last.
    pub fault: Option<Fault>,
    pub group_open: bool,
    pub outputs: Outputs,

    pub clock_known: bool,
    pub internet_time: bool,
    pub wifi_configured: bool,
    pub timezone_set: bool,

    /// Whether the scale is connected. `None` on a machine whose scale cannot go away.
    pub scale_connected: Option<bool>,
    /// How long ago it last sent a weight.
    pub scale_silent_ms: Option<u64>,
    /// The running shot looks at the scale: to end, to hold its flow, or to be taught.
    pub shot_uses_scale: bool,

    /// What runs from the service menu.
    pub service: Option<ServiceAction>,
}

/// What the controller has to do. Usually nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Orders {
    pub stop_shot: bool,
    pub stop_hot_water: bool,
    /// End what the service menu has running.
    pub stop_service: bool,
    pub switch_off: bool,
    pub switch_on: bool,
    /// The group has just really opened: time and ml start counting now.
    pub group_opened: bool,
    /// The running shot has to go on without its scale.
    pub scale_lost: bool,
    /// Store the record.
    pub save: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Shot {
    opened_at: Option<u64>,
    /// The group has not been open yet, and the shot wants it to be.
    waiting: bool,
    without_scale: bool,
    lost_scale: bool,
    expects_stream: bool,
}

/// See the module documentation.
#[derive(Clone, Debug)]
pub struct Operator {
    record: OperatorRecord,
    changed_at: Option<u64>,

    tank: TankWatch,
    fill: FillControl,
    heating: HeatingRules,
    startup: StartupQuestions,
    procedures: Procedures,

    was_on: bool,
    permit: HeatingPermit,
    filling: bool,
    /// The pump failed while filling. Waits for a button, or it would try again right away.
    fill_blocked: bool,
    question: Option<StartupQuestion>,
    hold_heating: bool,
    procedure_outputs: Option<Outputs>,
    procedure_status: Option<ProcedureStatus>,

    previous_fault: Option<Fault>,
    alarm: Option<Warning>,
    shot: Option<Shot>,
    /// See [`OperationStatus::shot_cut_short`]. Kept after the shot, for its summary.
    shot_cut_short: bool,
    /// Since when the scale has been reporting without gaps.
    streaming_since: Option<u64>,
    hot_water_since: Option<u64>,
    filling_since: Option<u64>,
    last_use: u64,
    scheduled_off: bool,

    teaching: Option<TeachTarget>,
    teach_count: u8,
    last_teach: Option<TeachResult>,
}

impl Operator {
    pub fn new(mut record: OperatorRecord) -> Self {
        // Through the same checks as a setting that is changed: these come from flash.
        let OperatorSettings { hot_water_seconds, light_when_hot, .. } = record.settings;
        record.settings.apply(OperatorSetting::HotWaterSeconds(hot_water_seconds));
        record.settings.apply(OperatorSetting::LightWhenHot(light_when_hot));
        let startup = StartupQuestions::new(record.first_start_answered);
        Self {
            record,
            changed_at: None,
            tank: TankWatch::default(),
            fill: FillControl::default(),
            heating: HeatingRules::default(),
            startup,
            procedures: Procedures::default(),
            was_on: false,
            permit: HeatingPermit::default(),
            filling: false,
            fill_blocked: false,
            question: None,
            hold_heating: true,
            procedure_outputs: None,
            procedure_status: None,
            previous_fault: None,
            alarm: None,
            shot: None,
            shot_cut_short: false,
            streaming_since: None,
            hot_water_since: None,
            filling_since: None,
            last_use: 0,
            scheduled_off: false,
            teaching: None,
            teach_count: 0,
            last_teach: None,
        }
    }

    // ---- What is allowed right now ----------------------------------------------------

    pub fn settings(&self) -> &OperatorSettings {
        &self.record.settings
    }

    pub fn record(&self) -> &OperatorRecord {
        &self.record
    }

    /// Change what is stored. It is saved a moment later.
    pub fn change_record(&mut self, now: u64, change: impl FnOnce(&mut OperatorRecord)) {
        let before = self.record.clone();
        change(&mut self.record);
        if self.record != before {
            self.changed_at = Some(now);
        }
    }

    pub fn permit(&self) -> HeatingPermit {
        self.permit
    }

    /// Whether the steam boiler should be filling.
    pub fn filling(&self) -> bool {
        self.filling
    }

    /// The tank has been empty for a while. Not whether that matters: see `Tank guard`.
    pub fn tank_empty(&self) -> bool {
        self.tank.is_empty()
    }

    /// What a running procedure wants from the pump and the valves.
    pub fn procedure_outputs(&self) -> Option<Outputs> {
        self.procedure_outputs
    }

    /// A procedure or an open question has the machine to itself: no shots, no hot water.
    pub fn occupied(&self) -> bool {
        self.procedures.is_running() || self.question.is_some()
    }

    /// The running shot does without a scale.
    pub fn shot_without_scale(&self) -> bool {
        self.shot.is_some_and(|shot| shot.without_scale)
    }

    /// The running shot had a scale when it started, and has lost it.
    pub fn shot_lost_scale(&self) -> bool {
        self.shot.is_some_and(|shot| shot.lost_scale)
    }

    pub fn procedure_running(&self) -> bool {
        self.procedures.is_running()
    }

    pub fn question(&self) -> Option<StartupQuestion> {
        self.question
    }

    pub fn teaching(&self) -> Option<TeachTarget> {
        self.teaching
    }

    /// Whether a shot has to hold its steps because the group is not open yet.
    pub fn waiting_for_group(&self) -> bool {
        self.shot.is_some_and(|shot| shot.waiting)
    }

    // ---- What the panel, the web page and schedules ask -------------------------------

    pub fn apply(&mut self, now: u64, setting: OperatorSetting) {
        self.change_record(now, |record| record.settings.apply(setting));
    }

    pub fn start_procedure(&mut self, procedure: Procedure, situation: &Situation) {
        let inputs = self.procedure_inputs(situation);
        self.procedures.start(procedure, &inputs);
        self.procedure_status = self.procedures.status(&inputs);
    }

    pub fn advance_procedure(&mut self, now: u64) {
        self.procedures.advance(now);
    }

    pub fn step_procedure_back(&mut self, now: u64) {
        self.procedures.back(now);
    }

    /// Returns whether the machine has to be switched off because of it.
    #[must_use]
    pub fn stop_procedure(&mut self) -> bool {
        let drained = self.procedures.stop() == Some(Event::Drained);
        if drained {
            self.fill.expect_long_fill();
        }
        self.procedure_outputs = None;
        self.procedure_status = None;
        drained
    }

    /// The question that is open was answered with "no" or skipped.
    pub fn answer(&mut self, now: u64, question: StartupQuestion) {
        self.startup.answered(question);
        if question == StartupQuestion::FirstStart {
            self.change_record(now, |record| record.first_start_answered = true);
        }
    }

    /// Any button.
    /// When the machine was last used: a button, a shot, hot water, steam or a procedure.
    pub fn last_use(&self) -> u64 {
        self.last_use
    }

    pub fn button_pressed(&mut self, now: u64) {
        self.last_use = now;
        self.alarm = None;
        self.fill_blocked = false;
    }

    pub fn schedule_off(&mut self) {
        self.scheduled_off = true;
    }

    /// Somebody switched the machine on or off, which settles whatever a schedule wanted.
    pub fn switched_by_hand(&mut self, now: u64) {
        self.scheduled_off = false;
        self.last_use = now;
    }

    pub fn shot_started(&mut self, without_scale: bool) {
        self.shot = Some(Shot { without_scale, waiting: true, ..Shot::default() });
        self.shot_cut_short = false;
    }

    pub fn shot_ended(&mut self) {
        self.shot = None;
    }

    pub fn start_teaching(&mut self, target: TeachTarget) {
        self.teaching = Some(target);
    }

    pub fn finish_teaching(&mut self, result: TeachResult) {
        self.teaching = None;
        self.last_teach = Some(result);
        self.teach_count = self.teach_count.wrapping_add(1);
    }

    // ---- Once per pass ----------------------------------------------------------------

    pub fn tick(&mut self, at: &Situation) -> Orders {
        let mut orders = Orders::default();
        let now = at.now;
        if at.on != self.was_on {
            self.was_on = at.on;
            self.fill.restart();
            self.fill_blocked = false;
            self.alarm = None;
        }
        let empty = self.tank.update(now, at.tank_reads_empty) && at.tank_guard;

        self.watch_faults(at, &mut orders);
        self.run_startup(at);
        self.run_procedure(at, &mut orders);
        self.watch_shot(at, empty, &mut orders);
        self.shot_cut_short |= orders.stop_shot;
        self.watch_hot_water(at, empty, &mut orders);
        // Nothing measures when the coffee boiler is full, and the steam boiler's level probe may
        // be the thing that is broken. So a forgotten fill ends by the clock.
        let fill_limit = match at.service {
            Some(ServiceAction::BrewBoilerFill) => Some(COFFEE_FILL_MS),
            Some(ServiceAction::ServiceBoilerFill) => Some(LONG_FILL_LIMIT_MS),
            _ => None,
        };
        self.filling_since = fill_limit.map(|_| self.filling_since.unwrap_or(now));
        orders.stop_service |= fill_limit
            .zip(self.filling_since)
            .is_some_and(|(limit, since)| now.saturating_sub(since) >= limit);

        if at.steam_dry == Some(true) && self.record.level_probe_bad {
            // It moves again, so there was nothing wrong with it, or no longer.
            self.change_record(now, |record| record.level_probe_bad = false);
        }

        self.filling = self.fill.update(FillInputs {
            now,
            dry: at.steam_dry,
            allowed: at.on && !empty && !self.fill_blocked && !self.procedures.is_running(),
            pumping: at.outputs.fill && at.outputs.pump > 0,
        });

        self.permit = self.heating.update(HeatingInputs {
            on: at.on,
            paused_by_procedure: self.procedures.stops_heating(),
            disabled: self.record.settings.heat_disabled,
            not_filled: self.hold_heating || self.record.coffee_not_full,
            fill_timed_out: self.fill.timed_out(),
            level_probe_bad: self.record.level_probe_bad,
            steam_wet: at.steam_dry == Some(false),
            tank_empty: at.tank_guard.then_some(at.tank_reads_empty).flatten().map(|_| empty),
            without_tank: self.record.settings.heat_without_tank,
            brew_temperature: at.brew_temperature,
            steam_temperature: at.steam_temperature,
        });

        if at.brewing || at.routine || at.dispensing || at.other_use || self.procedures.is_running() {
            self.last_use = now;
        }
        if self.scheduled_off && now.saturating_sub(self.last_use) >= REST_BEFORE_SCHEDULED_OFF_MS {
            self.scheduled_off = false;
            orders.switch_off = at.on;
        }
        if self.changed_at.is_some_and(|at| now.saturating_sub(at) >= SAVE_AFTER_MS) {
            self.changed_at = None;
            orders.save = true;
        }
        orders
    }

    /// A new fault from the pump guard ends whatever was using the pump.
    fn watch_faults(&mut self, at: &Situation, orders: &mut Orders) {
        let new = at.fault.filter(|_| self.previous_fault != at.fault);
        self.previous_fault = at.fault;
        let Some(fault) = new else { return };
        orders.stop_shot = at.brewing || at.routine;
        orders.stop_hot_water = at.dispensing;
        orders.stop_service = at.service.is_some();
        self.fill_blocked = self.filling && !at.brewing && !at.dispensing;
        // Shooting past 9 bar is how a backflush round may end, not something to report.
        if fault == Fault::OverPressure && self.procedures.is_running() {
            return;
        }
        self.alarm = Some(match fault {
            Fault::PumpStopped => Warning::PumpStopped,
            Fault::OverPressure => Warning::OverPressure,
            Fault::NoPressure => Warning::NoPressure,
        });
    }

    fn run_startup(&mut self, at: &Situation) {
        let startup = self.startup.update(StartupInputs {
            now: at.now,
            clock_known: at.clock_known,
            internet_time: at.internet_time,
            wifi_configured: at.wifi_configured,
            timezone_set: at.timezone_set,
            brew_temperature: at.brew_temperature,
        });
        // A running first start *is* the answer to its question.
        self.question = startup.question.filter(|_| !self.procedures.is_running());
        self.hold_heating = startup.hold_heating;
    }

    fn procedure_inputs(&self, at: &Situation) -> ProcedureInputs {
        ProcedureInputs {
            now: at.now,
            machine_on: at.on,
            tank_empty: at.tank_guard && self.tank.is_empty(),
            brew_temperature: at.brew_temperature,
            brew_pressure: at.brew_pressure,
            steam_pressure: at.steam_pressure,
            steam_wet: at.steam_dry == Some(false),
            group_open: at.group_open,
            fault: at.fault,
        }
    }

    fn run_procedure(&mut self, at: &Situation, orders: &mut Orders) {
        let inputs = self.procedure_inputs(at);
        let (outputs, event) = self.procedures.update(&inputs);
        self.procedure_outputs = outputs;
        self.procedure_status = self.procedures.status(&inputs);
        match event {
            None => {}
            Some(Event::Drained) => {
                self.fill.expect_long_fill();
                orders.switch_off = true;
            }
            Some(Event::ProbeStuckWet) => {
                self.change_record(at.now, |record| record.level_probe_bad = true)
            }
            Some(Event::NotFull) => {
                self.change_record(at.now, |record| record.coffee_not_full = true)
            }
            Some(Event::Filled) => {
                self.startup.answered(StartupQuestion::FirstStart);
                self.change_record(at.now, |record| {
                    record.coffee_not_full = false;
                    record.level_probe_bad = false;
                    record.first_start_answered = true;
                });
                self.fill.expect_long_fill();
                orders.switch_on = true;
            }
        }
    }

    fn watch_shot(&mut self, at: &Situation, empty: bool, orders: &mut Orders) {
        self.watch_stream(at);
        let expects_stream = self
            .streaming_since
            .is_some_and(|since| at.now.saturating_sub(since) >= STREAMING_AFTER_MS);
        let Some(shot) = &mut self.shot else { return };

        if shot.opened_at.is_none() && at.group_open {
            shot.opened_at = Some(at.now);
            shot.expects_stream = expects_stream;
            orders.group_opened = true;
        }
        // A shot from the web page can begin with a step that keeps the group shut. Nothing opens
        // it then, so waiting for that would be waiting forever.
        shot.waiting = shot.opened_at.is_none() && at.group_wanted;
        if shot.opened_at.is_some_and(|opened| at.now.saturating_sub(opened) >= LONGEST_SHOT_MS) {
            orders.stop_shot = true;
        }
        orders.stop_shot |= empty && !at.finish_run;

        if at.shot_uses_scale && !shot.without_scale {
            let silent = shot.expects_stream
                && at.scale_silent_ms.is_some_and(|silent| silent >= SCALE_SILENT_MS);
            // A scale that is gone reads zero from that moment. Waiting to see whether it comes
            // back would mean pumping harder and harder at a flow that seems to be nothing.
            let gone = at.scale_connected == Some(false);
            if silent || gone {
                shot.without_scale = true;
                shot.lost_scale = true;
                orders.scale_lost = true;
            }
        }
    }

    /// Some scales only report when the weight changes. Silence means nothing from those, so only
    /// one that was reporting steadily before the shot is held to it.
    fn watch_stream(&mut self, at: &Situation) {
        let fresh = at.scale_connected == Some(true)
            && at.scale_silent_ms.is_some_and(|silent| silent < SCALE_SILENT_MS);
        self.streaming_since = if fresh { self.streaming_since.or(Some(at.now)) } else { None };
    }

    fn watch_hot_water(&mut self, at: &Situation, empty: bool, orders: &mut Orders) {
        if !at.dispensing {
            self.hot_water_since = None;
            return;
        }
        let since = *self.hot_water_since.get_or_insert(at.now);
        let limit = self.hot_water_limit();
        orders.stop_hot_water |=
            empty || at.now.saturating_sub(since) >= limit as u64 * 1_000;
    }

    /// Teaching hot water runs until a button, or as long as the display can count.
    fn hot_water_limit(&self) -> u8 {
        if self.teaching == Some(TeachTarget::HotWater) {
            MAX_HOT_WATER_SECONDS
        } else {
            self.record.settings.hot_water_seconds
        }
    }

    /// How long the hot water has been running, in whole seconds.
    pub fn hot_water_seconds(&self, now: u64) -> Option<u8> {
        self.hot_water_since
            .map(|since| (now.saturating_sub(since) / 1_000).min(MAX_HOT_WATER_SECONDS as u64) as u8)
    }

    // ---- What the display and the web page show ---------------------------------------

    /// Everything of the status that comes from these rules. The controller adds the rest.
    pub fn status(&self, at: &Situation) -> OperationStatus {
        let mut status = OperationStatus {
            procedure: self.procedure_status,
            question: self.question,
            teaching: self.teaching,
            teach_count: self.teach_count,
            last_teach: self.last_teach,
            hot_water: self.hot_water_seconds(at.now).map(|elapsed_seconds| HotWaterStatus {
                elapsed_seconds,
                target_seconds: self.hot_water_limit(),
            }),
            shot_on_volume: self.shot.is_some_and(|shot| at.shot_uses_scale && shot.without_scale),
            shot_cut_short: self.shot_cut_short,
            ..OperationStatus::default()
        };
        let first_start_open =
            self.question.is_some() && self.hold_heating || self.record.coffee_not_full;
        // Most urgent first. The ones that are about heating or filling only while the machine is
        // on: an empty tank is nobody's concern on a machine that is off for the night.
        let warnings = [
            (self.alarm.is_some(), self.alarm.unwrap_or(Warning::PumpStopped)),
            (at.on && at.tank_guard && self.tank.is_empty(), Warning::TankEmpty),
            (self.fill.timed_out(), Warning::FillTimeout),
            (first_start_open && !self.procedures.is_running(), Warning::NotFilled),
            (self.shot.is_some_and(|shot| shot.lost_scale), Warning::ScaleLost),
            (self.record.level_probe_bad, Warning::LevelProbeBad),
            (at.on && self.record.settings.heat_disabled, Warning::HeatDisabled),
        ];
        for (_, warning) in warnings.into_iter().filter(|(shown, _)| *shown) {
            let _ = status.warnings.push(warning);
        }
        status
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A machine that has been set up, knows the time and is full, but cold.
    fn ready() -> Situation {
        Situation {
            on: true,
            tank_reads_empty: Some(false),
            tank_guard: true,
            finish_run: true,
            steam_dry: Some(false),
            brew_temperature: Some(20.0),
            steam_temperature: Some(20.0),
            brew_pressure: Some(0.0),
            steam_pressure: Some(0.0),
            clock_known: true,
            internet_time: true,
            timezone_set: true,
            ..Situation::default()
        }
    }

    fn operator() -> Operator {
        Operator::new(OperatorRecord { first_start_answered: true, ..OperatorRecord::default() })
    }

    /// Run in steps of 100 ms and collect everything that was ordered.
    fn run(operator: &mut Operator, from: u64, to: u64, situation: Situation) -> Orders {
        let mut all = Orders::default();
        for now in (from..to).step_by(100) {
            let orders = operator.tick(&Situation { now, ..situation });
            all.stop_shot |= orders.stop_shot;
            all.stop_service |= orders.stop_service;
            all.stop_hot_water |= orders.stop_hot_water;
            all.switch_off |= orders.switch_off;
            all.switch_on |= orders.switch_on;
            all.group_opened |= orders.group_opened;
            all.scale_lost |= orders.scale_lost;
            all.save |= orders.save;
        }
        all
    }

    #[test]
    fn a_ready_machine_heats_and_warns_of_nothing() {
        let mut operator = operator();
        assert_eq!(run(&mut operator, 0, 1_000, ready()), Orders::default());
        assert_eq!(operator.permit(), HeatingPermit { brew: true, steam: true });
        assert!(operator.status(&ready()).warnings.is_empty());
        run(&mut operator, 1_000, 1_200, Situation { on: false, ..ready() });
        assert_eq!(operator.permit(), HeatingPermit::default());
    }

    #[test]
    fn a_machine_that_was_never_set_up_does_not_heat_until_told_it_is_full() {
        let mut operator = Operator::new(OperatorRecord::default());
        run(&mut operator, 0, 1_000, ready());
        assert_eq!(operator.permit(), HeatingPermit::default());
        assert_eq!(operator.question(), Some(StartupQuestion::FirstStart));
        assert_eq!(operator.status(&ready()).warnings.as_slice(), [Warning::NotFilled]);
        operator.answer(1_000, StartupQuestion::FirstStart);
        assert!(run(&mut operator, 1_000, 4_000, ready()).save);
        assert_eq!(operator.permit(), HeatingPermit { brew: true, steam: true });
    }

    #[test]
    fn a_shot_counts_from_the_moment_the_group_opens_and_ends_at_two_minutes() {
        let mut operator = operator();
        operator.shot_started(false);
        let shot = Situation { brewing: true, group_wanted: true, ..ready() };
        assert!(!run(&mut operator, 0, 1_000, shot).group_opened);
        assert!(operator.waiting_for_group());
        let open = Situation { group_open: true, ..shot };
        assert!(run(&mut operator, 1_000, 1_100, open).group_opened);
        let orders = run(&mut operator, 1_100, 121_000, open);
        assert!(!orders.group_opened && !orders.stop_shot);
        assert!(run(&mut operator, 121_000, 121_100, open).stop_shot);
    }

    #[test]
    fn a_shot_that_begins_with_the_group_shut_does_not_wait_for_it() {
        let mut operator = operator();
        operator.shot_started(false);
        let shut = Situation { brewing: true, ..ready() };
        run(&mut operator, 0, 1_000, shut);
        assert!(!operator.waiting_for_group());
        // The step that opens it does wait.
        run(&mut operator, 1_000, 1_100, Situation { group_wanted: true, ..shut });
        assert!(operator.waiting_for_group());
    }

    #[test]
    fn a_fill_after_power_up_gets_two_minutes() {
        let mut operator = operator();
        let dry = Situation {
            steam_dry: Some(true),
            outputs: Outputs { pump: 255, fill: true, ..Outputs::default() },
            ..ready()
        };
        run(&mut operator, 0, 120_000, dry);
        assert!(operator.filling());
        run(&mut operator, 120_000, 123_000, dry);
        assert!(!operator.filling());
        assert_eq!(operator.status(&dry).warnings.as_slice(), [Warning::FillTimeout]);
    }

    #[test]
    fn a_pump_fault_stops_the_shot_and_warns_until_a_button() {
        let mut operator = operator();
        operator.shot_started(false);
        let shot = Situation { brewing: true, ..ready() };
        run(&mut operator, 0, 500, shot);
        let fault = Situation { fault: Some(Fault::NoPressure), ..shot };
        assert!(run(&mut operator, 500, 600, fault).stop_shot);
        operator.shot_ended();
        run(&mut operator, 600, 2_000, ready());
        assert_eq!(operator.status(&ready()).warnings.as_slice(), [Warning::NoPressure]);
        assert!(operator.status(&ready()).shot_cut_short);
        operator.button_pressed(2_000);
        assert!(operator.status(&ready()).warnings.is_empty());
        // The next one starts with a clean slate, and one that simply ends is not cut short.
        operator.shot_started(false);
        run(&mut operator, 2_000, 9_000, Situation { group_open: true, ..shot });
        operator.shot_ended();
        assert!(!operator.status(&ready()).shot_cut_short);
    }

    #[test]
    fn a_pump_that_fails_while_filling_is_not_started_again_by_itself() {
        let mut operator = operator();
        let dry = Situation { steam_dry: Some(true), ..ready() };
        run(&mut operator, 0, 3_000, dry);
        assert!(operator.filling());
        run(&mut operator, 3_000, 3_100, Situation { fault: Some(Fault::PumpStopped), ..dry });
        run(&mut operator, 3_100, 9_000, dry);
        assert!(!operator.filling());
        operator.button_pressed(9_000);
        run(&mut operator, 9_000, 9_100, dry);
        assert!(operator.filling());
    }

    #[test]
    fn an_empty_tank_ends_hot_water_but_lets_a_shot_finish() {
        let empty = Situation { tank_reads_empty: Some(true), ..ready() };
        let mut operator = operator();
        run(&mut operator, 0, 100, ready());
        operator.shot_started(false);
        let shot = Situation { brewing: true, group_open: true, ..empty };
        assert!(!run(&mut operator, 100, 9_000, shot).stop_shot);
        assert!(run(&mut operator, 9_000, 9_100, Situation { finish_run: false, ..shot }).stop_shot);
        operator.shot_ended();
        assert!(run(&mut operator, 9_100, 9_200, Situation { dispensing: true, ..empty }).stop_hot_water);
        // On a water line the tank says nothing.
        let line = Situation { dispensing: true, tank_guard: false, ..empty };
        assert!(!run(&mut operator, 9_200, 10_000, line).stop_hot_water);
        assert!(operator.status(&line).warnings.is_empty());
    }

    #[test]
    fn hot_water_stops_at_the_taught_time() {
        let mut operator = operator();
        let water = Situation { dispensing: true, ..ready() };
        assert!(!run(&mut operator, 0, 12_000, water).stop_hot_water);
        assert_eq!(
            operator.status(&Situation { now: 11_900, ..water }).hot_water,
            Some(HotWaterStatus { elapsed_seconds: 11, target_seconds: 12 })
        );
        assert!(run(&mut operator, 12_000, 12_100, water).stop_hot_water);

        run(&mut operator, 12_100, 12_200, ready());
        operator.start_teaching(TeachTarget::HotWater);
        assert!(!run(&mut operator, 12_200, 60_000, water).stop_hot_water);
    }

    #[test]
    fn a_forgotten_fill_from_the_service_menu_ends() {
        let filling = Situation { on: false, service: Some(ServiceAction::BrewBoilerFill), ..ready() };
        let mut operator = operator();
        assert!(!run(&mut operator, 0, 300_000, filling).stop_service);
        assert!(run(&mut operator, 300_000, 300_100, filling).stop_service);
        run(&mut operator, 300_100, 300_200, Situation { service: None, ..filling });
        assert!(!run(&mut operator, 300_200, 301_000, filling).stop_service);
        let fault = Situation { fault: Some(Fault::PumpStopped), ..filling };
        assert!(run(&mut operator, 301_000, 301_100, fault).stop_service);

        // The steam boiler normally ends by its probe, which may be what is broken.
        let mut operator = super::tests::operator();
        let steam = Situation { service: Some(ServiceAction::ServiceBoilerFill), ..filling };
        assert!(!run(&mut operator, 0, 300_000, steam).stop_service);
        assert!(run(&mut operator, 300_000, 300_100, steam).stop_service);
        // Opening a valve has no end of its own.
        let valve = Situation { service: Some(ServiceAction::OpenTeaSolenoid), ..filling };
        assert!(!run(&mut operator, 300_100, 900_000, valve).stop_service);
    }

    #[test]
    fn a_silent_scale_is_noticed_only_if_it_was_talking() {
        let weighing = Situation {
            brewing: true,
            group_open: true,
            shot_uses_scale: true,
            scale_connected: Some(true),
            scale_silent_ms: Some(100),
            ..ready()
        };
        let silent = Situation { scale_silent_ms: Some(1_000), ..weighing };

        let mut talking = operator();
        run(&mut talking, 0, 5_000, Situation { brewing: false, group_open: false, ..weighing });
        talking.shot_started(false);
        assert!(!run(&mut talking, 5_000, 6_000, weighing).scale_lost);
        assert!(run(&mut talking, 6_000, 6_100, silent).scale_lost);
        assert_eq!(talking.status(&weighing).warnings.as_slice(), [Warning::ScaleLost]);
        assert!(talking.status(&weighing).shot_on_volume);
        // Only once, and it does not come back within the shot.
        assert!(!run(&mut talking, 6_100, 9_000, weighing).scale_lost);

        let mut quiet = operator();
        quiet.shot_started(false);
        assert!(!run(&mut quiet, 0, 5_000, silent).scale_lost);
        // A broken connection is certain, so that is acted on at once.
        let gone = Situation { now: 5_000, scale_connected: Some(false), ..silent };
        assert!(quiet.tick(&gone).scale_lost);
        assert!(quiet.shot_lost_scale() && quiet.shot_without_scale());

        // One that was never there can't be lost, also when it comes and goes during the shot.
        // That is what lets a teach without a scale be saved, and one that lost its scale not.
        let mut without = operator();
        without.shot_started(true);
        assert!(!run(&mut without, 0, 5_000, weighing).scale_lost);
        assert!(!without.tick(&gone).scale_lost);
        assert!(without.shot_without_scale() && !without.shot_lost_scale());
    }

    #[test]
    fn a_scheduled_switch_off_waits_for_the_shot_and_a_minute_of_rest() {
        let mut operator = operator();
        operator.schedule_off();
        let shot = Situation { brewing: true, ..ready() };
        assert!(!run(&mut operator, 0, 70_000, shot).switch_off);
        assert!(!run(&mut operator, 70_000, 129_900, ready()).switch_off);
        assert!(run(&mut operator, 129_900, 130_000, ready()).switch_off);

        operator.schedule_off();
        operator.switched_by_hand(140_000);
        assert!(!run(&mut operator, 140_000, 400_000, ready()).switch_off);
    }

    #[test]
    fn emptying_ends_off_and_gives_the_next_fill_more_time() {
        let mut operator = operator();
        let hot = Situation { steam_pressure: Some(1.2), ..ready() };
        run(&mut operator, 0, 100, hot);
        operator.start_procedure(Procedure::Drain, &hot);
        assert!(operator.occupied());
        run(&mut operator, 100, 6_000, hot);
        assert_eq!(operator.permit(), HeatingPermit::default());
        assert!(operator.procedure_outputs().unwrap().water);
        assert!(operator.stop_procedure());
        // Every button also counts as a stop when nothing runs.
        assert!(!operator.stop_procedure());
    }

    #[test]
    fn a_failed_full_check_keeps_the_heaters_off_through_a_power_cut() {
        let mut operator = operator();
        let off = Situation { on: false, ..ready() };
        run(&mut operator, 0, 100, off);
        operator.start_procedure(Procedure::FirstStart, &off);
        for now in [100, 200, 300] {
            operator.advance_procedure(now);
        }
        assert!(run(&mut operator, 400, 9_000, off).save);
        let record = operator.record().clone();
        assert!(record.coffee_not_full);

        let mut again = Operator::new(record);
        run(&mut again, 0, 1_000, ready());
        assert_eq!(again.permit(), HeatingPermit::default());
        assert_eq!(again.status(&ready()).warnings.as_slice(), [Warning::NotFilled]);
    }

    #[test]
    fn settings_are_stored_once_after_the_last_change() {
        let mut operator = operator();
        for step in 0..10 {
            operator.apply(step * 100, OperatorSetting::HotWaterSeconds(20 + step as u8));
            assert!(!operator.tick(&Situation { now: step * 100, ..ready() }).save);
        }
        let saves = (1_000..9_000u64)
            .step_by(100)
            .filter(|now| operator.tick(&Situation { now: *now, ..ready() }).save)
            .count();
        assert_eq!(saves, 1);
        operator.apply(9_000, OperatorSetting::HotWaterSeconds(29));
        assert!(!run(&mut operator, 9_000, 13_000, ready()).save, "nothing changed");
    }
}
