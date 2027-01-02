//! Running the machine from its six buttons, one finger at a time.
//!
//! These go through [`PanelHost::sample_buttons`] with real press lengths, so the recogniser, the
//! holds and the "nothing counts until everything is up" rule are all in the test, the way they
//! are on the machine.

use alloc::vec::Vec;

use variegated_buttons::ButtonSet;
use variegated_controller_types::{
    Configuration, GroupStatus, HotWaterStatus, MachineCommand, MachineMode, Operation,
    OperatorSettings, Procedure, ProcedureStatus, RoutineExecutionStatus, RoutineIndex, ScaleStatus,
    StartupQuestion, Status, TeachTarget, Warning, WaterTapStatus,
};
use variegated_shot_plan::{ShotPlan, Until};

use super::front::{ButtonShot, ClockField, Front, Message, StoredStop};
use super::layout::PanelLayout;
use super::lights::Effect;
use super::PanelHost;
use crate::profile::MenuProfile;
use crate::tree::MenuId;

/// A machine with fingers on it. Time moves in 10 ms samples, like the firmware's loop.
struct Bench {
    host: PanelHost,
    now: u64,
    sent: Vec<MachineCommand>,
}

const SHORT: u64 = 150;

impl Bench {
    fn new(status: &Status) -> Self {
        let host = PanelHost::new(MenuProfile::GS3, Some(PanelLayout::Gs3), Default::default());
        let mut bench = Self { host, now: 1_000, sent: Vec::new() };
        bench.host.update_configuration(&Configuration {
            operator: Some(OperatorSettings::default()),
            ..Configuration::default()
        });
        bench.status(status);
        bench.wait(200);
        bench
    }

    fn status(&mut self, status: &Status) {
        self.host.update_status(status, self.now);
    }

    /// These buttons (1-6) are down for this long.
    fn down(&mut self, buttons: &[u8], ms: u64) {
        let bits = buttons.iter().fold(0, |bits, button| bits | 1 << (button - 1));
        let end = self.now + ms;
        while self.now < end {
            self.now += 10;
            self.sent.extend(self.host.sample_buttons(ButtonSet::from_bits(bits), self.now));
            self.sent.extend(self.host.tick(self.now));
        }
    }

    fn wait(&mut self, ms: u64) {
        self.down(&[], ms);
    }

    fn press(&mut self, button: u8) {
        self.down(&[button], SHORT);
        self.wait(100);
    }

    /// What was sent since the last look, without the "a button was pressed" that goes with
    /// every press.
    fn sent(&mut self) -> Vec<MachineCommand> {
        core::mem::take(&mut self.sent)
            .into_iter()
            .filter(|command| !matches!(command, MachineCommand::Operate(Operation::ButtonPressed)))
            .collect()
    }

    fn operations(&mut self) -> Vec<Operation> {
        self.sent()
            .into_iter()
            .map(|command| match command {
                MachineCommand::Operate(operation) => operation,
                _ => panic!("sent something that is not an operation"),
            })
            .collect()
    }

    /// Hold FN until the Teach screen is up, and let go.
    fn open_teach(&mut self) {
        self.down(&[5], 1_600);
        self.wait(100);
        assert_eq!(self.host.front(), Front::Teach);
    }
}

fn on() -> Status {
    Status { mode: MachineMode::On, ..Status::default() }
}

fn brewing() -> Status {
    let mut status = on();
    let _ = status.group_statuses.insert(0, GroupStatus { is_brewing: true, ..GroupStatus::default() });
    status
}

fn shot(index: RoutineIndex) -> Status {
    let mut status = brewing();
    status.routine_execution = Some(RoutineExecutionStatus {
        routine_index: index,
        current_step: Some(0),
        step_elapsed_time: None,
        total_elapsed_time: None,
        resolved_parameters: Default::default(),
        routine_crc: 0,
    });
    status
}

fn hot_water() -> Status {
    let mut status = on();
    let _ = status.water_tap_statuses.insert(0, WaterTapStatus { is_dispensing: true });
    status.operation.hot_water = Some(HotWaterStatus { elapsed_seconds: 1, target_seconds: 12 });
    status
}

fn during(procedure: ProcedureStatus) -> Status {
    let mut status = on();
    status.operation.procedure = Some(procedure);
    status
}

// ---- starting and stopping ----------------------------------------------------------------

#[test]
fn the_button_that_started_a_shot_stops_it_on_the_way_down_and_starts_nothing_on_the_way_up() {
    let mut bench = Bench::new(&on());
    bench.press(2);
    assert!(matches!(bench.sent()[..], [MachineCommand::RunRoutine(RoutineIndex::Function(1), None)]));

    bench.status(&shot(RoutineIndex::Function(1)));
    bench.down(&[2], 60);
    assert!(matches!(bench.sent()[..], [MachineCommand::CancelRoutine]), "before it is let go");
    bench.status(&on());
    bench.down(&[2], 2_000);
    bench.wait(100);
    assert!(bench.sent().is_empty());
    // And the next press is an ordinary one again.
    bench.press(2);
    assert_eq!(bench.sent().len(), 1);
}

#[test]
fn any_other_button_stops_a_shot_when_it_comes_up() {
    for button in [1, 3, 4, 5, 6] {
        let mut bench = Bench::new(&shot(RoutineIndex::Function(1)));
        bench.down(&[button], SHORT);
        assert!(bench.sent().is_empty(), "button {button} is still down");
        bench.wait(100);
        assert!(matches!(bench.sent()[..], [MachineCommand::CancelRoutine]), "button {button}");
    }
}

#[test]
fn free_brewing_is_steered_with_three_buttons_and_stopped_with_two() {
    let mut bench = Bench::new(&brewing());
    for button in [1, 2, 3] {
        bench.press(button);
        assert!(matches!(bench.sent()[..], [MachineCommand::SetGroupBrewControlTarget(0, ..)]));
    }
    bench.press(6);
    assert!(bench.sent().is_empty());
    bench.press(4);
    assert!(matches!(bench.sent()[..], [MachineCommand::StopBrewing(0)]));
    bench.down(&[5], 60);
    assert!(matches!(bench.sent()[..], [MachineCommand::StopBrewing(0)]), "5 started it");
}

#[test]
fn turning_a_free_brew_all_the_way_down_leaves_the_pump_running() {
    let mut bench = Bench::new(&brewing());
    for _ in 0..60 {
        bench.press(1);
    }
    let last = bench.sent().pop().unwrap();
    let MachineCommand::SetGroupBrewControlTarget(_, mode, Some(values)) = last else { panic!() };
    assert_ne!(mode, variegated_controller_types::GroupBrewControlMode::Off);
    assert_eq!(values.duty_cycle.map(|duty| duty.value()), Some(10));
}

#[test]
fn hot_water_stops_on_the_press_of_its_own_button_and_the_release_of_others() {
    let mut bench = Bench::new(&hot_water());
    bench.down(&[6], 60);
    assert!(matches!(bench.sent()[..], [MachineCommand::StopPumpingToWaterTap(0)]));

    let mut bench = Bench::new(&hot_water());
    bench.press(1);
    assert!(matches!(bench.sent()[..], [MachineCommand::StopPumpingToWaterTap(0)]));
}

#[test]
fn a_shot_from_elsewhere_can_be_taken_over() {
    let mut bench = Bench::new(&shot(RoutineIndex::Custom(0)));
    bench.press(3);
    assert!(matches!(bench.sent()[..], [MachineCommand::TakeOverRoutine]));
}

// ---- power and combinations ---------------------------------------------------------------

#[test]
fn three_switches_on_and_five_with_three_switches_off_without_coming_back_on() {
    let mut bench = Bench::new(&Status::default());
    bench.press(3);
    assert!(matches!(bench.sent()[..], [MachineCommand::SetMachineMode(MachineMode::On)]));

    let mut bench = Bench::new(&on());
    bench.down(&[5], 20);
    bench.down(&[5, 3], 1_000);
    assert!(matches!(bench.sent()[..], [MachineCommand::SetMachineMode(MachineMode::Off)]));
    bench.status(&Status::default());
    // One finger leaves later than the other.
    bench.down(&[3], 200);
    bench.wait(200);
    assert!(bench.sent().is_empty());
}

#[test]
fn a_short_five_with_one_backflushes() {
    let mut bench = Bench::new(&on());
    bench.down(&[5, 1], SHORT);
    bench.wait(100);
    assert_eq!(bench.operations(), [Operation::StartProcedure(Procedure::Backflush)]);
}

#[test]
fn emptying_the_steam_boiler_needs_both_buttons_for_two_and_a_half_seconds() {
    // 6 comes a second late, which is where people hesitate.
    let mut bench = Bench::new(&on());
    bench.down(&[5], 1_000);
    bench.down(&[5, 6], 2_300);
    assert!(bench.operations().is_empty());
    bench.down(&[5, 6], 400);
    assert_eq!(bench.operations(), [Operation::StartProcedure(Procedure::Drain)]);

    // Letting go of the combination doesn't cancel the countdown it started; a new press does.
    bench.status(&during(ProcedureStatus::DrainCountdown { seconds: 5 }));
    bench.down(&[5], 100);
    bench.wait(200);
    assert!(bench.operations().is_empty());
    bench.press(3);
    assert_eq!(bench.operations(), [Operation::StopProcedure]);
}

#[test]
fn letting_one_go_too_early_empties_nothing() {
    let mut bench = Bench::new(&on());
    bench.down(&[5, 6], 1_500);
    bench.down(&[5], 3_000);
    bench.wait(200);
    assert!(bench.sent().is_empty());
    assert_eq!(bench.host.front(), Front::None);
}

// ---- warnings -----------------------------------------------------------------------------

#[test]
fn a_press_that_clears_an_alarm_does_nothing_else() {
    let mut status = on();
    let _ = status.operation.warnings.push(Warning::NoPressure);
    let mut bench = Bench::new(&status);
    bench.down(&[1], SHORT);
    bench.wait(100);
    assert!(bench.sent().is_empty());
    // One that stays until its cause is gone is no reason to block the panel.
    let mut status = on();
    let _ = status.operation.warnings.push(Warning::HeatDisabled);
    let mut bench = Bench::new(&status);
    bench.press(1);
    assert_eq!(bench.sent().len(), 1);
}

#[test]
fn a_warning_from_before_the_shot_is_quiet_during_it() {
    let mut status = on();
    let _ = status.operation.warnings.push(Warning::HeatDisabled);
    let mut bench = Bench::new(&status);
    let mut running = shot(RoutineIndex::Function(0));
    running.operation.warnings = status.operation.warnings.clone();
    let _ = running.operation.warnings.push(Warning::ScaleLost);
    // The scale went during the shot, not with its first status.
    let mut start = running.clone();
    start.operation.warnings.pop();
    bench.status(&start);
    bench.status(&running);
    assert!(bench.host.snapshot().muted.contains(Warning::HeatDisabled));
    assert!(!bench.host.snapshot().muted.contains(Warning::ScaleLost));
    bench.status(&status);
    assert!(!bench.host.snapshot().muted.contains(Warning::HeatDisabled));
}

// ---- Teach --------------------------------------------------------------------------------

#[test]
fn letting_go_after_opening_teach_stays_there_and_five_goes_on_to_the_menu() {
    let mut bench = Bench::new(&on());
    bench.open_teach();
    assert!(!bench.host.menu().is_open());
    bench.press(5);
    assert_eq!(bench.host.front(), Front::None);
    assert_eq!(bench.host.menu().top(), Some(MenuId::Root));
}

#[test]
fn a_button_on_the_opening_screen_teaches_it() {
    for (button, target) in [(2, TeachTarget::Button(2)), (6, TeachTarget::HotWater)] {
        let mut bench = Bench::new(&on());
        bench.open_teach();
        bench.press(button);
        assert_eq!(bench.operations(), [Operation::Teach(target)]);
        assert_eq!(bench.host.front(), Front::None);
    }
}

#[test]
fn while_off_it_only_shows_what_is_stored() {
    let mut bench = Bench::new(&Status::default());
    bench.host.set_button_shots(1, core::array::from_fn(|slot| ButtonShot::of(slot, None)));
    bench.open_teach();
    bench.press(1);
    let stop = StoredStop::At { seconds: None, millilitres: Some(40), grams: None };
    assert_eq!(bench.host.front(), Front::Stored { button: 1, stop, on_web: false });
    bench.press(6);
    let stop = StoredStop::At { seconds: Some(12), millilitres: None, grams: None };
    assert_eq!(bench.host.front(), Front::Stored { button: 6, stop, on_web: false });
    assert!(bench.sent().is_empty());
    bench.wait(5_100);
    assert_eq!(bench.host.front(), Front::Teach);
}

#[test]
fn the_opening_screen_goes_away_by_itself() {
    let mut bench = Bench::new(&on());
    bench.open_teach();
    bench.wait(30_000);
    assert_eq!(bench.host.front(), Front::None);
}

// ---- a weight shot without a scale --------------------------------------------------------

#[test]
fn a_weight_shot_asks_first_when_there_is_no_scale() {
    let shots = || {
        let mut plan = ShotPlan::default_for(0);
        plan.stop = Until { seconds: None, millilitres: Some(40), grams: Some(36) };
        let routine = plan.to_routine("Button 1");
        core::array::from_fn(|slot| ButtonShot::of(slot, (slot == 0).then_some(&routine)))
    };
    let mut bench = Bench::new(&on());
    bench.host.set_button_shots(1, shots());
    bench.press(1);
    assert!(bench.sent().is_empty());
    assert_eq!(bench.host.front(), Front::NoScale { slot: 0 });
    bench.press(1);
    assert_eq!(bench.operations(), [Operation::RunWithoutScale(RoutineIndex::Function(0))]);

    // Any other button means never mind, and does not do its own thing either.
    bench.press(1);
    bench.press(2);
    assert!(bench.sent().is_empty());
    assert_eq!(bench.host.front(), Front::None);

    let mut status = on();
    status.operation.scale = Some(ScaleStatus { connected: true, ..ScaleStatus::default() });
    bench.status(&status);
    bench.press(1);
    assert!(matches!(bench.sent()[..], [MachineCommand::RunRoutine(..)]));

    // Asked without a scale, and it connects while the question is up: yes runs the shot as
    // usual, by weight, and nothing starts until then.
    bench.status(&on());
    bench.press(1);
    assert_eq!(bench.host.front(), Front::NoScale { slot: 0 });
    bench.status(&status);
    assert!(bench.sent().is_empty());
    bench.press(1);
    assert!(matches!(bench.sent()[..], [MachineCommand::RunRoutine(..)]));
}

// ---- shot plans ---------------------------------------------------------------------------

#[test]
fn holding_a_button_on_the_opening_screen_edits_its_shot_and_five_saves_it() {
    let mut bench = Bench::new(&on());
    bench.open_teach();
    bench.down(&[2], 700);
    assert_eq!(bench.host.wanted_plan(), Some(RoutineIndex::Function(1)));
    let now = bench.now;
    bench.host.provide_plan(None, now);
    bench.down(&[2], 1_000);
    bench.wait(100);
    let Front::Plan { slot: 1, rows } = bench.host.front() else { panic!("not editing") };
    assert_eq!(rows.row(0).trim_end(), "STOP SHOT AT");
    // Its button blinks, because the screen doesn't say which one it is.
    let lights = bench.host.button_lights(bench.now).unwrap();
    assert_eq!(lights[1].effect, Effect::Blinking);
    assert_eq!(lights[0].effect, Effect::Off);

    // Time, then ml: up from 80, and quickly once it is held.
    bench.press(3);
    bench.press(2);
    let slow = rows_of(&bench);
    assert!(slow.contains("81ml"), "{slow:?}");
    bench.down(&[2], 2_500);
    bench.wait(100);
    let fast = rows_of(&bench);
    assert_ne!(slow, fast);

    bench.press(5);
    assert!(bench.sent().is_empty());
    let saved = bench.host.take_plan_to_save().expect("saved");
    let MachineCommand::UpdateRoutine(RoutineIndex::Function(1), routine) = saved else { panic!() };
    assert!(ShotPlan::from_routine(&routine).unwrap().stop.millilitres.unwrap() > 90);
    assert_eq!(bench.host.snapshot().message, Some(Message::Saved));
    assert!(bench.host.take_plan_to_save().is_none());
}

fn rows_of(bench: &Bench) -> alloc::string::String {
    let Front::Plan { rows, .. } = bench.host.front() else { panic!("not editing") };
    rows.row(1).into()
}

#[test]
fn four_on_the_first_value_leaves_without_saving() {
    let mut bench = Bench::new(&on());
    bench.open_teach();
    bench.down(&[1], 700);
    let now = bench.now;
    bench.host.provide_plan(None, now);
    bench.wait(100);
    bench.press(2);
    bench.press(4);
    assert_eq!(bench.host.front(), Front::Teach);
    assert!(bench.host.take_plan_to_save().is_none());
}

// ---- the questions at power-up ------------------------------------------------------------

fn asking(question: StartupQuestion) -> Status {
    let mut status = Status::default();
    status.operation.question = Some(question);
    status
}

#[test]
fn the_clock_question_is_answered_or_skipped_and_goes_away_with_internet_time() {
    let mut bench = Bench::new(&asking(StartupQuestion::Clock));
    let Front::Clock(clock) = bench.host.front() else { panic!("not asked") };
    assert_eq!(clock.field(), ClockField::Weekday);
    bench.press(3);
    bench.press(2);
    // 3 answers the question instead of switching the machine on.
    bench.press(5);
    let operations = bench.operations();
    assert!(matches!(operations[..], [Operation::SetClock(time)] if time.hour == 13), "{operations:?}");

    let mut bench = Bench::new(&asking(StartupQuestion::Clock));
    bench.press(4);
    assert_eq!(bench.operations(), [Operation::SkipQuestion]);

    let mut bench = Bench::new(&asking(StartupQuestion::Timezone));
    assert!(matches!(bench.host.front(), Front::Timezone { .. }));
    bench.status(&Status::default());
    assert_eq!(bench.host.front(), Front::None);
}

#[test]
fn the_first_start_question_and_routine_run_on_two_buttons() {
    let mut bench = Bench::new(&asking(StartupQuestion::FirstStart));
    bench.press(5);
    assert_eq!(bench.operations(), [Operation::StartProcedure(Procedure::FirstStart)]);
    bench.press(3);
    assert_eq!(bench.operations(), [Operation::DeclineFirstStart]);

    bench.status(&during(ProcedureStatus::OpenBleedScrew));
    bench.press(5);
    bench.press(4);
    bench.press(1);
    assert_eq!(bench.operations(), [Operation::AdvanceProcedure, Operation::StepProcedureBack]);
}

// ---- the menu -----------------------------------------------------------------------------

#[test]
fn erasing_everything_takes_five_seconds_on_the_reset_screen() {
    let mut bench = Bench::new(&Status::default());
    assert!(bench.host.open_menu(MenuId::ResetToDefaults));
    bench.press(3);
    bench.down(&[3], 4_500);
    bench.wait(200);
    assert!(bench.sent().is_empty());
    bench.down(&[3], 5_100);
    assert_eq!(bench.operations(), [Operation::ResetToDefaults]);
}

#[test]
fn a_message_shows_news_and_not_what_was_already_so() {
    let mut status = on();
    status.operation.scale = Some(ScaleStatus { connected: true, ..ScaleStatus::default() });
    let mut bench = Bench::new(&status);
    assert_eq!(bench.host.snapshot().message, None);
    bench.status(&on());
    assert_eq!(bench.host.snapshot().message, Some(Message::ScaleLost));
    bench.wait(3_100);
    assert_eq!(bench.host.snapshot().message, None);
    bench.status(&status);
    assert_eq!(bench.host.snapshot().message, Some(Message::ScaleConnected));
}

#[test]
fn a_shot_that_only_the_web_page_can_edit_still_shows_where_it_stops() {
    use variegated_controller_types::RoutineCommand;
    let mut plan = ShotPlan::default_for(0);
    plan.stop = Until { seconds: None, millilitres: Some(80), grams: Some(36) };
    let mut routine = plan.to_routine("Web");
    // Closing the group for a rest is something the plan screens don't have.
    routine.steps[0].entry_command[0] = RoutineCommand::SetGroupOff(0);

    let mut bench = Bench::new(&on());
    bench.open_teach();
    bench.down(&[1], 700);
    let now = bench.now;
    bench.host.provide_plan(Some(&routine), now);
    bench.wait(100);
    let stop = StoredStop::At { seconds: None, millilitres: Some(80), grams: Some(36) };
    assert_eq!(bench.host.front(), Front::Stored { button: 1, stop, on_web: true });
    bench.wait(5_100);
    assert_eq!(bench.host.front(), Front::Teach);
    assert!(bench.host.take_plan_to_save().is_none());
}
