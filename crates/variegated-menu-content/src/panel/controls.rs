//! Running the whole machine from its six buttons.
//!
//! The half of [`PanelHost`] that only a panel with [`crate::MenuProfile::on_machine`] uses: the
//! Teach screen, the shot plans, the combinations, the questions at power-up, and stopping what
//! runs. What a button *means* in the plain screens is still [`super::layout`]'s; this decides
//! which screen is asking.
//!
//! Two rules hold everywhere, and most of the care here goes into them:
//!
//! - **The button that started something stops it on the way down, the others on the way up.**
//!   Stopping a shot on time matters; a stray touch while reaching past the panel does not.
//! - **After a stop, a combination or a finished hold nothing counts until every button is up.**
//!   Otherwise letting go of the button that stopped a shot would start the next one.

use alloc::vec;
use alloc::vec::Vec;

use chrono::{Datelike, NaiveDateTime, Timelike, Weekday};
use heapless::String;
use variegated_buttons::{ButtonEvent, ButtonEventRecognizer, ButtonSet, HOLD_EVENT_OFFSET_MS};
use variegated_controller_types::routines::core::Routine;
use variegated_controller_types::timezone::TIMEZONE_NAME_LEN;
use variegated_controller_types::{
    ImprovState, InputCommand, MachineCommand, MachineMode, Operation, Procedure, ProcedureStatus,
    RefusalReason, RoutineIndex, StartupQuestion, Status, TeachTarget,
};
use variegated_shot_plan::{Edit, Editor, Outcome};

use super::front::{
    hot_water_stop, stepped_zone, zone_position, zone_setting, ButtonShot, ClockEdit, Front, StoredStop,
    Message, PlanRows, WarningSet, NO_SCALE_MS, STORED_MS, TEACH_TIMEOUT_MS,
};
use super::layout::{PanelHold, PanelLayout, PanelMeaning, BACKFLUSH, POWER};
use super::lights::{BREW_BUTTON, FUNCTION_BUTTONS, WATER_BUTTON};
use super::screen::DisplayMode;
use super::{group, PanelHost};
use crate::tree::MenuId;

/// The button that says yes, saves and goes on: 5.
pub const FN: usize = BREW_BUTTON;

/// A held button changes a value this often.
const REPEAT_MS: u64 = 150;
/// Held this long it goes in bigger steps.
const REPEAT_FAST_AFTER_MS: u64 = 1_500;
const REPEAT_FAST_STEP: i16 = 5;

const TAP: variegated_controller_types::WaterTapIndex = 0;

/// What has the machine right now, as far as its buttons are concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Running {
    #[default]
    Nothing,
    FreeBrew,
    /// A shot on one of the buttons, being taught or not.
    ButtonShot(usize),
    /// Any other routine, started from the menu, the web page or a schedule.
    OtherShot,
    /// Being taught or not.
    HotWater,
    Drain,
    Backflush,
    FirstStart,
}

impl Running {
    fn of(status: &Status) -> Self {
        let operation = &status.operation;
        match operation.procedure {
            Some(ProcedureStatus::DrainCountdown { .. } | ProcedureStatus::Draining { .. }) => {
                return Running::Drain;
            }
            Some(
                ProcedureStatus::BackflushPumping { .. } | ProcedureStatus::BackflushResting { .. },
            ) => return Running::Backflush,
            Some(
                ProcedureStatus::OpenBleedScrew
                | ProcedureStatus::FillingCoffee { .. }
                | ProcedureStatus::ShutBleedScrew
                | ProcedureStatus::CheckingFull
                | ProcedureStatus::CoffeeNotFull,
            ) => return Running::FirstStart,
            // A closing message; it holds nothing up.
            Some(
                ProcedureStatus::DrainRefused
                | ProcedureStatus::BackflushNoPressure
                | ProcedureStatus::BackflushDone
                | ProcedureStatus::CoffeeTooHot,
            )
            | None => {}
        }
        match operation.teaching {
            Some(TeachTarget::Button(button)) => return Running::ButtonShot(button.saturating_sub(1) as usize),
            Some(TeachTarget::HotWater) => return Running::HotWater,
            None => {}
        }
        if let Some(routine) = &status.routine_execution {
            return match routine.routine_index {
                RoutineIndex::Function(slot) if (slot as usize) < FUNCTION_BUTTONS => {
                    Running::ButtonShot(slot as usize)
                }
                _ => Running::OtherShot,
            };
        }
        if status.any_group_brewing() {
            Running::FreeBrew
        } else if status.any_water_tap_dispensing() {
            Running::HotWater
        } else {
            Running::Nothing
        }
    }

    /// The button this belongs to, which is the one that blinks.
    fn button(self) -> Option<usize> {
        match self {
            Running::Nothing | Running::OtherShot => None,
            Running::ButtonShot(slot) => Some(slot),
            Running::FreeBrew | Running::FirstStart => Some(FN),
            Running::HotWater | Running::Drain => Some(WATER_BUTTON),
            Running::Backflush => Some(0),
        }
    }

    /// The button that stops it on the way down: the one that started it. A combination has none,
    /// because there the buttons are still being let go when it starts.
    fn stops_on_press(self) -> Option<usize> {
        match self {
            Running::FreeBrew | Running::ButtonShot(_) | Running::HotWater => self.button(),
            _ => None,
        }
    }

    fn stop_command(self) -> Option<MachineCommand> {
        Some(match self {
            Running::Nothing | Running::FirstStart => return None,
            Running::FreeBrew => MachineCommand::StopBrewing(group()),
            Running::ButtonShot(_) | Running::OtherShot => MachineCommand::CancelRoutine,
            Running::HotWater => MachineCommand::StopPumpingToWaterTap(TAP),
            Running::Drain | Running::Backflush => MachineCommand::Operate(Operation::StopProcedure),
        })
    }

    /// Water runs and time counts: the display has better things to do than repeat old warnings.
    fn is_a_shot(self) -> bool {
        matches!(self, Running::FreeBrew | Running::ButtonShot(_) | Running::OtherShot)
    }
}

/// A button held to change a value quickly.
#[derive(Debug, Clone, Copy)]
struct Repeat {
    by: i16,
    since: u64,
    next: u64,
}

/// What the on-machine controls remember between presses.
#[derive(Default)]
pub(super) struct Controls {
    pub(super) front: Front,
    /// When the front screen goes away by itself.
    front_until: Option<u64>,
    /// The machine asked for this screen, rather than the user.
    asked: bool,
    editor: Option<(u8, Editor)>,
    plan_wanted: Option<u8>,
    plan_to_save: Option<(u8, Routine)>,
    shots: Option<[ButtonShot; FUNCTION_BUTTONS]>,

    pub(super) recognizer: ButtonEventRecognizer,
    /// Which buttons are down, once sampling has begun.
    down: Option<ButtonSet>,
    /// Nothing counts until every button is up.
    ignoring: bool,
    repeat: Option<Repeat>,
    pub(super) last_press_ms: u64,

    // ---- from `Status` ----
    seen_status: bool,
    pub(super) running: Running,
    question: Option<StartupQuestion>,
    closing_message: bool,
    /// A warning is up that any button takes away.
    alarm: bool,
    /// Warnings from before the shot, kept quiet until it is over.
    pub(super) muted: WarningSet,
    scale_connected: bool,
    teach_count: u8,
    improv: ImprovState,
    pub(super) pairing_since_ms: Option<u64>,
    dose: Option<f32>,
    local_time: Option<NaiveDateTime>,

    pub(super) timezone: String<TIMEZONE_NAME_LEN>,
    pub(super) message: Option<(Message, u64)>,
}

fn single(set: ButtonSet) -> Option<usize> {
    let bits = set.bits();
    (bits.count_ones() == 1).then(|| bits.trailing_zeros() as usize)
}

fn operate(operation: Operation) -> Vec<MachineCommand> {
    vec![MachineCommand::Operate(operation)]
}

impl PanelHost {
    // ---- what the machine is doing ---------------------------------------------------------

    /// Take what these controls need out of a `Status`.
    pub(super) fn update_controls(&mut self, status: &Status, now_ms: u64) {
        let operation = &status.operation;
        let running = Running::of(status);
        let scale = operation.scale.as_ref().is_some_and(|scale| scale.connected);
        let improv = status.comms_status.as_ref().map(|comms| comms.improv).unwrap_or_default();
        let dose = status.pending_shot_annotations.dose_weight();
        let controls = &mut self.controls;

        if running.is_a_shot() != controls.running.is_a_shot() {
            controls.muted = if running.is_a_shot() {
                WarningSet::of(&operation.warnings)
            } else {
                WarningSet::default()
            };
        }

        // News, which needs a before to compare with. The first status has none, and what it
        // reports happened before anybody was looking.
        let mut news = None;
        if controls.seen_status {
            if improv != controls.improv && improv == ImprovState::Provisioned {
                news = Some(Message::WifiConnected);
            }
            if scale && !controls.scale_connected {
                news = Some(Message::ScaleConnected);
            }
            // Switching off lets the scale go on purpose, and during a shot there is a warning.
            if !scale && controls.scale_connected && status.mode == MachineMode::On && !running.is_a_shot() {
                news = Some(Message::ScaleLost);
            }
            if dose != controls.dose && dose.is_some_and(f32::is_finite) {
                news = dose.map(Message::Dose);
            }
            if operation.teach_count != controls.teach_count {
                news = Some(Message::Taught);
            }
        }
        controls.seen_status = true;
        controls.running = running;
        controls.scale_connected = scale;
        controls.dose = dose;
        controls.teach_count = operation.teach_count;
        controls.closing_message = operation.procedure.is_some() && running == Running::Nothing;
        controls.alarm = operation.warnings.iter().any(|warning| warning.clears_on_button());
        controls.local_time = status.current_local_time;
        let pairing =
            !matches!(improv, ImprovState::Stopped | ImprovState::Provisioned);
        controls.pairing_since_ms = match controls.pairing_since_ms {
            Some(since) if pairing => Some(since),
            _ => pairing.then_some(now_ms),
        };
        controls.improv = improv;
        if let Some(news) = news {
            self.show(news, now_ms);
        }

        if operation.question != self.controls.question {
            self.controls.question = operation.question;
            // Answered, or internet time came in: the question goes away by itself.
            if self.controls.asked {
                self.leave_front();
            }
            self.open_question();
        }

        // Whatever took the machine also takes the screen. A shot plan being edited stays, under
        // the shot, because throwing away somebody's work is worse.
        let taken = self.controls.running != Running::Nothing || self.controls.question.is_some();
        if taken {
            if self.menu.is_open() {
                self.close_menu();
            }
            if matches!(self.controls.front, Front::Teach | Front::Stored { .. } | Front::NoScale { .. }) {
                self.leave_front();
            }
        }
    }

    /// Whether anything has the machine that a menu or a new shot would get in the way of.
    pub(super) fn controls_busy(&self) -> bool {
        self.controls.running != Running::Nothing || self.controls.question.is_some()
    }

    pub(super) fn show(&mut self, message: Message, now_ms: u64) {
        self.controls.message = Some((message, now_ms + message.duration_ms()));
    }

    // ---- screens ---------------------------------------------------------------------------

    /// The screen in front of the machine's own.
    pub fn front(&self) -> Front {
        self.controls.front
    }

    fn set_front(&mut self, front: Front, now_ms: u64) {
        self.controls.front = front;
        self.controls.front_until = match front {
            Front::Teach => Some(now_ms + TEACH_TIMEOUT_MS),
            Front::Stored { .. } => Some(now_ms + STORED_MS),
            Front::NoScale { .. } => Some(now_ms + NO_SCALE_MS),
            _ => None,
        };
    }

    pub(super) fn leave_front(&mut self) {
        let controls = &mut self.controls;
        controls.front = Front::None;
        controls.front_until = None;
        controls.asked = false;
        controls.editor = None;
        controls.plan_wanted = None;
        controls.repeat = None;
    }

    /// Open the Teach screen, if the machine has time for it.
    pub(super) fn open_teach(&mut self, now_ms: u64) -> bool {
        if self.menu.is_open() || self.machine_is_busy() || self.controls.front != Front::None {
            return false;
        }
        self.set_front(Front::Teach, now_ms);
        true
    }

    /// Put up the time zone or clock screen, for a question that is waiting.
    fn open_question(&mut self) {
        match self.controls.question {
            Some(StartupQuestion::Timezone) => self.edit_timezone(),
            Some(StartupQuestion::Clock) => self.edit_clock(),
            // This one is drawn from `Status` alone; there is nothing to edit.
            Some(StartupQuestion::FirstStart) | None => return,
        }
        self.controls.asked = true;
    }

    pub(super) fn edit_timezone(&mut self) {
        self.set_front(Front::Timezone { zone: zone_position(&self.controls.timezone) }, 0);
    }

    pub(super) fn edit_clock(&mut self) {
        let clock = match self.controls.local_time {
            Some(now) => ClockEdit::new(now.weekday(), now.hour() as u8, now.minute() as u8),
            None => ClockEdit::new(Weekday::Mon, 12, 0),
        };
        self.set_front(Front::Clock(clock), 0);
    }

    // ---- shot plans ------------------------------------------------------------------------

    /// The button whose stored shot is needed to edit it, for the firmware to fetch.
    pub fn wanted_plan(&self) -> Option<RoutineIndex> {
        self.controls.plan_wanted.map(|slot| RoutineIndex::Function(slot as u32))
    }

    /// Hand over what [`Self::wanted_plan`] asked for: `None` for an empty button.
    pub fn provide_plan(&mut self, routine: Option<&Routine>, now_ms: u64) {
        let Some(slot) = self.controls.plan_wanted.take() else { return };
        let Some(editor) = Editor::open(routine, slot as usize) else {
            // Editing what can't be shown completely would damage it. Where it stops can be told.
            return match routine.map(StoredStop::of) {
                Some(stop @ StoredStop::At { .. }) => {
                    self.set_front(Front::Stored { button: slot + 1, stop, on_web: true }, now_ms)
                }
                _ => self.set_notice(RefusalReason::MadeOnWeb, now_ms),
            };
        };
        self.controls.editor = Some((slot, editor));
        self.show_plan(now_ms);
    }

    /// A shot that was edited, for the firmware to have stored.
    pub fn take_plan_to_save(&mut self) -> Option<MachineCommand> {
        let (slot, routine) = self.controls.plan_to_save.take()?;
        Some(MachineCommand::UpdateRoutine(RoutineIndex::Function(slot as u32), routine))
    }

    fn show_plan(&mut self, now_ms: u64) {
        if let Some((slot, editor)) = &self.controls.editor {
            let front = Front::Plan { slot: *slot, rows: PlanRows::of(editor) };
            self.set_front(front, now_ms);
        }
    }

    fn edit_plan(&mut self, edit: Edit, now_ms: u64) {
        let Some((slot, editor)) = &mut self.controls.editor else { return };
        let slot = *slot;
        match editor.handle(edit) {
            Outcome::Editing => self.show_plan(now_ms),
            Outcome::Discard => {
                self.leave_front();
                self.set_front(Front::Teach, now_ms);
            }
            Outcome::Save => {
                let routine = editor.routine();
                self.leave_front();
                self.controls.plan_to_save = Some((slot, routine));
                self.show(Message::Saved, now_ms);
            }
        }
    }

    /// What is stored on the four shot buttons.
    pub(super) fn set_shots(&mut self, shots: [ButtonShot; FUNCTION_BUTTONS]) {
        self.controls.shots = Some(shots);
    }

    // ---- buttons ---------------------------------------------------------------------------

    /// Take one sample of the buttons, and return what it leads to.
    ///
    /// The recogniser is in here, and not in the firmware's loop, because stopping needs to see a
    /// button land before the recogniser can say what kind of press it is going to be.
    pub fn sample_buttons(&mut self, buttons: ButtonSet, now_ms: u64) -> Vec<MachineCommand> {
        self.set_raw_buttons(buttons);
        let event = self.controls.recognizer.update(buttons, now_ms);
        let mut commands = vec![];
        if self.profile.on_machine {
            let down = self.controls.recognizer.down();
            let before = self.controls.down.replace(down).unwrap_or(ButtonSet::EMPTY);
            let landed = down.without(before);
            if !landed.is_empty() {
                commands.extend(self.button_landed(landed, now_ms));
            }
        }
        if let Some(event) = event {
            commands.extend(self.handle_panel_event(event, now_ms));
        }
        commands
    }

    /// A finger came down, whatever it turns out to mean.
    fn button_landed(&mut self, landed: ButtonSet, now_ms: u64) -> Vec<MachineCommand> {
        let mut commands = operate(Operation::ButtonPressed);
        self.controls.last_press_ms = now_ms;
        self.controls.message = None;
        self.notice = None;
        if self.controls.closing_message {
            commands.extend(operate(Operation::StopProcedure));
        }

        let running = self.controls.running;
        if let Some(starter) = running.stops_on_press()
            && landed.contains(ButtonSet::from_bits(1 << starter))
        {
            commands.extend(running.stop_command());
            self.ignore_until_released();
        } else if self.controls.alarm && !self.machine_is_busy() {
            // This press says "I have seen it" and nothing more.
            self.ignore_until_released();
        }
        commands
    }

    pub(super) fn ignore_until_released(&mut self) {
        self.controls.ignoring = true;
        self.controls.repeat = None;
        self.holds.cancel();
    }

    /// [`PanelHost::handle_panel_event`] for a panel that runs the machine.
    pub(super) fn handle_controls_event(
        &mut self,
        layout: PanelLayout,
        event: ButtonEvent,
        now_ms: u64,
    ) -> Vec<MachineCommand> {
        // The steam valve is not one of the six and has nothing to do with what they are doing. It
        // must keep working through all of it.
        if let ButtonEvent::Press(buttons) = event
            && self.profile.steam_valve_button
            && buttons == layout.steam_valve()
        {
            return self.handle_press(layout, buttons, now_ms);
        }
        let ended = matches!(event, ButtonEvent::Press(_) | ButtonEvent::PressAndHoldStop(_));
        if self.controls.ignoring {
            self.controls.ignoring = !ended;
            return vec![];
        }
        self.controls.repeat = None;

        if self.controls.running != Running::Nothing {
            self.holds.cancel();
            return match event {
                ButtonEvent::Press(buttons) | ButtonEvent::PressAndHoldStop(buttons) => {
                    self.release_while_running(buttons, now_ms)
                }
                _ => vec![],
            };
        }

        match event {
            ButtonEvent::Press(buttons) => self.short_press(layout, buttons, now_ms),
            ButtonEvent::PressAndHoldStart(buttons) => {
                self.holds.cancel();
                self.hold_began(layout, buttons, 0, now_ms)
            }
            // Nobody puts two fingers down in the same instant, and with FN held for the menu
            // the second one is often late. A combination counts from when it is complete.
            ButtonEvent::PressAndHoldChange { new, .. } => {
                self.holds.cancel();
                self.hold_began(layout, new, HOLD_EVENT_OFFSET_MS, now_ms)
            }
            ButtonEvent::PressAndHoldStop(buttons) => {
                self.holds.cancel();
                // A slow press on the opening screen is still a press.
                match self.controls.front {
                    Front::Teach | Front::Stored { .. } if single(buttons) == Some(FN) => {
                        self.short_press(layout, buttons, now_ms)
                    }
                    _ => vec![],
                }
            }
        }
    }

    /// The machine is busy with something and a button came up.
    fn release_while_running(&mut self, buttons: ButtonSet, now_ms: u64) -> Vec<MachineCommand> {
        let running = self.controls.running;
        match (running, single(buttons)) {
            // Free brewing is steered: these change what the pump does, 4 stops it.
            (Running::FreeBrew, Some(button)) => match PanelLayout::Gs3.logical_for(buttons) {
                Some(command) => self.apply_logical(command, now_ms),
                None if button == FN => running.stop_command().into_iter().collect(),
                None => vec![],
            },
            (Running::FirstStart, Some(FN)) => operate(Operation::AdvanceProcedure),
            (Running::FirstStart, Some(3)) => operate(Operation::StepProcedureBack),
            (Running::FirstStart, _) if buttons == POWER => {
                vec![MachineCommand::SetMachineMode(MachineMode::Off)]
            }
            (Running::FirstStart, _) => vec![],
            // A shot that went wrong can be carried on by hand, as long as it isn't a button's
            // own: those stop on everything.
            (Running::OtherShot, Some(2)) => vec![self.take_over_routine()],
            _ => running.stop_command().into_iter().collect(),
        }
    }

    fn short_press(&mut self, layout: PanelLayout, buttons: ButtonSet, now_ms: u64) -> Vec<MachineCommand> {
        if self.controls.question == Some(StartupQuestion::FirstStart) {
            return match single(buttons) {
                Some(FN) => operate(Operation::StartProcedure(Procedure::FirstStart)),
                Some(_) => operate(Operation::DeclineFirstStart),
                None => vec![],
            };
        }
        if self.menu.is_open() {
            return self.handle_press(layout, buttons, now_ms);
        }
        let button = single(buttons);
        match self.controls.front {
            Front::Teach | Front::Stored { .. } => match button {
                Some(FN) => {
                    self.leave_front();
                    self.open_menu(MenuId::Root);
                    vec![]
                }
                Some(button) => self.teach_pressed(button, now_ms),
                None => self.combination(layout, buttons, now_ms),
            },
            Front::NoScale { slot } => {
                self.leave_front();
                // The same button again means yes; any other one means never mind. A scale
                // that connected while this was asked is used: the shot runs as it always does.
                match button {
                    Some(button) if button == slot as usize && self.controls.scale_connected => {
                        self.handle_press(layout, buttons, now_ms)
                    }
                    Some(button) if button == slot as usize => {
                        operate(Operation::RunWithoutScale(RoutineIndex::Function(slot as u32)))
                    }
                    _ => vec![],
                }
            }
            Front::Plan { .. } | Front::Timezone { .. } | Front::Clock(_) => {
                button.map_or(vec![], |button| self.editor_pressed(button, now_ms))
            }
            Front::None => {
                if self.controls.question.is_some() {
                    self.open_question();
                    return vec![];
                }
                self.combination(layout, buttons, now_ms)
            }
        }
    }

    /// A press on the machine's own screen: a shot, hot water, a combination.
    fn combination(&mut self, layout: PanelLayout, buttons: ButtonSet, now_ms: u64) -> Vec<MachineCommand> {
        if buttons == BACKFLUSH && self.screen() == DisplayMode::Idle {
            self.leave_front();
            return operate(Operation::StartProcedure(Procedure::Backflush));
        }
        if buttons == POWER {
            self.leave_front();
        }
        if self.screen() == DisplayMode::Idle
            && let PanelMeaning::Routine(slot) = layout.resolve(DisplayMode::Idle, buttons)
            && !self.controls.scale_connected
            && self.controls.shots.as_ref().is_some_and(|shots| shots[slot as usize].needs_scale)
        {
            self.set_front(Front::NoScale { slot }, now_ms);
            return vec![];
        }
        self.handle_press(layout, buttons, now_ms)
    }

    /// 1-4 or 6 on the opening screen: teach it, or while the machine is off show what is stored.
    fn teach_pressed(&mut self, button: usize, now_ms: u64) -> Vec<MachineCommand> {
        if self.mode == MachineMode::On {
            self.leave_front();
            return operate(Operation::Teach(if button == WATER_BUTTON {
                TeachTarget::HotWater
            } else {
                TeachTarget::Button(button as u8 + 1)
            }));
        }
        let stop = if button == WATER_BUTTON {
            hot_water_stop(self.menu_config.operator.as_ref())
        } else {
            match &self.controls.shots {
                Some(shots) if button < FUNCTION_BUTTONS => shots[button].stop,
                _ => return vec![],
            }
        };
        self.set_front(Front::Stored { button: button as u8 + 1, stop, on_web: false }, now_ms);
        vec![]
    }

    /// 1 and 2 change, 3 goes on, 4 goes back, FN is done -- in every editor.
    fn editor_pressed(&mut self, button: usize, now_ms: u64) -> Vec<MachineCommand> {
        if let Front::Plan { .. } = self.controls.front {
            let edit = match button {
                0 => Edit::Change(-1),
                1 => Edit::Change(1),
                2 => Edit::Next,
                3 => Edit::Previous,
                FN => Edit::Save,
                _ => return vec![],
            };
            self.edit_plan(edit, now_ms);
            return vec![];
        }

        match button {
            0 | 1 => {
                self.change_value(if button == 0 { -1 } else { 1 }, now_ms);
                return vec![];
            }
            2 => {
                if let Front::Clock(clock) = &mut self.controls.front
                    && clock.next()
                {
                    return vec![];
                }
                // Past the last value: done, like FN.
            }
            3 => {
                if let Front::Clock(clock) = &mut self.controls.front
                    && clock.previous()
                {
                    return vec![];
                }
                // Back out of the first value: leave it as it was.
                let asked = self.controls.asked;
                self.leave_front();
                return if asked { operate(Operation::SkipQuestion) } else { vec![] };
            }
            FN => {}
            _ => return vec![],
        }
        let front = self.controls.front;
        self.leave_front();
        match front {
            Front::Clock(clock) => operate(Operation::SetClock(clock.time())),
            Front::Timezone { zone } => {
                zone_setting(zone).map(MachineCommand::SetTimezone).into_iter().collect()
            }
            _ => vec![],
        }
    }

    fn change_value(&mut self, by: i16, now_ms: u64) {
        match &mut self.controls.front {
            Front::Clock(clock) => clock.change(by),
            Front::Timezone { zone } => *zone = stepped_zone(*zone, by.signum()),
            Front::Plan { .. } => self.edit_plan(Edit::Change(by), now_ms),
            _ => {}
        }
    }

    /// Buttons have been down for half a second. `extra_ms` makes up for a combination that was
    /// completed late.
    fn hold_began(
        &mut self,
        layout: PanelLayout,
        buttons: ButtonSet,
        extra_ms: u64,
        now_ms: u64,
    ) -> Vec<MachineCommand> {
        if self.controls.question == Some(StartupQuestion::FirstStart) {
            return vec![];
        }
        match self.controls.front {
            Front::Teach | Front::Stored { .. } => match single(buttons) {
                Some(slot) if slot < FUNCTION_BUTTONS => {
                    self.controls.plan_wanted = Some(slot as u8);
                    self.ignore_until_released();
                    return vec![];
                }
                Some(_) => return vec![],
                None => {}
            },
            Front::Plan { .. } | Front::Timezone { .. } | Front::Clock(_) => {
                self.editor_held(buttons, now_ms);
                return vec![];
            }
            Front::NoScale { .. } => return vec![],
            Front::None => {}
        }
        // These need no hold of their own, but a slow press of two buttons is easily this long.
        if !self.menu.is_open() && (buttons == POWER || buttons == BACKFLUSH) {
            let commands = self.combination(layout, buttons, now_ms);
            self.ignore_until_released();
            return commands;
        }
        if self.profile.holds
            && let Some(hold) = layout.hold_for(buttons, self.menu.top(), self.screen())
        {
            self.holds.arm(hold, now_ms, hold.hold_ms() + extra_ms);
        }
        vec![]
    }

    fn editor_held(&mut self, buttons: ButtonSet, now_ms: u64) {
        let by = match single(buttons) {
            Some(0) => -1,
            Some(1) => 1,
            Some(2) if matches!(self.controls.front, Front::Plan { .. }) => {
                return self.edit_plan(Edit::NextScreen, now_ms);
            }
            _ => return,
        };
        if self.controls.editor.as_ref().is_none_or(|(_, editor)| editor.repeats()) {
            self.controls.repeat = Some(Repeat { by, since: now_ms, next: now_ms });
        }
    }

    // ---- time ------------------------------------------------------------------------------

    /// What happens without a press: screens that time out, and a held button that keeps going.
    pub(super) fn tick_controls(&mut self, now_ms: u64) {
        if self.controls.message.is_some_and(|(_, until)| now_ms >= until) {
            self.controls.message = None;
        }
        if self.controls.front_until.is_some_and(|until| now_ms >= until) {
            let stored = matches!(self.controls.front, Front::Stored { .. });
            self.leave_front();
            // Back to where the question was asked, so the next button can be looked at.
            if stored {
                self.set_front(Front::Teach, now_ms);
            }
        }
        if let Some(repeat) = self.controls.repeat
            && now_ms >= repeat.next
        {
            let fast = now_ms.saturating_sub(repeat.since) >= REPEAT_FAST_AFTER_MS;
            self.controls.repeat = Some(Repeat { next: now_ms + REPEAT_MS, ..repeat });
            self.change_value(repeat.by * if fast { REPEAT_FAST_STEP } else { 1 }, now_ms);
        }
    }

    /// Whether a hold's buttons are all still down. A combination ends when one of them is let
    /// go, which the recogniser only reports once both are.
    pub(super) fn still_held(&self, hold: PanelHold) -> bool {
        match (self.layout, self.controls.down) {
            (Some(layout), Some(down)) => down.contains(layout.hold_buttons(hold)),
            _ => true,
        }
    }

    /// A dial on one of the editors: the same four functions as buttons 1-4.
    pub(super) fn dial_editor(&mut self, command: InputCommand, now_ms: u64) -> Option<Vec<MachineCommand>> {
        if !matches!(self.controls.front, Front::Plan { .. } | Front::Timezone { .. } | Front::Clock(_)) {
            return None;
        }
        let button = match command {
            InputCommand::Decrement(_) => 0,
            InputCommand::Increment(_) => 1,
            InputCommand::Activate => 2,
            InputCommand::Return => 3,
            InputCommand::Menu | InputCommand::Custom(_) => return Some(vec![]),
        };
        Some(self.editor_pressed(button, now_ms))
    }

    /// The button in use, and whether pressing it stops something.
    pub(super) fn active_button(&self) -> Option<(usize, bool)> {
        if let Some(button) = self.controls.running.button() {
            return Some((button, self.controls.running != Running::FirstStart));
        }
        match self.controls.front {
            Front::Plan { slot, .. } | Front::NoScale { slot } => Some((slot as usize, false)),
            Front::Stored { button, .. } => Some((button as usize - 1, false)),
            _ => None,
        }
    }
}
