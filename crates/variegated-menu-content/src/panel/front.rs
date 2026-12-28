//! The screens the on-machine controls add in front of the menu, and what they remember.
//!
//! The menu is a tree of lists. These are not lists: a shot plan is one screen per step, the
//! clock is one line, and Teach is a question. So they are not menus either, and stand next to
//! the menu instead of in it.
//!
//! Everything here is `Copy` and holds no clock, because it travels to the displays in
//! [`super::PanelSnapshot`]. [`super::PanelHost`] decides when a screen comes and goes.

use alloc::vec::Vec;

use chrono::Weekday;
use variegated_controller_types::routines::core::Routine;
use variegated_controller_types::{
    ManualTime, OperatorSettings, RoutinePrerequisite, TimezoneSetting, Warning, PANEL_TIMEZONES,
};
use variegated_shot_plan::{Editor, ShotPlan, Until, ROW_WIDTH};

/// How long the opening screen waits for a choice before it goes away.
pub const TEACH_TIMEOUT_MS: u64 = 30_000;
/// How long a stored stop is shown.
pub const STORED_MS: u64 = 5_000;
/// How long `START ANYWAY?` stays an offer.
pub const NO_SCALE_MS: u64 = 10_000;

/// The screen in front of the machine's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Front {
    /// None: the menu, or what the machine is doing.
    #[default]
    None,
    /// The opening screen: which button to teach.
    Teach,
    /// What is stored on a button, shown while the machine is off. Counted from 1.
    Stored {
        /// Which button, 1-4 or 6.
        button: u8,
        /// Where it stops.
        stop: StoredStop,
        /// Shown because somebody wanted to edit it, which only the web page can.
        on_web: bool,
    },
    /// A shot that stops on weight was asked for, and there is no scale.
    NoScale {
        /// The button's slot, 0-3. Pressing it again starts the shot anyway.
        slot: u8,
    },
    /// Editing a button's shot.
    Plan {
        /// The button's slot, 0-3.
        slot: u8,
        /// What the editor shows.
        rows: PlanRows,
    },
    /// Choosing a time zone.
    Timezone {
        /// Position in [`PANEL_TIMEZONES`].
        zone: u8,
    },
    /// Setting the clock.
    Clock(ClockEdit),
}

/// Where a stored shot stops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum StoredStop {
    /// At a time, an amount of water or a weight.
    At {
        /// Seconds.
        seconds: Option<u16>,
        /// Millilitres.
        millilitres: Option<u16>,
        /// Grams.
        grams: Option<u16>,
    },
    /// The shot was made on the web page and has no stop that the panel can show.
    OnWeb,
}

impl StoredStop {
    /// Where a stored shot stops, whether or not the panel can show the rest of it.
    pub fn of(routine: &Routine) -> Self {
        if let Some(plan) = ShotPlan::from_routine(routine) {
            return variegated_shot_plan::teach::stop_shown(&plan, routine).into();
        }
        let stop = variegated_shot_plan::teach::stop_of(routine);
        if stop.is_never() { StoredStop::OnWeb } else { stop.into() }
    }
}

impl From<Until> for StoredStop {
    fn from(until: Until) -> Self {
        StoredStop::At {
            seconds: until.seconds,
            millilitres: until.millilitres,
            grams: until.grams,
        }
    }
}

/// The shot plan editor's two rows, in a form that can be copied to the displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct PlanRows {
    /// ASCII, padded with spaces.
    text: [[u8; ROW_WIDTH]; 2],
    /// Row, first column and one past the last column of the value that blinks.
    pub blinking: Option<(u8, u8, u8)>,
}

impl PlanRows {
    /// What `editor` shows now.
    pub fn of(editor: &Editor) -> Self {
        let rows = editor.rows();
        let mut text = [[b' '; ROW_WIDTH]; 2];
        for (row, from) in text.iter_mut().zip(&rows.text) {
            for (to, byte) in row.iter_mut().zip(from.bytes()) {
                *to = byte;
            }
        }
        let blinking = rows
            .blinking
            .map(|(row, columns)| (row as u8, columns.start as u8, columns.end as u8));
        Self { text, blinking }
    }

    /// One row.
    pub fn row(&self, row: usize) -> &str {
        core::str::from_utf8(&self.text[row]).unwrap_or_default()
    }
}

/// Which part of the clock the buttons change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ClockField {
    /// The day of the week, which is all of the date that schedules look at.
    Weekday,
    /// The hour.
    Hour,
    /// The minute.
    Minute,
}

/// The clock being set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ClockEdit {
    /// Monday is 0.
    weekday: u8,
    hour: u8,
    minute: u8,
    field: ClockField,
}

impl ClockEdit {
    /// Start at this time.
    pub const fn new(weekday: Weekday, hour: u8, minute: u8) -> Self {
        Self { weekday: weekday as u8, hour, minute, field: ClockField::Weekday }
    }

    /// The hour.
    pub const fn hour(&self) -> u8 {
        self.hour
    }

    /// The minute.
    pub const fn minute(&self) -> u8 {
        self.minute
    }

    /// Which part changes.
    pub const fn field(&self) -> ClockField {
        self.field
    }

    /// The day, in three capitals.
    pub fn day(&self) -> &'static str {
        day_name(self.time().weekday)
    }

    /// What was set.
    pub fn time(&self) -> ManualTime {
        ManualTime {
            weekday: Weekday::try_from(self.weekday).unwrap_or(Weekday::Mon),
            hour: self.hour,
            minute: self.minute,
        }
    }

    /// Step the current part, going round at the ends.
    pub fn change(&mut self, by: i16) {
        let turn = |value: u8, size: i16| (value as i16 + by).rem_euclid(size) as u8;
        match self.field {
            ClockField::Weekday => self.weekday = turn(self.weekday, 7),
            ClockField::Hour => self.hour = turn(self.hour, 24),
            ClockField::Minute => self.minute = turn(self.minute, 60),
        }
    }

    /// Go to the next part. False on the last one.
    pub fn next(&mut self) -> bool {
        self.field = match self.field {
            ClockField::Weekday => ClockField::Hour,
            ClockField::Hour => ClockField::Minute,
            ClockField::Minute => return false,
        };
        true
    }

    /// Go to the previous part. False on the first one.
    pub fn previous(&mut self) -> bool {
        self.field = match self.field {
            ClockField::Weekday => return false,
            ClockField::Hour => ClockField::Weekday,
            ClockField::Minute => ClockField::Hour,
        };
        true
    }
}

/// A weekday in three capitals.
pub const fn day_name(day: Weekday) -> &'static str {
    match day {
        Weekday::Mon => "MON",
        Weekday::Tue => "TUE",
        Weekday::Wed => "WED",
        Weekday::Thu => "THU",
        Weekday::Fri => "FRI",
        Weekday::Sat => "SAT",
        Weekday::Sun => "SUN",
    }
}

/// Where the zone list starts for a stored zone. Amsterdam for a machine that has none yet.
pub fn zone_position(name: &str) -> u8 {
    let find = |name: &str| PANEL_TIMEZONES.iter().position(|zone| *zone == name);
    find(name).or_else(|| find("Europe/Amsterdam")).unwrap_or(0) as u8
}

/// The zone at a position, wrapping.
pub fn stepped_zone(zone: u8, by: i16) -> u8 {
    (zone as i16 + by).rem_euclid(PANEL_TIMEZONES.len() as i16) as u8
}

/// The setting for a zone position.
pub fn zone_setting(zone: u8) -> Option<TimezoneSetting> {
    TimezoneSetting::new(PANEL_TIMEZONES.get(zone as usize)?)
}

/// What the panel knows about the shot on one of the buttons 1-4.
#[derive(Debug, Clone)]
pub struct ButtonShot {
    /// What the machine has to have for it.
    pub prerequisites: Vec<RoutinePrerequisite>,
    /// It stops on weight, so without a scale the panel asks first.
    pub needs_scale: bool,
    /// Where it stops.
    pub stop: StoredStop,
}

impl ButtonShot {
    /// Read it from the stored routine. An empty button has its default shot.
    pub fn of(slot: usize, routine: Option<&Routine>) -> Self {
        let Some(routine) = routine else {
            return Self {
                prerequisites: Vec::new(),
                needs_scale: false,
                stop: ShotPlan::default_for(slot).stop.into(),
            };
        };
        Self {
            prerequisites: routine.prerequisites.clone(),
            needs_scale: variegated_routine_prerequisites::ends_on_weight(routine),
            stop: StoredStop::of(routine),
        }
    }
}

/// The taught hot water time, as a stop.
pub fn hot_water_stop(settings: Option<&OperatorSettings>) -> StoredStop {
    StoredStop::At {
        seconds: settings.map(|settings| settings.hot_water_seconds as u16),
        millilitres: None,
        grams: None,
    }
}

/// Something that just happened, shown for a while and gone at the next button.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Message {
    /// This dose was taken from the scale, in grams.
    Dose(f32),
    /// The result of a teach, which `Status` has.
    Taught,
    /// The shot plan was saved.
    Saved,
    /// A scale connected. Its name is in `Status`.
    ScaleConnected,
    /// The scale went away outside a shot.
    ScaleLost,
    /// Wi-Fi setup succeeded.
    WifiConnected,
}

impl Message {
    /// How long it stays.
    pub const fn duration_ms(self) -> u64 {
        match self {
            // The two you read rather than notice.
            Message::Dose(_) | Message::Taught => 10_000,
            Message::Saved => 1_500,
            Message::ScaleConnected | Message::ScaleLost | Message::WifiConnected => 3_000,
        }
    }
}

/// A set of warnings, one bit each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct WarningSet(u16);

impl WarningSet {
    /// These warnings.
    pub fn of(warnings: &[Warning]) -> Self {
        Self(warnings.iter().fold(0, |set, warning| set | Self::bit(*warning)))
    }

    /// Whether it holds `warning`.
    pub fn contains(self, warning: Warning) -> bool {
        self.0 & Self::bit(warning) != 0
    }

    const fn bit(warning: Warning) -> u16 {
        1 << warning as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_clock_goes_round_and_through_its_parts() {
        let mut clock = ClockEdit::new(Weekday::Sun, 23, 59);
        clock.change(1);
        assert_eq!(clock.day(), "MON");
        assert!(!clock.previous());
        assert!(clock.next());
        clock.change(1);
        assert!(clock.next());
        clock.change(1);
        assert!(!clock.next());
        assert_eq!(clock.time(), ManualTime { weekday: Weekday::Mon, hour: 0, minute: 0 });
    }

    #[test]
    fn an_empty_button_has_its_default_shot() {
        let shot = ButtonShot::of(1, None);
        assert_eq!(shot.stop, StoredStop::At { seconds: None, millilitres: Some(80), grams: None });
        assert!(!shot.needs_scale);
    }

    #[test]
    fn stepping_through_the_zones_wraps_and_every_zone_can_be_stored() {
        assert_eq!(stepped_zone(0, -1) as usize, PANEL_TIMEZONES.len() - 1);
        for zone in 0..PANEL_TIMEZONES.len() as u8 {
            assert_eq!(zone_position(zone_setting(zone).unwrap().as_str()), zone);
        }
    }
}
