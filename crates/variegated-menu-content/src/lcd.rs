//! What the 16x2 character display shows: two rows of sixteen columns, for every state the
//! machine and its panel can be in.
//!
//! A pure function of what the display task holds, so every screen can be tested to the column
//! here. The firmware keeps the hardware half: writing only what changed, and drawing the
//! characters in [`GLYPHS`], which the display's own set doesn't have.
//!
//! # What goes first
//!
//! One thing at a time fits, so there is an order: a flashing warning, a cleaning or filling
//! procedure, the shot, hot water, the questions at power-up, a refusal, the screens in front of
//! the menu, the menu, short messages, and the machine at rest. [`Lcd::rows`] is that order,
//! written down.
//!
//! # Columns
//!
//! Numbers end in a fixed column and are placed there one by one, instead of being padded into one
//! format string. A value that gets a digit longer then grows to the left, and nothing next to it
//! moves.

use alloc::format;
use alloc::string::String;

use chrono::Timelike;
use variegated_controller_types::routines::core::Routine;
use variegated_controller_types::{
    BoilerIndex, GroupBrewControlMode, GroupStatus, ImprovState, MachineMode, ProcedureStatus,
    RefusalReason, StartupQuestion, Status, TeachTarget, Warning, COMMS_STATUS_STALE_AFTER,
    PANEL_TIMEZONES,
};
use variegated_machine_menu::{editor_rows, list_rows, time_editor_rows, UnitStyle, COLUMNS};
use variegated_shot_plan::{teach, ShotPlan, Until, FALLS_BELOW};

use crate::panel::front::{ClockEdit, ClockField, PlanRows, StoredStop};
use crate::panel::{shot_summary_showing, Front, Message, PanelSnapshot};
use crate::profile::MenuProfile;
use crate::service::{lcd_readout_row, service_readouts};
use crate::tree::{MenuContext, MenuData, MenuId, MenuItemKind, MenuKind, MenuRow, MenuValue};
use crate::view::EditorView;

/// The heater is off.
pub const HEATER_OFF: char = '\u{25A1}';
/// The heater's output is on at this moment.
pub const HEATER_ON: char = '\u{25A0}';
/// Buttons 1 and 2 change the value behind this.
pub const CHANGING: char = '\u{2022}';

/// A value that has to fall below something, having been above it. Next to a plain `<`.
pub const FALLS: char = '\u{2198}';

/// A scale is connected. On the idle screen, left of the clock.
pub const SCALE: char = '\u{2696}';

/// The characters the display has to be taught, with their dots: eight rows of five. The
/// display has room for eight.
pub const GLYPHS: [(char, [u8; 8]); 5] = [
    (HEATER_OFF, [0b00000, 0b11111, 0b10001, 0b10001, 0b10001, 0b10001, 0b11111, 0b00000]),
    (HEATER_ON, [0b00000, 0b11111, 0b11111, 0b11111, 0b11111, 0b11111, 0b11111, 0b00000]),
    (CHANGING, [0b00000, 0b00000, 0b01110, 0b01110, 0b01110, 0b00000, 0b00000, 0b00000]),
    (FALLS, [0b00000, 0b10000, 0b01000, 0b00101, 0b00011, 0b00111, 0b00000, 0b00000]),
    // A cup on a scale's platform.
    (SCALE, [0b00000, 0b01110, 0b01010, 0b01110, 0b00000, 0b11111, 0b01110, 0b00000]),
];

/// A warning shows for the last second of every six.
const WARNING_PERIOD_MS: u64 = 6_000;
const WARNING_ON_MS: u64 = 1_000;
/// Wi-Fi pairing has the display for this long before it gives it back.
const PAIRING_INTRO_MS: u64 = 3_000;
/// After a press in free brew the dotted value shows what was asked for, this long.
const TARGET_SHOWN_MS: u64 = 2_000;
/// The value being edited is dark for the last part of every second.
const BLINK_PERIOD_MS: u64 = 1_000;
const BLINK_DARK_MS: u64 = 300;

const BREW_BOILER: BoilerIndex = 0;
const STEAM_BOILER: BoilerIndex = 1;

/// Both rows, and where the blinking cursor goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LcdRows {
    /// Exactly sixteen characters each: ASCII, or one of [`GLYPHS`].
    pub rows: [[char; COLUMNS]; 2],
    /// Row and column of the display's own blinking block, for the schedule time editor.
    pub cursor: Option<(u8, u8)>,
}

impl LcdRows {
    /// Nothing on it.
    pub const BLANK: Self = Self { rows: [[' '; COLUMNS]; 2], cursor: None };

    /// Two lines of text, cut at sixteen columns.
    fn text(first: &str, second: &str) -> Self {
        Self::BLANK.with(0, 0, first).with(1, 0, second)
    }

    /// Put `text` at a column.
    fn with(mut self, row: usize, column: usize, text: &str) -> Self {
        for (to, from) in self.rows[row].iter_mut().skip(column).zip(text.chars()) {
            *to = from;
        }
        self
    }

    /// Put `text` so that it ends just before `end`.
    fn ending(self, row: usize, end: usize, text: &str) -> Self {
        self.with(row, end.saturating_sub(text.chars().count()), text)
    }

    /// Put `text` against the right edge.
    fn right(self, row: usize, text: &str) -> Self {
        self.ending(row, COLUMNS, text)
    }

    /// The row as a string.
    pub fn row(&self, row: usize) -> String {
        self.rows[row].iter().collect()
    }
}

impl From<(String, String)> for LcdRows {
    fn from((first, second): (String, String)) -> Self {
        Self::text(&first, &second)
    }
}

/// What the display has to know about the routine that is running, which `Status` only names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ShotOutline {
    /// How many steps it has.
    pub steps: usize,
    /// Where the whole shot stops, if the panel can tell.
    pub stop: Until,
}

impl ShotOutline {
    /// Read it off the routine. Once per shot: it takes the routine apart to do so.
    pub fn of(routine: &Routine) -> Self {
        Self {
            steps: routine.steps().len(),
            stop: match ShotPlan::from_routine(routine) {
                Some(plan) => teach::stop_shown(&plan, routine),
                // From the web page, and more than the panel can show. Its stop can be read all
                // the same, unless it may have been given another one for just this run.
                None if routine.parameters.is_empty() => teach::stop_of(routine),
                None => Until::default(),
            },
        }
    }
}

/// Everything one frame is made from.
pub struct Lcd<'a> {
    /// The machine.
    pub status: &'a Status,
    /// The panel.
    pub panel: &'a PanelSnapshot,
    /// What the open menu gets its rows from.
    pub data: MenuData<'a>,
    /// What its values come from.
    pub ctx: MenuContext,
    /// Which panel this is.
    pub profile: &'a MenuProfile,
    /// The running routine.
    pub shot: ShotOutline,
    /// Now, in the panel's millisecond clock.
    pub now_ms: u64,
}

impl Lcd<'_> {
    /// The frame.
    pub fn rows(&self) -> LcdRows {
        self.warning()
            .or_else(|| self.procedure())
            .or_else(|| self.shot())
            .or_else(|| self.hot_water())
            .or_else(|| self.first_start_question())
            .or_else(|| self.refusal())
            .or_else(|| self.front())
            .or_else(|| self.menu())
            .or_else(|| self.message())
            .or_else(|| self.pairing())
            .or_else(|| self.summary())
            .unwrap_or_else(|| self.resting())
    }

    /// The frame, if it is one that a display with screens of its own for the shot, the menu and
    /// the machine at rest doesn't have. The colour display shows these as a card.
    pub fn card(&self) -> Option<LcdRows> {
        self.warning()
            .or_else(|| self.procedure())
            // Its own shot screens come before everything below.
            .or_else(|| if self.shot_is_running() { None } else { self.quiet_card() })
    }

    fn quiet_card(&self) -> Option<LcdRows> {
        self.hot_water()
            .or_else(|| self.first_start_question())
            .or_else(|| self.refusal())
            .or_else(|| self.front())
            .or_else(|| self.confirmation())
            .or_else(|| if self.panel.state.is_open() { None } else { self.message() })
    }

    // ---- warnings and procedures -----------------------------------------------------------

    /// The warning whose second this is. With more than one they take turns.
    fn warning(&self) -> Option<LcdRows> {
        if self.now_ms % WARNING_PERIOD_MS < WARNING_PERIOD_MS - WARNING_ON_MS {
            return None;
        }
        let mut showing =
            self.status.operation.warnings.iter().filter(|warning| !self.panel.muted.contains(**warning));
        let count = showing.clone().count() as u64;
        let warning = showing.nth((self.now_ms / WARNING_PERIOD_MS).checked_rem(count)? as usize)?;
        let (first, second) = warning_text(*warning);
        Some(LcdRows::text(first, second))
    }

    fn procedure(&self) -> Option<LcdRows> {
        let text = LcdRows::text;
        Some(match self.status.operation.procedure? {
            ProcedureStatus::DrainCountdown { seconds } => {
                text(&format!("EMPTY SVC IN {seconds}"), "Any key = cancel")
            }
            ProcedureStatus::Draining { seconds_left } => {
                text(&format!("EMPTY SVC - {seconds_left:>3}s"), "Any key = stop")
            }
            ProcedureStatus::DrainRefused => text("EMPTY SVC", "PRESSURE TOO LOW"),
            ProcedureStatus::BackflushPumping { round, rounds } => {
                text("BACKFLUSH", &self.brew_pressure())
                    .right(0, &format!("{round}/{rounds}"))
                    .right(1, "PUMP ON")
            }
            ProcedureStatus::BackflushResting { round, rounds, seconds_left } => {
                text("BACKFLUSH", &self.brew_pressure())
                    .right(0, &format!("{round}/{rounds}"))
                    .right(1, &format!("RELEASE {seconds_left}s"))
            }
            ProcedureStatus::BackflushNoPressure => text("BACKFLUSH", "NO PRESSURE"),
            ProcedureStatus::BackflushDone => text("BACKFLUSH", "DONE"),
            ProcedureStatus::OpenBleedScrew => text("OPEN BLEED SCREW", "FN = continue"),
            ProcedureStatus::FillingCoffee { paused: false } => text("FILLING COFFEE", "FN WHEN FULL"),
            ProcedureStatus::FillingCoffee { paused: true } => text("FILLING COFFEE", "TANK EMPTY"),
            ProcedureStatus::ShutBleedScrew => text("SHUT BLEED SCREW", "FN = continue"),
            ProcedureStatus::CheckingFull => text("CHECKING", "").right(1, &self.brew_pressure()),
            ProcedureStatus::CoffeeNotFull => text("COFFEE NOT FULL", ""),
            ProcedureStatus::CoffeeTooHot => text("FIRST START", "COFFEE TOO HOT"),
        })
    }

    fn first_start_question(&self) -> Option<LcdRows> {
        (self.status.operation.question == Some(StartupQuestion::FirstStart))
            .then(|| LcdRows::text("FIRST START ?", "FN=YES  OTHER=NO"))
    }

    // ---- brewing ---------------------------------------------------------------------------

    fn shot_is_running(&self) -> bool {
        self.status.mode == MachineMode::On
            && (self.status.routine_execution.is_some() || self.status.any_group_brewing())
    }

    fn shot(&self) -> Option<LcdRows> {
        if !self.shot_is_running() {
            return None;
        }
        let group = self.status.get_group_status(0)?;
        let teaching = matches!(self.status.operation.teaching, Some(TeachTarget::Button(_)));
        Some(if self.status.routine_execution.is_some() && !teaching {
            self.stored_shot(group)
        } else {
            self.free_brew(group, !teaching)
        })
    }

    /// ```text
    /// 27s   62%  •9.0b
    /// F2.1  36.4g 38ml
    /// ```
    fn free_brew(&self, group: &GroupStatus, changeable: bool) -> LcdRows {
        let mode = group.control_state.mode;
        let mut pressure = self.brew_pressure();
        let mut flow = flow_text(flow_of(group));
        let mut speed = format!("{}%", percent_of(group));

        // While somebody turns a value up or down they want to see what they ask for; the
        // measurement follows only seconds later.
        let since_press = self.now_ms.saturating_sub(self.panel.last_press_ms);
        let brewed_ms = brew_time_ms(group);
        if changeable && since_press < TARGET_SHOWN_MS && brewed_ms > since_press + 500 {
            let target = &group.control_state.values;
            match mode {
                GroupBrewControlMode::Pressure => pressure = format!("{:.1}b", target.pressure),
                GroupBrewControlMode::GroupFlowRate => flow = flow_text(target.flow_rate),
                GroupBrewControlMode::FixedDutyCycle => speed = format!("{}%", target.duty_cycle.value()),
                _ => {}
            }
        }
        if changeable {
            let dotted = match mode {
                GroupBrewControlMode::Pressure => Some(&mut pressure),
                GroupBrewControlMode::GroupFlowRate => Some(&mut flow),
                GroupBrewControlMode::FixedDutyCycle => Some(&mut speed),
                _ => None,
            };
            if let Some(value) = dotted {
                value.insert(0, CHANGING);
            }
        }

        // Tenths of a gram take the column the gap after them used to have. Not with three
        // digits of ml, which leave no room for them.
        let volume = millilitres(brewed_volume(group));
        let weight = if volume.len() <= 4 {
            brewing_grams(group.output_weight)
        } else {
            grams(group.output_weight)
        };
        // Tenths end one column further right, the same column under 10 g as above it.
        let weight_end = if weight.contains('.') { 11 } else { 10 };
        LcdRows::text(&format!("{}s", brewed_ms / 1000), "")
            .ending(0, 9, &speed)
            .right(0, &pressure)
            // From the first column, the dot in front when the buttons change it.
            .with(1, 0, &flow)
            .ending(1, weight_end, &weight)
            .right(1, &volume)
    }

    /// ```text
    /// 2/4P  F2.1  9.0b
    /// 27s      38/60ml
    /// ```
    fn stored_shot(&self, group: &GroupStatus) -> LcdRows {
        let step = self.status.routine_execution.as_ref().and_then(|routine| routine.current_step);
        let mut first = String::new();
        if let Some(step) = step {
            first = format!("{}/{}", step + 1, self.shot.steps.max(step as usize + 1));
            if group.is_brewing {
                first.push_str(match group.control_state.mode {
                    GroupBrewControlMode::Pressure | GroupBrewControlMode::PressureCurve => "P",
                    GroupBrewControlMode::GroupFlowRate
                    | GroupBrewControlMode::GroupFlowRateCurve
                    | GroupBrewControlMode::OutputFlowRate
                    | GroupBrewControlMode::OutputFlowRateCurve => "F",
                    GroupBrewControlMode::FixedDutyCycle
                    | GroupBrewControlMode::FixedDutyCycleCurve
                    | GroupBrewControlMode::FullOn => "D",
                    GroupBrewControlMode::Off => "",
                });
            }
        }

        let seconds = brew_time_ms(group) / 1000;
        let volume = brewed_volume(group);
        let stop = self.shot.stop;
        // The weight only counts while it is what the shot is really watching.
        let by_weight = stop.grams.filter(|_| !self.status.operation.shot_on_volume);
        let mut time = format!("{seconds}s");
        let progress = if let Some(target) = by_weight {
            format!("{}/{target}g", brewing_weight(group.output_weight.unwrap_or(0.0)))
        } else if let Some(target) = stop.millilitres {
            format!("{:.0}/{target}ml", volume.unwrap_or(0.0))
        } else {
            if let Some(target) = stop.seconds {
                time = format!("{seconds}/{target}s");
            }
            millilitres(volume)
        };
        LcdRows::text(&first, &time)
            .with(0, 6, &flow_text(flow_of(group)))
            .right(0, &self.brew_pressure())
            .right(1, &progress)
    }

    /// ```text
    /// DONE       27.4s
    /// 38ml         36g
    /// ```
    fn summary(&self) -> Option<LcdRows> {
        if !shot_summary_showing(self.status, self.panel.last_press_ms, self.now_ms) {
            return None;
        }
        let shot = self.status.get_group_status(0)?.previous_brew.as_ref()?;
        let tenths = shot.brew_time.as_millis() / 100;
        // "Done" says that it went well, so not when the machine had to step in.
        let title = if self.status.operation.shot_cut_short { "STOPPED" } else { "DONE" };
        Some(
            LcdRows::text(title, &millilitres(shot.brew_input_volume))
                .right(0, &format!("{}.{}s", tenths / 10, tenths % 10))
                .right(1, &grams(shot.output_weight)),
        )
    }

    // ---- water, and the machine at rest ----------------------------------------------------

    fn hot_water(&self) -> Option<LcdRows> {
        if !self.status.any_water_tap_dispensing() {
            return None;
        }
        let running = self.status.operation.hot_water;
        if self.status.operation.teaching == Some(TeachTarget::HotWater) {
            let seconds = running.map_or(0, |water| water.elapsed_seconds);
            return Some(LcdRows::text("TEACH WATER", "any key = stop").right(0, &format!("{seconds}s")));
        }
        let time = running
            .map(|water| format!("{}/{}s", water.elapsed_seconds, water.target_seconds))
            .unwrap_or_default();
        Some(self.steam_row(LcdRows::text("HOT WATER", "").right(0, &time)))
    }

    /// The steam boiler, on the second row.
    fn steam_row(&self, rows: LcdRows) -> LcdRows {
        let steam = self.status.get_boiler_status(STEAM_BOILER);
        rows.with(1, 0, &heater(self.status.operation.steam_heater_on))
            .with(1, 1, &temperature(steam.and_then(|boiler| boiler.temperature)))
            .right(1, &bar(steam.and_then(|boiler| boiler.pressure)))
    }

    fn resting(&self) -> LcdRows {
        let clock = match self.status.current_local_time {
            Some(now) => format!("{:02}:{:02}", now.hour(), now.minute()),
            None => String::from("--:--"),
        };
        if self.status.mode != MachineMode::On {
            let start = match self.status.operation.next_start {
                Some(next) if next.beyond_a_day => format!(
                    "ON {} {:02}:{:02}",
                    crate::panel::front::day_name(next.weekday),
                    next.hour,
                    next.minute
                ),
                Some(next) => format!("ON AT {:02}:{:02}", next.hour, next.minute),
                None => String::new(),
            };
            return LcdRows::text("OFF", &start).right(0, &clock);
        }
        let brew = self.status.get_boiler_status(BREW_BOILER);
        let scale = if self.scale_connected() { String::from(SCALE) } else { String::new() };
        self.steam_row(
            LcdRows::text(&heater(self.status.operation.brew_heater_on), "")
                .with(0, 1, &temperature(brew.and_then(|boiler| boiler.temperature)))
                .with(0, 9, &scale)
                .right(0, &clock),
        )
    }

    /// A scale is connected and sending.
    fn scale_connected(&self) -> bool {
        self.status.peripheral_status.peripherals.values().any(|peripheral| {
            peripheral.peripheral_type == variegated_controller_types::PeripheralType::Scale
                && peripheral.is_available
        })
    }

    fn brew_pressure(&self) -> String {
        bar(self.status.get_boiler_status(BREW_BOILER).and_then(|boiler| boiler.pressure))
    }

    // ---- the panel's own screens -----------------------------------------------------------

    fn refusal(&self) -> Option<LcdRows> {
        let notice = self.panel.notice.filter(|notice| notice.is_showing(self.now_ms))?;
        let (first, second) = refusal_text(notice.refusal);
        Some(LcdRows::text(first, second))
    }

    fn front(&self) -> Option<LcdRows> {
        Some(match self.panel.front {
            Front::None => return None,
            Front::Teach => LcdRows::text("TEACH", "Press 1-4 or 6"),
            // The scale may turn up while this is asked: it was let go, and the press that
            // asked is what made the machine look for it again.
            Front::NoScale { .. } => match self.status.operation.scale.as_ref() {
                Some(scale) if scale.connected => LcdRows::text("SCALE CONNECTED!", "CONTINUE?"),
                Some(scale) if scale.connecting => LcdRows::text("CONNECTING...", "START ANYWAY?"),
                _ => LcdRows::text("NO SCALE", "START ANYWAY?"),
            },
            Front::Stored { stop, on_web: true, .. } => edit_on_web(stop),
            Front::Stored { button, stop, .. } => stored(button, stop),
            Front::Plan { rows, .. } => self.plan(&rows),
            Front::Timezone { zone } => LcdRows::text("SET TIMEZONE", zone_text(zone)),
            Front::Clock(clock) => self.clock(&clock),
        })
    }

    /// Whether the blinking value is dark now. Not right after a press, so that a change shows at
    /// once.
    fn dark(&self) -> bool {
        self.now_ms.saturating_sub(self.panel.last_press_ms) > BLINK_PERIOD_MS / 2
            && self.now_ms % BLINK_PERIOD_MS >= BLINK_PERIOD_MS - BLINK_DARK_MS
    }

    fn plan(&self, plan: &PlanRows) -> LcdRows {
        let mut rows = LcdRows::text(plan.row(0), plan.row(1));
        for character in rows.rows.iter_mut().flatten() {
            if *character == FALLS_BELOW {
                *character = FALLS;
            }
        }
        if let Some((row, start, end)) = plan.blinking
            && self.dark()
        {
            rows.rows[row as usize][start as usize..end as usize].fill(' ');
        }
        rows
    }

    /// ```text
    /// SET CLOCK
    /// MON        15:07
    /// ```
    fn clock(&self, clock: &ClockEdit) -> LcdRows {
        let shown = |field, text: String| {
            if clock.field() == field && self.dark() { String::from("  ") } else { text }
        };
        let day = if clock.field() == ClockField::Weekday && self.dark() { "" } else { clock.day() };
        let hour = shown(ClockField::Hour, format!("{:02}", clock.hour()));
        let minute = shown(ClockField::Minute, format!("{:02}", clock.minute()));
        LcdRows::text("SET CLOCK", day).right(1, &format!("{hour}:{minute}"))
    }

    fn message(&self) -> Option<LcdRows> {
        Some(match self.panel.message? {
            Message::Dose(grams) => LcdRows::text("DOSE CAPTURED", "").right(1, &format!("{grams:.1}g")),
            Message::Saved => LcdRows::text("SAVED", ""),
            Message::ScaleLost => LcdRows::text("SCALE LOST", ""),
            Message::WifiConnected => LcdRows::text("WIFI CONNECTED", ""),
            Message::ScaleConnected => LcdRows::text("SCALE CONNECTED", &self.scale_name()),
            Message::Taught => {
                let result = self.status.operation.last_teach?;
                let seconds = format!("{}s", result.seconds);
                if !result.saved {
                    // The coffee is there all the same, so say what became of it.
                    let rows = LcdRows::text("NOT SAVED", &amount(result.millilitres, "ml"));
                    return Some(rows.right(0, &seconds).right(1, &amount(result.grams, "g")));
                }
                let rows = LcdRows::text("SAVED", "").right(0, &seconds);
                match result.target {
                    TeachTarget::HotWater => rows,
                    TeachTarget::Button(_) => rows
                        .ending(0, 11, &amount(result.millilitres, "ml"))
                        .with(1, 0, &format!("{}/{}", result.step, result.steps))
                        .right(1, &amount(result.grams, "g")),
                }
            }
        })
    }

    /// Pairing stays open for minutes. It says so for three seconds, and then for one in every six.
    fn pairing(&self) -> Option<LcdRows> {
        let since = self.now_ms.saturating_sub(self.panel.pairing_since_ms?);
        let turn = since % WARNING_PERIOD_MS >= WARNING_PERIOD_MS - WARNING_ON_MS;
        // The comms processor's last report is repeated forever, also when it has died.
        let fresh = self.status.comms_status_age.is_some_and(|age| age < COMMS_STATUS_STALE_AFTER);
        if !fresh || !(since < PAIRING_INTRO_MS || turn) {
            return None;
        }
        let state = match self.status.comms_status.as_ref()?.improv {
            ImprovState::Provisioning => "CONNECTING...",
            _ => "READY TO PAIR",
        };
        Some(LcdRows::text("WIFI SETUP", state))
    }

    fn scale_name(&self) -> String {
        let scale = self.status.operation.scale.as_ref();
        variegated_machine_menu::drawable(scale.map_or("", |scale| scale.name.as_str()))
    }

    // ---- the menu --------------------------------------------------------------------------

    /// The two questions a menu can ask.
    fn confirmation(&self) -> Option<LcdRows> {
        match self.panel.state.top()? {
            MenuId::SaveScale if self.ctx.scale_saved => {
                Some(LcdRows::text(&self.scale_name(), "FORGET ? 3 = YES"))
            }
            MenuId::SaveScale => Some(LcdRows::text(&self.scale_name(), "SAVE ?   3 = YES")),
            MenuId::ResetToDefaults => Some(LcdRows::text("ERASE EVERYTHING", "HOLD 3 FOR 5 SEC")),
            _ => None,
        }
    }

    /// Where you are on the first row, the item you are on with its value on the second.
    ///
    /// Capitals throughout, except for what somebody else chose: a network's name.
    fn menu(&self) -> Option<LcdRows> {
        if let Some(rows) = self.confirmation() {
            return Some(rows);
        }
        let screen = self.panel.state.screen(&self.data, self.profile)?;
        let title = screen.title.to_uppercase();

        match screen.editor {
            Some(EditorView::Number { value, unit }) => {
                let text = MenuValue::Number { value, unit }.text(UnitStyle::Ascii);
                return Some(editor_rows(&title, &text).into());
            }
            Some(EditorView::Time(time)) => {
                let (first, second, column) = time_editor_rows(&title, &time);
                return Some(LcdRows { cursor: Some((1, column)), ..(first, second).into() });
            }
            None if screen.kind == MenuKind::ButtonTest => {
                let pressed = self.panel.buttons.bits();
                let mut row = String::from("  ");
                for button in 0..6u8 {
                    row.push(if pressed & (1 << button) != 0 { '#' } else { char::from(b'1' + button) });
                    row.push(' ');
                }
                return Some(LcdRows::text("HOLD 4 TO EXIT", &row));
            }
            None if screen.kind != MenuKind::List => return Some(LcdRows::BLANK),
            None => {}
        }

        if let Some(empty) = screen.empty {
            return Some(list_rows(&title, 0, 0, &empty.to_uppercase(), "").into());
        }
        let Some(row) = screen.selected_row() else { return Some(LcdRows::BLANK) };
        let label = row.label(&self.ctx).to_uppercase();

        // An address or a network name needs the whole second row.
        if let Some(value) = row.info(&self.ctx, MenuContext::wifi_ssid(self.status)) {
            let is_name =
                matches!(&row.row, Some(MenuRow::Item(item)) if item.kind == MenuItemKind::WifiSsid);
            return Some(if is_name {
                LcdRows::text(&label, &value)
            } else {
                LcdRows::text(&label, &value.to_uppercase())
            });
        }

        let value = match row.value(&self.ctx) {
            Some(MenuValue::Text(word)) => word.to_uppercase(),
            Some(value) => String::from(value.text(UnitStyle::Compact).as_str()),
            None => String::new(),
        };
        let (position, total) = screen.position.unwrap_or((1, 0));
        let rows = LcdRows::from(list_rows(&title, position - 1, total, &label, &value));

        // A service screen spends its first row on the levels; the toggle below names it already.
        let readouts = service_readouts(screen.id, &self.data, &self.ctx);
        Some(if readouts.is_empty() {
            rows
        } else {
            LcdRows::text(&lcd_readout_row(&readouts).to_uppercase(), &rows.row(1))
        })
    }
}

/// A warning in the display's words.
pub const fn warning_text(warning: Warning) -> (&'static str, &'static str) {
    match warning {
        Warning::TankEmpty => ("TANK EMPTY", ""),
        Warning::FillTimeout => ("FILL TIME-OUT", ""),
        Warning::PumpStopped => ("PUMP NOT STARTED", ""),
        Warning::OverPressure => ("OVER PRESSURE", ""),
        Warning::NoPressure => ("NO PRESSURE", ""),
        Warning::NotFilled => ("SYSTEM", "NOT FILLED"),
        Warning::ScaleLost => ("SCALE LOST", ""),
        Warning::HeatDisabled => ("HEAT DISABLED", ""),
        Warning::LevelProbeBad => ("LEVEL PROBE BAD", ""),
    }
}

/// Why a press did nothing.
pub const fn refusal_text(refusal: RefusalReason) -> (&'static str, &'static str) {
    match refusal {
        RefusalReason::NoReading => ("DOSE REFUSED", "NO SCALE"),
        RefusalReason::NothingOnScale => ("DOSE REFUSED", "NOTHING ON SCALE"),
        // One text for a brew, a shot and hot water. Naming the wrong one would be worse.
        RefusalReason::TankEmpty => ("WATER REFUSED", "TANK EMPTY"),
        RefusalReason::Busy => ("NOT NOW", "MACHINE BUSY"),
        RefusalReason::NoScale => ("SHOT REFUSED", "NO SCALE"),
        RefusalReason::MadeOnWeb => ("SHOT MADE ON WEB", "EDIT IT THERE"),
        RefusalReason::ClockIsAutomatic => ("CLOCK IS SET BY", "THE INTERNET"),
    }
}

/// A zone as it fits: whole, or just the city.
fn zone_text(zone: u8) -> &'static str {
    let name = PANEL_TIMEZONES.get(zone as usize).copied().unwrap_or_default();
    if name.len() <= COLUMNS { name } else { name.rsplit('/').next().unwrap_or(name) }
}

/// A shot that can't be edited here: at least where it stops, laid out like `STOP SHOT AT`.
fn edit_on_web(stop: StoredStop) -> LcdRows {
    let StoredStop::At { seconds, millilitres, grams } = stop else {
        let (first, second) = refusal_text(RefusalReason::MadeOnWeb);
        return LcdRows::text(first, second);
    };
    let value = |value: Option<u16>| value.map_or_else(|| String::from("--"), |value| format!("{value}"));
    let seconds = format!("{}s", value(seconds));
    let amounts = format!(" {seconds:<4}{:>4}ml{:>4}g", value(millilitres), value(grams));
    LcdRows::text("EDIT ON WEB PAGE", &amounts)
}

fn stored(button: u8, stop: StoredStop) -> LcdRows {
    let label = if button == 6 { "HOT WATER" } else { "STOP AT" };
    let title = format!("BUTTON {button}");
    let StoredStop::At { seconds, millilitres, grams } = stop else {
        return LcdRows::text(&title, "SEE WEB PAGE");
    };
    // The one that counts: weight before ml, which is only its stand-in.
    let value = match (grams, millilitres, seconds) {
        (Some(_), _, _) => amount(grams, "g"),
        (_, Some(_), _) => amount(millilitres, "ml"),
        (_, _, Some(_)) => amount(seconds, "s"),
        _ => return LcdRows::text(&title, "NO STOP"),
    };
    LcdRows::text(&title, label).right(1, &value)
}

fn heater(on: bool) -> String {
    String::from(if on { HEATER_ON } else { HEATER_OFF })
}

fn temperature(value: Option<f32>) -> String {
    value.map_or_else(|| String::from("  ---C"), |value| format!("{value:5.1}C"))
}

fn bar(value: Option<f32>) -> String {
    // A sensor at rest reads a hair below zero, and `-0.0b` looks like a fault.
    value.map_or_else(|| String::from("--b"), |value| format!("{:.1}b", value.max(0.0)))
}

fn grams(value: Option<f32>) -> String {
    value.map_or_else(String::new, |value| format!("{:.0}g", value.max(0.0)))
}

/// The weight while a shot runs: tenths under 100 g, where the last gram is being watched.
fn brewing_weight(value: f32) -> String {
    let value = value.max(0.0);
    // Decided on what is shown, so 99.96 is "100", not "100.0".
    if value < 99.95 { format!("{value:.1}") } else { format!("{value:.0}") }
}

fn brewing_grams(value: Option<f32>) -> String {
    value.map_or_else(String::new, |value| format!("{}g", brewing_weight(value)))
}

fn millilitres(value: Option<f32>) -> String {
    format!("{:.0}ml", value.unwrap_or(0.0).max(0.0))
}

fn amount(value: Option<u16>, unit: &str) -> String {
    value.map_or_else(String::new, |value| format!("{value}{unit}"))
}

fn brew_time_ms(group: &GroupStatus) -> u64 {
    group.current_brew.as_ref().map_or(0, |brew| brew.brew_time.as_millis() as u64)
}

fn brewed_volume(group: &GroupStatus) -> Option<f32> {
    group.current_brew.as_ref().and_then(|brew| brew.brew_input_volume)
}

/// Flow with an F: tenths under 10 ml/s, whole numbers from there, so it is never more than four
/// characters and never runs into what stands next to it.
fn flow_text(value: f32) -> String {
    if value < 9.95 { format!("F{value:.1}") } else { format!("F{value:.0}") }
}

fn flow_of(group: &GroupStatus) -> f32 {
    group.fused_input_flow_rate.or(group.input_flow_rate).unwrap_or(0.0).max(0.0)
}

fn percent_of(group: &GroupStatus) -> u8 {
    group.pump_output.duty_cycle().value()
}
