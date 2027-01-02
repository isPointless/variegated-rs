//! Every 16x2 screen, to the column, as they were agreed.

use alloc::string::String;
use core::time::Duration;

use chrono::{NaiveDate, Weekday};
use variegated_buttons::ButtonSet;
use variegated_controller_types::{
    BoilerStatus, BrewStatus, CommsStatus, DutyCycle, GroupBrewControlMode, GroupStatus,
    HexadecimalDutyCycle, HotWaterStatus, ImprovState, MachineMode, NextStart, ParameterValue,
    PreviousBrewInfo, ProcedureStatus, PumpOutput, RoutineCommand, RoutineExecutionStatus, RoutineIndex, RoutineParameter, ScaleStatus, StartupQuestion,
    Status, TeachResult, TeachTarget, Warning, WaterTapStatus,
};
use variegated_shot_plan::{Editor, ShotPlan, Until};

use super::fixtures::{full_context, shapes};
use crate::lcd::{refusal_text, warning_text, Lcd, LcdRows, ShotOutline};
use crate::panel::front::{ClockEdit, PlanRows, StoredStop};
use crate::panel::{Front, Message, Notice, PanelSnapshot, WarningSet};
use crate::profile::MenuProfile;
use crate::tree::{MenuContext, MenuData, MenuId};

fn frame(status: &Status, panel: &PanelSnapshot, shot: ShotOutline, now_ms: u64) -> LcdRows {
    let shape = shapes().swap_remove(0);
    let lcd = Lcd {
        status,
        panel,
        data: shape.data(),
        ctx: MenuContext {
            scale_saved: status.operation.scale.as_ref().is_some_and(|scale| scale.saved),
            ..full_context()
        },
        profile: &MenuProfile::GS3,
        shot,
        now_ms,
    };
    lcd.rows()
}

#[track_caller]
fn shows(frame: LcdRows, first: &str, second: &str) {
    let pad = |text: &str| -> String { alloc::format!("{text:<16}") };
    assert_eq!((frame.row(0), frame.row(1)), (pad(first), pad(second)));
}

fn on_panel(status: &Status, panel: PanelSnapshot) -> LcdRows {
    frame(status, &panel, ShotOutline::default(), 0)
}

fn plain(status: &Status) -> LcdRows {
    on_panel(status, PanelSnapshot::default())
}

/// Well after the last press, when a free brew shows what is and not what was asked for.
fn later(status: &Status) -> LcdRows {
    frame(status, &PanelSnapshot::default(), ShotOutline::default(), 4_000)
}

fn machine() -> Status {
    let mut status = Status { mode: MachineMode::On, ..Status::default() };
    status.current_local_time = NaiveDate::from_ymd_opt(2026, 12, 28).unwrap().and_hms_opt(15, 7, 0);
    let _ = status.boiler_statuses.insert(
        0,
        BoilerStatus { temperature: Some(93.04), pressure: Some(9.04), ..BoilerStatus::default() },
    );
    let _ = status.boiler_statuses.insert(
        1,
        BoilerStatus { temperature: Some(120.4), pressure: Some(1.2), ..BoilerStatus::default() },
    );
    status.operation.steam_heater_on = true;
    status
}

fn brewing(mode: GroupBrewControlMode, seconds: u64, grams: Option<f32>, ml: f32) -> Status {
    let mut status = machine();
    let mut group = GroupStatus {
        is_brewing: true,
        input_flow_rate: Some(2.1),
        output_weight: grams,
        pump_output: PumpOutput::FixedDutyCycle(HexadecimalDutyCycle::from(DutyCycle::new(62))),
        current_brew: Some(BrewStatus {
            brew_time: Duration::from_secs(seconds),
            brew_input_volume: Some(ml),
            shot_state: None,
            extracted_solids: None,
            output_volume: None,
        }),
        ..GroupStatus::default()
    };
    group.control_state.mode = mode;
    group.control_state.values.pressure = 6.5;
    let _ = status.group_statuses.insert(0, group);
    status
}

fn stored_shot(mode: GroupBrewControlMode, grams: Option<f32>) -> Status {
    let mut status = brewing(mode, 27, grams, 38.0);
    status.routine_execution = Some(RoutineExecutionStatus {
        routine_index: RoutineIndex::Function(0),
        current_step: Some(1),
        step_elapsed_time: None,
        total_elapsed_time: None,
        resolved_parameters: Default::default(),
        routine_crc: 0,
    });
    status
}

fn stops(seconds: Option<u16>, millilitres: Option<u16>, grams: Option<u16>) -> ShotOutline {
    ShotOutline { steps: 4, stop: Until { seconds, millilitres, grams } }
}

#[test]
fn at_rest() {
    shows(plain(&machine()), "□ 93.0C    15:07", "■120.4C     1.2b");

    // A connected scale is a mark left of the clock; one that has gone is none.
    let mut weighed = machine();
    let scale = |is_available| variegated_controller_types::PeripheralInfo {
        peripheral_type: variegated_controller_types::PeripheralType::Scale,
        is_available,
    };
    let _ = weighed.peripheral_status.peripherals.insert(0xB5C0, scale(true));
    shows(plain(&weighed), "□ 93.0C  \u{2696} 15:07", "■120.4C     1.2b");
    let _ = weighed.peripheral_status.peripherals.insert(0xB5C0, scale(false));
    shows(plain(&weighed), "□ 93.0C    15:07", "■120.4C     1.2b");

    let mut off = machine();
    off.mode = MachineMode::Off;
    shows(plain(&off), "OFF        15:07", "");
    off.current_local_time = None;
    let next = NextStart { weekday: Weekday::Mon, hour: 6, minute: 30, beyond_a_day: false };
    off.operation.next_start = Some(next);
    shows(plain(&off), "OFF        --:--", "ON AT 06:30");
    off.operation.next_start = Some(NextStart { beyond_a_day: true, ..next });
    shows(plain(&off), "OFF        --:--", "ON MON 06:30");
}

#[test]
fn free_brewing_marks_the_value_the_buttons_change() {
    use GroupBrewControlMode::{FixedDutyCycle, GroupFlowRate, Pressure};
    shows(later(&brewing(Pressure, 27, Some(36.4), 38.2)), "27s   62%  •9.0b", "F2.1  36.4g 38ml");
    shows(later(&brewing(GroupFlowRate, 27, Some(36.4), 38.2)), "27s   62%   9.0b", "•F2.1 36.4g 38ml");

    let mut widest = brewing(FixedDutyCycle, 120, Some(138.0), 138.0);
    let group = widest.group_statuses.get_mut(&0).unwrap();
    group.pump_output = PumpOutput::FixedDutyCycle(HexadecimalDutyCycle::from(DutyCycle::new(100)));
    widest.boiler_statuses.get_mut(&0).unwrap().pressure = Some(10.5);
    shows(later(&widest), "120s•100%  10.5b", "F2.1  138g 138ml");
    // Blank without a scale.
    shows(later(&brewing(Pressure, 27, None, 38.2)), "27s   62%  •9.0b", "F2.1        38ml");

    // A fast flow, as while the group fills: whole ml/s, and the grams keep their place.
    let mut fast = brewing(Pressure, 3, Some(0.4), 30.0);
    fast.group_statuses.get_mut(&0).unwrap().fused_input_flow_rate = Some(12.3);
    shows(later(&fast), "3s    62%  •9.0b", "F12    0.4g 30ml");
    let mut fast = brewing(GroupFlowRate, 3, Some(0.4), 30.0);
    fast.group_statuses.get_mut(&0).unwrap().fused_input_flow_rate = Some(12.3);
    shows(later(&fast), "3s    62%   9.0b", "•F12   0.4g 30ml");
}

#[test]
fn a_press_shows_what_was_asked_for_and_then_what_is() {
    let status = brewing(GroupBrewControlMode::Pressure, 27, None, 38.0);
    let panel = PanelSnapshot { last_press_ms: 30_000, ..Default::default() };
    shows(frame(&status, &panel, ShotOutline::default(), 31_000), "27s   62%  •6.5b", "F2.1        38ml");
    shows(frame(&status, &panel, ShotOutline::default(), 32_500), "27s   62%  •9.0b", "F2.1        38ml");
}

#[test]
fn a_shot_the_panel_cannot_show_still_has_its_stop() {
    let stop = Until { millilitres: Some(80), grams: Some(36), ..Until::default() };
    let mut plan = ShotPlan::default_for(0);
    plan.stop = stop;
    let mut routine = plan.to_routine("Web");
    assert_eq!(ShotOutline::of(&routine).stop, stop);

    routine.steps[0].entry_command.push(RoutineCommand::SetBoilerTemperature(0, ParameterValue::Static(94.0)));
    assert!(ShotPlan::from_routine(&routine).is_none());
    assert_eq!(ShotOutline::of(&routine).stop, stop);

    // Asked for at the start of each run, so what was stored may not be what runs.
    routine.parameters.push(RoutineParameter {
        name: "Yield".into(),
        index: 0,
        default: 36.0,
        unit: None,
        linked_attribute: None,
    });
    assert_eq!(ShotOutline::of(&routine).stop, Until::default());
}

#[test]
fn a_stored_shot_counts_towards_its_stop() {
    use GroupBrewControlMode::{FixedDutyCycle, GroupFlowRate, Pressure};
    let panel = PanelSnapshot::default();
    let by_ml = frame(&stored_shot(Pressure, None), &panel, stops(None, Some(60), None), 0);
    shows(by_ml, "2/4P  F2.1  9.0b", "27s      38/60ml");
    let weighed = stored_shot(GroupFlowRate, Some(20.0));
    let by_weight = stops(None, Some(60), Some(36));
    shows(frame(&weighed, &panel, by_weight, 0), "2/4F  F2.1  9.0b", "27s     20.0/36g");
    let by_time = frame(&stored_shot(FixedDutyCycle, None), &panel, stops(Some(40), None, None), 0);
    shows(by_time, "2/4D  F2.1  9.0b", "27/40s      38ml");
    let no_stop = frame(&stored_shot(Pressure, None), &panel, stops(None, None, None), 0);
    shows(no_stop, "2/4P  F2.1  9.0b", "27s         38ml");
    // Its scale went: the ml count from here on.
    let mut lost = weighed;
    lost.operation.shot_on_volume = true;
    shows(frame(&lost, &panel, by_weight, 0), "2/4F  F2.1  9.0b", "27s      38/60ml");
}

#[test]
fn the_summary_stays_ten_seconds_or_until_a_press() {
    let mut status = machine();
    let previous = PreviousBrewInfo {
        brew_time: Duration::from_millis(27_440),
        brew_input_volume: Some(38.0),
        output_weight: Some(36.0),
        started_at_millis: 72_560,
        stopped_at_millis: 100_000,
    };
    let group = GroupStatus { previous_brew: Some(previous), ..GroupStatus::default() };
    let _ = status.group_statuses.insert(0, group);
    let panel = PanelSnapshot { last_press_ms: 100_000, ..Default::default() };
    let mut failed = status.clone();
    failed.operation.shot_cut_short = true;
    let stopped = frame(&failed, &panel, ShotOutline::default(), 103_000);
    shows(stopped, "STOPPED    27.4s", "38ml         36g");

    let at = |panel, now| frame(&status, panel, ShotOutline::default(), now);
    shows(at(&panel, 103_000), "DONE       27.4s", "38ml         36g");
    assert!(at(&panel, 110_000).row(0).starts_with('□'));
    let pressed = PanelSnapshot { last_press_ms: 102_000, ..panel };
    assert!(at(&pressed, 103_000).row(0).starts_with('□'));
}

#[test]
fn teaching() {
    shows(
        on_panel(&machine(), PanelSnapshot { front: Front::Teach, ..Default::default() }),
        "TEACH",
        "Press 1-4 or 6",
    );
    let mut status = stored_shot(GroupBrewControlMode::Pressure, Some(20.0));
    status.operation.teaching = Some(TeachTarget::Button(1));
    shows(plain(&status), "27s   62%   9.0b", "F2.1  20.0g 38ml");

    let taught = PanelSnapshot { message: Some(Message::Taught), ..Default::default() };
    let mut status = machine();
    let result = TeachResult {
        target: TeachTarget::Button(1),
        saved: true,
        seconds: 27,
        millilitres: Some(38),
        grams: Some(20),
        step: 4,
        steps: 4,
    };
    status.operation.last_teach = Some(result);
    shows(on_panel(&status, taught), "SAVED  38ml  27s", "4/4          20g");
    status.operation.last_teach = Some(TeachResult { saved: false, ..result });
    shows(on_panel(&status, taught), "NOT SAVED    27s", "38ml         20g");
    // The scale dropped out on the way.
    status.operation.last_teach = Some(TeachResult { saved: false, grams: None, ..result });
    shows(on_panel(&status, taught), "NOT SAVED    27s", "38ml");
    status.operation.last_teach =
        Some(TeachResult { target: TeachTarget::HotWater, seconds: 12, ..result });
    shows(on_panel(&status, taught), "SAVED        12s", "");
}

#[test]
fn hot_water() {
    let mut status = machine();
    let _ = status.water_tap_statuses.insert(0, WaterTapStatus { is_dispensing: true });
    status.operation.hot_water = Some(HotWaterStatus { elapsed_seconds: 12, target_seconds: 30 });
    shows(plain(&status), "HOT WATER 12/30s", "■120.4C     1.2b");
    status.operation.teaching = Some(TeachTarget::HotWater);
    shows(plain(&status), "TEACH WATER  12s", "any key = stop");
}

#[test]
fn stored_stops_and_the_missing_scale() {
    let stored = |button, stop| {
        let front = Front::Stored { button, stop, on_web: false };
        on_panel(&machine(), PanelSnapshot { front, ..Default::default() })
    };
    let stop = StoredStop::At { seconds: None, millilitres: Some(40), grams: Some(36) };
    shows(stored(1, stop), "BUTTON 1", "STOP AT      36g");
    let stop = StoredStop::At { seconds: Some(30), millilitres: None, grams: None };
    shows(stored(6, stop), "BUTTON 6", "HOT WATER    30s");
    let front = Front::NoScale { slot: 0 };
    let asking = |status: &Status| on_panel(status, PanelSnapshot { front, ..Default::default() });
    shows(asking(&machine()), "NO SCALE", "START ANYWAY?");
    // Found and being connected to, and then there: the question changes, the shot waits.
    let mut status = machine();
    status.operation.scale = Some(ScaleStatus { connecting: true, ..ScaleStatus::default() });
    shows(asking(&status), "CONNECTING...", "START ANYWAY?");
    status.operation.scale = Some(ScaleStatus { connected: true, ..ScaleStatus::default() });
    shows(asking(&status), "SCALE CONNECTED!", "CONTINUE?");
}

#[test]
fn procedures() {
    let at = |procedure| {
        let mut status = machine();
        status.boiler_statuses.get_mut(&0).unwrap().pressure = Some(6.2);
        status.operation.procedure = Some(procedure);
        plain(&status)
    };
    shows(at(ProcedureStatus::DrainCountdown { seconds: 5 }), "EMPTY SVC IN 5", "Any key = cancel");
    shows(at(ProcedureStatus::Draining { seconds_left: 180 }), "EMPTY SVC - 180s", "Any key = stop");
    shows(at(ProcedureStatus::DrainRefused), "EMPTY SVC", "PRESSURE TOO LOW");
    let pumping = ProcedureStatus::BackflushPumping { round: 3, rounds: 10 };
    shows(at(pumping), "BACKFLUSH   3/10", "6.2b     PUMP ON");
    let resting = ProcedureStatus::BackflushResting { round: 3, rounds: 10, seconds_left: 5 };
    shows(at(resting), "BACKFLUSH   3/10", "6.2b  RELEASE 5s");
    shows(at(ProcedureStatus::OpenBleedScrew), "OPEN BLEED SCREW", "FN = continue");
}

#[test]
fn questions_at_power_up() {
    let mut status = Status::default();
    status.operation.question = Some(StartupQuestion::FirstStart);
    shows(plain(&status), "FIRST START ?", "FN=YES  OTHER=NO");

    let status = Status::default();
    let clock = Front::Clock(ClockEdit::new(Weekday::Mon, 15, 7));
    let panel = PanelSnapshot { front: clock, ..Default::default() };
    shows(on_panel(&status, panel), "SET CLOCK", "MON        15:07");
    // The day blinks, because that is what 1 and 2 change first.
    shows(frame(&status, &panel, ShotOutline::default(), 1_800), "SET CLOCK", "           15:07");

    for (zone, name) in variegated_controller_types::PANEL_TIMEZONES.iter().enumerate() {
        let front = Front::Timezone { zone: zone as u8 };
        let row = on_panel(&status, PanelSnapshot { front, ..Default::default() }).row(1);
        let shown = row.trim_end();
        assert!(!shown.is_empty() && name.ends_with(shown), "{name} shows as {shown:?}");
    }
}

#[test]
fn a_shot_plan_with_its_value_blinking() {
    let rows = PlanRows::of(&Editor::open(None, 1).unwrap());
    let (_, start, end) = rows.blinking.expect("something blinks");
    let front = Front::Plan { slot: 1, rows };
    let panel = PanelSnapshot { front, ..Default::default() };
    let lit = on_panel(&machine(), panel);
    let dark = frame(&machine(), &panel, ShotOutline::default(), 1_800);
    assert_eq!(lit.row(0), dark.row(0));
    assert_eq!(dark.rows[1][start as usize..end as usize].iter().collect::<String>().trim(), "");
    assert!(lit.row(1).contains("80ml"));
}

/// "Falls below" has a character of its own, and a plain `<` stays one.
#[test]
fn falling_below_is_an_arrow() {
    use variegated_shot_plan::{ShotPlan, When};
    let mut plan = ShotPlan::default_for(0);
    plan.steps[0].flow = Some(When::FallsBelow(10));
    plan.steps[0].pressure = Some(When::Below(105));
    let mut editor = Editor::open(Some(&plan.to_routine("x")), 0).unwrap();
    for _ in 0..3 {
        editor.handle(variegated_shot_plan::Edit::NextScreen);
    }
    let front = Front::Plan { slot: 0, rows: PlanRows::of(&editor) };
    let shown = on_panel(&machine(), PanelSnapshot { front, ..Default::default() });
    assert_eq!(shown.row(0).trim_end(), "END:F\u{2198}1.0 P<10.5");
}

/// Steps from the web page mostly name their stop in the last one alone.
#[test]
fn the_stop_of_a_last_step_is_shown() {
    use variegated_shot_plan::ShotPlan;
    let mut plan = ShotPlan::default_for(0);
    plan.stop = Default::default();
    plan.steps[0].until.grams = Some(36);
    assert_eq!(ShotOutline::of(&plan.to_routine("x")).stop.grams, Some(36));
}

#[test]
fn warnings_flash_one_second_in_six_and_take_turns() {
    let mut status = machine();
    let _ = status.operation.warnings.push(Warning::TankEmpty);
    let _ = status.operation.warnings.push(Warning::NotFilled);
    let panel = PanelSnapshot::default();
    let at = |panel: &PanelSnapshot, now| frame(&status, panel, ShotOutline::default(), now);
    assert!(at(&panel, 4_999).row(0).starts_with('□'));
    shows(at(&panel, 5_000), "TANK EMPTY", "");
    assert!(at(&panel, 6_000).row(0).starts_with('□'));
    shows(at(&panel, 11_500), "SYSTEM", "NOT FILLED");
    let muted = PanelSnapshot { muted: WarningSet::of(&[Warning::TankEmpty]), ..panel };
    shows(at(&muted, 5_000), "SYSTEM", "NOT FILLED");
}

#[test]
fn pairing_shows_itself_now_and_then() {
    let mut status = machine();
    status.comms_status = Some(CommsStatus {
        timestamp: None,
        wifi_connected: false,
        wifi_rssi: None,
        peripheral_connection_status: Default::default(),
        improv: ImprovState::AwaitingAuthorization,
        sntp_sync_seq: 0,
        wifi_ssid: Default::default(),
        wifi_ip: None,
    });
    status.comms_status_age = Some(Duration::from_millis(100));
    let panel = PanelSnapshot { pairing_since_ms: Some(1_000), ..Default::default() };
    let at = |now| frame(&status, &panel, ShotOutline::default(), now);
    shows(at(3_900), "WIFI SETUP", "READY TO PAIR");
    assert!(at(4_000).row(0).starts_with('□'));
    shows(at(6_500), "WIFI SETUP", "READY TO PAIR");
}

#[test]
fn the_menu_is_in_capitals_and_a_question_names_the_scale() {
    let open = |menu| {
        let mut state = crate::machine::MenuMachine::closed();
        let _ = state.handle_open(menu);
        PanelSnapshot { state, ..Default::default() }
    };
    shows(on_panel(&machine(), open(MenuId::Advanced)), "ADVANCED     1/8", "LEDS OFF     OFF");
    shows(on_panel(&machine(), open(MenuId::Settings)), "SETTINGS    1/15", "BREW TEMP   94.0");

    let mut status = machine();
    status.operation.scale = Some(ScaleStatus {
        name: "LUNAR-A1B2C3".try_into().unwrap(),
        connected: true,
        saved: false,
        connecting: false,
    });
    shows(on_panel(&status, open(MenuId::SaveScale)), "LUNAR-A1B2C3", "SAVE ?   3 = YES");
    status.operation.scale.as_mut().unwrap().saved = true;
    shows(on_panel(&status, open(MenuId::SaveScale)), "LUNAR-A1B2C3", "FORGET ? 3 = YES");

    let mut test = open(MenuId::ButtonTest);
    test.buttons = ButtonSet::from_bits(0b10);
    shows(on_panel(&machine(), test), "HOLD 4 TO EXIT", "  1 # 3 4 5 6");
}

#[test]
fn a_refusal_shows_over_the_menu_for_three_seconds() {
    use variegated_controller_types::RefusalReason;
    let mut state = crate::machine::MenuMachine::closed();
    let _ = state.handle_open(MenuId::Root);
    let notice = Some(Notice::new(RefusalReason::ClockIsAutomatic, 0));
    let panel = PanelSnapshot { state, notice, ..Default::default() };
    let at = |now| frame(&machine(), &panel, ShotOutline::default(), now);
    shows(at(2_999), "CLOCK IS SET BY", "THE INTERNET");
    assert!(at(3_000).row(0).starts_with("MENU"));
    for reason in [RefusalReason::NothingOnScale, RefusalReason::MadeOnWeb, RefusalReason::Busy] {
        let (first, second) = refusal_text(reason);
        assert!(first.len() <= 16 && second.len() <= 16);
    }
    assert!(warning_text(Warning::LevelProbeBad).0.len() <= 16);
}

#[test]
fn a_display_with_its_own_shot_screen_only_gets_warnings_over_it() {
    let status = stored_shot(GroupBrewControlMode::Pressure, None);
    let panel = PanelSnapshot { front: Front::Teach, ..Default::default() };
    let shape = shapes().swap_remove(0);
    let data: MenuData = shape.data();
    let mut lcd = Lcd {
        status: &status,
        panel: &panel,
        data,
        ctx: full_context(),
        profile: &MenuProfile::GS3,
        shot: ShotOutline::default(),
        now_ms: 0,
    };
    assert_eq!(lcd.card(), None);
    let resting = machine();
    lcd.status = &resting;
    assert!(lcd.card().is_some());
}

#[test]
fn a_shot_for_the_web_page_shows_where_it_stops() {
    let at = |seconds, millilitres, grams| {
        let stop = StoredStop::At { seconds, millilitres, grams };
        let front = Front::Stored { button: 1, stop, on_web: true };
        on_panel(&machine(), PanelSnapshot { front, ..Default::default() })
    };
    shows(at(None, Some(80), Some(36)), "EDIT ON WEB PAGE", " --s   80ml  36g");
    shows(at(Some(120), Some(250), Some(250)), "EDIT ON WEB PAGE", " 120s 250ml 250g");
}
