//! What running the machine from its own panel needs: the operator's settings, the procedures
//! (drain, backflush, first start), teaching, warnings, and the block in `Status` that reports
//! them.
//!
//! Types only. The rules that act on them live in `variegated-controller-lib`'s `operation`
//! module, where they are tested on the host.

use crate::bluetooth::BluetoothName;
use crate::control::group::GroupBrewControlState;
use crate::RoutineIndex;
use chrono::Weekday;

#[cfg(feature = "sequential-storage")]
use crc::{Crc, CRC_32_ISCSI};
#[cfg(feature = "sequential-storage")]
use postcard::{from_bytes_crc32, to_slice_crc32};
#[cfg(feature = "sequential-storage")]
use sequential_storage::map::{SerializationError, Value};

/// Whether the machine may heat while the tank is empty or removed.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum HeatWithoutTank {
    /// Both heaters stop.
    Off,
    /// A boiler that was hot when the machine was switched on keeps heating; a cold one waits.
    #[default]
    Hot,
    /// Heating is allowed, also from cold.
    On,
}

/// What the button lights do in one situation.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PanelLight {
    Off,
    Dimmed,
    Breathing,
    #[default]
    On,
}

/// Shortest hot water time the panel stores.
pub const MIN_HOT_WATER_SECONDS: u8 = 1;
/// Longest hot water time: two digits is what fits on the display.
pub const MAX_HOT_WATER_SECONDS: u8 = 99;

/// Shortest wait before a scale that sits still is let go.
pub const MIN_SCALE_IDLE_MINUTES: u8 = 1;
/// Longest: two digits.
pub const MAX_SCALE_IDLE_MINUTES: u8 = 60;

/// The settings the on-machine controls added.
///
/// A record of its own rather than more fields on the machine configuration. That one is stored
/// without a version, so a field added to it makes every stored copy unreadable and the machine
/// silently falls back to factory settings.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OperatorSettings {
    /// Only open the group with the pump turning. For machines without the group's restrictor,
    /// where an open group and a still pump would let the coffee boiler boil dry.
    pub boiler_guard: bool,
    pub heat_without_tank: HeatWithoutTank,
    /// Neither heater runs, whatever else is set.
    pub heat_disabled: bool,
    /// Let the steam boiler refill while hot water runs.
    pub fill_while_dispensing: bool,
    pub light_when_off: PanelLight,
    pub light_when_heating: PanelLight,
    pub light_when_hot: PanelLight,
    /// How long hot water runs before it stops by itself.
    pub hot_water_seconds: u8,
    /// Let go of a scale whose weight has not moved, while nobody uses the machine, so that
    /// it can switch itself off. Using the machine connects it again.
    pub release_idle_scale: bool,
    /// How long the weight and the machine have to be still for that, in minutes.
    pub scale_idle_minutes: u8,
}

impl Default for OperatorSettings {
    fn default() -> Self {
        Self {
            // On, because "Reset to defaults" must not quietly remove the protection.
            boiler_guard: true,
            heat_without_tank: HeatWithoutTank::Hot,
            heat_disabled: false,
            fill_while_dispensing: false,
            light_when_off: PanelLight::Off,
            light_when_heating: PanelLight::Breathing,
            light_when_hot: PanelLight::On,
            hot_water_seconds: 12,
            release_idle_scale: true,
            scale_idle_minutes: 3,
        }
    }
}

/// One change to [`OperatorSettings`].
///
/// One variant per setting instead of the whole struct, so that a web page holding an old copy
/// cannot put back a setting that was just changed on the machine.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OperatorSetting {
    BoilerGuard(bool),
    HeatWithoutTank(HeatWithoutTank),
    HeatDisabled(bool),
    FillWhileDispensing(bool),
    LightWhenOff(PanelLight),
    LightWhenHeating(PanelLight),
    LightWhenHot(PanelLight),
    HotWaterSeconds(u8),
    ReleaseIdleScale(bool),
    ScaleIdleMinutes(u8),
}

impl OperatorSettings {
    /// Apply one change, keeping the hot water time within what the display can show.
    pub fn apply(&mut self, setting: OperatorSetting) {
        match setting {
            OperatorSetting::BoilerGuard(on) => self.boiler_guard = on,
            OperatorSetting::HeatWithoutTank(value) => self.heat_without_tank = value,
            OperatorSetting::HeatDisabled(on) => self.heat_disabled = on,
            OperatorSetting::FillWhileDispensing(on) => self.fill_while_dispensing = on,
            OperatorSetting::LightWhenOff(light) => self.light_when_off = light,
            OperatorSetting::LightWhenHeating(light) => self.light_when_heating = light,
            // The panel has to show that the machine is ready, so "off" is not a choice here.
            OperatorSetting::LightWhenHot(PanelLight::Off) => self.light_when_hot = PanelLight::On,
            OperatorSetting::LightWhenHot(light) => self.light_when_hot = light,
            OperatorSetting::HotWaterSeconds(seconds) => {
                self.hot_water_seconds = seconds.clamp(MIN_HOT_WATER_SECONDS, MAX_HOT_WATER_SECONDS)
            }
            OperatorSetting::ReleaseIdleScale(on) => self.release_idle_scale = on,
            OperatorSetting::ScaleIdleMinutes(minutes) => {
                self.scale_idle_minutes = minutes.clamp(MIN_SCALE_IDLE_MINUTES, MAX_SCALE_IDLE_MINUTES)
            }
        }
    }
}

/// The volume a weight shot reached the first time it ended on weight, kept as its stand-in for
/// when the scale is not there.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LearnedVolume {
    pub routine: RoutineIndex,
    /// Checksum of the shot it was learned from. Editing the shot changes it, and with that the
    /// learned amount no longer applies.
    pub routine_crc: u32,
    pub millilitres: u16,
}

/// How many learned volumes are kept. The oldest makes room for a new one.
pub const MAX_LEARNED_VOLUMES: usize = 16;

/// Everything stored under the operator key: the settings, and what the machine has to remember
/// about itself.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OperatorRecord {
    pub settings: OperatorSettings,
    /// Mode and targets of free brewing. `None` until they are first changed.
    pub free_brew: Option<GroupBrewControlState>,
    /// The first start question has been answered at least once since the machine was set up or
    /// reset. Until then it is asked at every power-up, also when the time is known.
    pub first_start_answered: bool,
    /// The full check of the first start failed, so the coffee boiler must not heat.
    pub coffee_not_full: bool,
    /// The level probe kept reading wet while the steam boiler was being emptied.
    pub level_probe_bad: bool,
    pub learned: heapless::Vec<LearnedVolume, MAX_LEARNED_VOLUMES>,
}

impl OperatorRecord {
    /// The stand-in volume for this exact version of a shot.
    pub fn learned_volume(&self, routine: RoutineIndex, routine_crc: u32) -> Option<u16> {
        self.learned
            .iter()
            .find(|entry| entry.routine == routine && entry.routine_crc == routine_crc)
            .map(|entry| entry.millilitres)
    }

    /// Remember a shot's volume, replacing whatever was known about that button or routine.
    pub fn learn_volume(&mut self, learned: LearnedVolume) {
        self.learned.retain(|entry| entry.routine != learned.routine);
        if self.learned.is_full() {
            self.learned.remove(0);
        }
        let _ = self.learned.push(learned);
    }
}

#[cfg(feature = "sequential-storage")]
impl<'a> Value<'a> for OperatorRecord {
    fn serialize_into(&self, buffer: &mut [u8]) -> Result<usize, SerializationError> {
        let crc = Crc::<u32>::new(&CRC_32_ISCSI);
        match to_slice_crc32(self, buffer, crc.digest()) {
            Ok(bytes) => Ok(bytes.len()),
            Err(postcard::Error::SerializeBufferFull) => Err(SerializationError::BufferTooSmall),
            Err(_) => Err(SerializationError::InvalidData),
        }
    }

    fn deserialize_from(buffer: &'a [u8]) -> Result<(Self, usize), SerializationError>
    where
        Self: Sized,
    {
        let crc = Crc::<u32>::new(&CRC_32_ISCSI);
        if let Ok(value) = from_bytes_crc32(buffer, crc.digest()) {
            return Ok((value, buffer.len()));
        }
        // Stored before the scale settings were added. Postcard keeps no field names, so the
        // old layout is read as what it was, rather than losing everything to the defaults.
        match from_bytes_crc32::<legacy::OperatorRecordV1>(buffer, crc.digest()) {
            Ok(old) => Ok((old.into(), buffer.len())),
            Err(_) => Err(SerializationError::InvalidFormat),
        }
    }
}

/// Earlier layouts of [`OperatorRecord`], only for reading what is stored.
#[cfg(feature = "sequential-storage")]
mod legacy {
    use super::*;

    /// [`OperatorSettings`] before `release_idle_scale` and `scale_idle_minutes`.
    #[derive(serde::Deserialize)]
    pub struct OperatorSettingsV1 {
        boiler_guard: bool,
        heat_without_tank: HeatWithoutTank,
        heat_disabled: bool,
        fill_while_dispensing: bool,
        light_when_off: PanelLight,
        light_when_heating: PanelLight,
        light_when_hot: PanelLight,
        hot_water_seconds: u8,
    }

    #[derive(serde::Deserialize)]
    pub struct OperatorRecordV1 {
        settings: OperatorSettingsV1,
        free_brew: Option<GroupBrewControlState>,
        first_start_answered: bool,
        coffee_not_full: bool,
        level_probe_bad: bool,
        learned: heapless::Vec<LearnedVolume, MAX_LEARNED_VOLUMES>,
    }

    impl From<OperatorRecordV1> for OperatorRecord {
        fn from(old: OperatorRecordV1) -> Self {
            let s = old.settings;
            Self {
                settings: OperatorSettings {
                    boiler_guard: s.boiler_guard,
                    heat_without_tank: s.heat_without_tank,
                    heat_disabled: s.heat_disabled,
                    fill_while_dispensing: s.fill_while_dispensing,
                    light_when_off: s.light_when_off,
                    light_when_heating: s.light_when_heating,
                    light_when_hot: s.light_when_hot,
                    hot_water_seconds: s.hot_water_seconds,
                    ..OperatorSettings::default()
                },
                free_brew: old.free_brew,
                first_start_answered: old.first_start_answered,
                coffee_not_full: old.coffee_not_full,
                level_probe_bad: old.level_probe_bad,
                learned: old.learned,
            }
        }
    }
}

/// Something wrong that stays on the display until it is dealt with.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Warning {
    TankEmpty,
    /// The steam boiler did not fill in time. Cleared by switching off and on.
    FillTimeout,
    /// The pump was given a command and did not turn.
    PumpStopped,
    /// 11.5 bar was reached with the pump running.
    OverPressure,
    /// The boiler guard did not open the group: no pressure behind it.
    NoPressure,
    /// The first start was not answered, or the coffee boiler is not full.
    NotFilled,
    /// The scale went away during a weight shot.
    ScaleLost,
    HeatDisabled,
    LevelProbeBad,
}

impl Warning {
    /// Whether pressing any button takes it away. The others go when their cause does.
    pub const fn clears_on_button(self) -> bool {
        matches!(self, Warning::PumpStopped | Warning::OverPressure | Warning::NoPressure)
    }
}

pub const MAX_WARNINGS: usize = 9;

/// A guided sequence that has the machine to itself.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Procedure {
    /// Empty the steam boiler through the hot water wand.
    Drain,
    Backflush,
    /// Fill both boilers of a machine that may be empty.
    FirstStart,
}

/// Where a procedure is. What the panel draws, one screen per variant.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcedureStatus {
    DrainCountdown { seconds: u8 },
    Draining { seconds_left: u8 },
    /// Not enough steam pressure to push the water out.
    DrainRefused,
    BackflushPumping { round: u8, rounds: u8 },
    BackflushResting { round: u8, rounds: u8, seconds_left: u8 },
    /// Pressure was not reached: probably no blind basket.
    BackflushNoPressure,
    BackflushDone,
    /// Asking for the bleed screw to be opened.
    OpenBleedScrew,
    /// Pump on, group closed. `paused` while the tank is empty.
    FillingCoffee { paused: bool },
    ShutBleedScrew,
    /// Building 1 bar against the closed group to see whether the boiler is full.
    CheckingFull,
    CoffeeNotFull,
    /// First start is refused on a hot machine.
    CoffeeTooHot,
}

/// What the machine asks after being powered up without knowing the time.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StartupQuestion {
    Timezone,
    Clock,
    FirstStart,
}

/// What is being taught, or was just taught.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TeachTarget {
    /// The shot on a panel button, counted from 1 like the buttons themselves.
    Button(u8),
    HotWater,
}

/// How a teach ended.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TeachResult {
    pub target: TeachTarget,
    /// False when nothing usable was measured.
    pub saved: bool,
    pub seconds: u16,
    pub millilitres: Option<u16>,
    pub grams: Option<u16>,
    /// Last step reached and how many there are, counted from 1.
    pub step: u8,
    pub steps: u8,
}

#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HotWaterStatus {
    pub elapsed_seconds: u8,
    pub target_seconds: u8,
}

/// When a schedule next switches the machine on.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NextStart {
    pub weekday: Weekday,
    pub hour: u8,
    pub minute: u8,
    /// More than 24 hours away, so the day has to be said.
    pub beyond_a_day: bool,
}

#[cfg(feature = "defmt")]
impl defmt::Format for NextStart {
    fn format(&self, f: defmt::Formatter) {
        defmt::write!(f, "NextStart {{ {:02}:{:02} }}", self.hour, self.minute)
    }
}

/// The scale that is connected now.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScaleStatus {
    pub name: BluetoothName,
    pub connected: bool,
    /// Saved, so the machine connects to this one only.
    pub saved: bool,
    /// Found and being connected to: the link is up, the weights are not coming yet.
    pub connecting: bool,
}

/// The on-machine controls' part of `Status`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OperationStatus {
    pub warnings: heapless::Vec<Warning, MAX_WARNINGS>,
    pub procedure: Option<ProcedureStatus>,
    pub question: Option<StartupQuestion>,
    /// Being taught right now.
    pub teaching: Option<TeachTarget>,
    /// Counts up with every finished teach, so a panel can tell a new result from an old one.
    pub teach_count: u8,
    pub last_teach: Option<TeachResult>,
    pub hot_water: Option<HotWaterStatus>,
    /// Whether each heater's output is on at this moment, pulse by pulse.
    pub brew_heater_on: bool,
    pub steam_heater_on: bool,
    pub next_start: Option<NextStart>,
    pub scale: Option<ScaleStatus>,
    /// The running shot counts in ml because its scale is missing.
    pub shot_on_volume: bool,
    /// The machine ended the last shot itself: the pump failed, the tank ran empty or it took too
    /// long. False when it reached its stop, or somebody pressed a button.
    pub shot_cut_short: bool,
}

#[cfg(feature = "defmt")]
impl defmt::Format for OperationStatus {
    fn format(&self, f: defmt::Formatter) {
        defmt::write!(
            f,
            "OperationStatus {{ warnings: {}, procedure: {}, question: {} }}",
            self.warnings.as_slice(),
            self.procedure,
            self.question
        );
    }
}

/// The time as set by hand. The machine picks the nearest date with that weekday, because the
/// display has no room to ask for one and only the weekday matters to a schedule.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManualTime {
    pub weekday: Weekday,
    pub hour: u8,
    pub minute: u8,
}

/// What the on-machine controls can ask for. Carried by `MachineCommand::Operate`.
///
/// Its own enum rather than a dozen more variants on `MachineCommand`: a machine without these
/// functions then has one arm to refuse.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "schema", derive(variegated_postcard_schema::PostcardSchema))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Operation {
    Set(OperatorSetting),
    StartProcedure(Procedure),
    /// FN during a procedure: go to the next step.
    AdvanceProcedure,
    /// Button 4 during a first start: go back one step.
    StepProcedureBack,
    StopProcedure,
    /// "No" to the first start question: the machine is already filled.
    DeclineFirstStart,
    /// Leave the time zone or clock question unanswered.
    SkipQuestion,
    SetClock(ManualTime),
    Teach(TeachTarget),
    /// Run a weight shot although there is no scale, on its volume.
    RunWithoutScale(RoutineIndex),
    /// A button was pressed: clears the warnings that wait for one, and counts as use.
    ButtonPressed,
    /// Keep the connected scale, and connect to that one only from now on.
    SaveScale,
    ForgetScale,
    /// Erase everything stored and restart. Only while off.
    ResetToDefaults,
    /// A schedule wants the machine off. Waits for a running shot and a minute of rest.
    ScheduledOff,
}

#[cfg(feature = "defmt")]
impl defmt::Format for Operation {
    fn format(&self, f: defmt::Formatter) {
        match self {
            Operation::Set(setting) => defmt::write!(f, "Set({})", setting),
            Operation::StartProcedure(procedure) => defmt::write!(f, "StartProcedure({})", procedure),
            Operation::AdvanceProcedure => defmt::write!(f, "AdvanceProcedure"),
            Operation::StepProcedureBack => defmt::write!(f, "StepProcedureBack"),
            Operation::StopProcedure => defmt::write!(f, "StopProcedure"),
            Operation::DeclineFirstStart => defmt::write!(f, "DeclineFirstStart"),
            Operation::SkipQuestion => defmt::write!(f, "SkipQuestion"),
            Operation::SetClock(time) => defmt::write!(f, "SetClock({}:{})", time.hour, time.minute),
            Operation::Teach(target) => defmt::write!(f, "Teach({})", target),
            Operation::RunWithoutScale(index) => defmt::write!(f, "RunWithoutScale({})", index),
            Operation::ButtonPressed => defmt::write!(f, "ButtonPressed"),
            Operation::SaveScale => defmt::write!(f, "SaveScale"),
            Operation::ForgetScale => defmt::write!(f, "ForgetScale"),
            Operation::ResetToDefaults => defmt::write!(f, "ResetToDefaults"),
            Operation::ScheduledOff => defmt::write!(f, "ScheduledOff"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protection_is_on_by_default() {
        assert!(OperatorSettings::default().boiler_guard);
        assert_eq!(OperatorSettings::default().heat_without_tank, HeatWithoutTank::Hot);
        assert!(!OperatorSettings::default().heat_disabled);
    }

    #[test]
    fn values_the_display_cannot_show_are_held_back() {
        let mut settings = OperatorSettings::default();
        settings.apply(OperatorSetting::HotWaterSeconds(200));
        assert_eq!(settings.hot_water_seconds, 99);
        settings.apply(OperatorSetting::HotWaterSeconds(0));
        assert_eq!(settings.hot_water_seconds, 1);
        settings.apply(OperatorSetting::LightWhenHot(PanelLight::Off));
        assert_eq!(settings.light_when_hot, PanelLight::On);
    }

    #[test]
    fn a_learned_volume_belongs_to_one_version_of_a_shot() {
        let mut record = OperatorRecord::default();
        let routine = RoutineIndex::Function(1);
        record.learn_volume(LearnedVolume { routine, routine_crc: 7, millilitres: 38 });
        assert_eq!(record.learned_volume(routine, 7), Some(38));
        assert_eq!(record.learned_volume(routine, 8), None);

        record.learn_volume(LearnedVolume { routine, routine_crc: 8, millilitres: 41 });
        assert_eq!(record.learned.len(), 1);
        assert_eq!(record.learned_volume(routine, 8), Some(41));
    }

    #[test]
    fn learning_more_than_fits_drops_the_oldest() {
        let mut record = OperatorRecord::default();
        for index in 0..=MAX_LEARNED_VOLUMES as u8 {
            record.learn_volume(LearnedVolume {
                routine: RoutineIndex::Custom(index as _),
                routine_crc: 1,
                millilitres: 30,
            });
        }
        assert_eq!(record.learned.len(), MAX_LEARNED_VOLUMES);
        assert_eq!(record.learned_volume(RoutineIndex::Custom(0), 1), None);
        assert_eq!(record.learned_volume(RoutineIndex::Custom(MAX_LEARNED_VOLUMES as _), 1), Some(30));
    }

    #[cfg(feature = "sequential-storage")]
    #[test]
    fn the_record_survives_flash() {
        let mut record = OperatorRecord::default();
        record.settings.heat_disabled = true;
        record.free_brew = Some(GroupBrewControlState::default());
        record.learn_volume(LearnedVolume {
            routine: RoutineIndex::Function(4),
            routine_crc: 9,
            millilitres: 110,
        });
        let mut buffer = [0u8; 512];
        let written = record.serialize_into(&mut buffer).unwrap();
        let (back, _) = OperatorRecord::deserialize_from(&buffer[..written]).unwrap();
        assert_eq!(back, record);
    }

    /// A record written before the scale settings existed keeps everything it had.
    #[cfg(feature = "sequential-storage")]
    #[test]
    fn a_record_from_before_the_scale_settings_is_still_read() {
        #[derive(serde::Serialize)]
        struct OldSettings(bool, HeatWithoutTank, bool, bool, PanelLight, PanelLight, PanelLight, u8);
        #[derive(serde::Serialize)]
        struct OldRecord(
            OldSettings,
            Option<GroupBrewControlState>,
            bool,
            bool,
            bool,
            heapless::Vec<LearnedVolume, MAX_LEARNED_VOLUMES>,
        );
        let learned = LearnedVolume { routine: RoutineIndex::Function(2), routine_crc: 5, millilitres: 42 };
        let old = OldRecord(
            OldSettings(false, HeatWithoutTank::On, true, true, PanelLight::Dimmed, PanelLight::Off, PanelLight::Breathing, 20),
            None,
            true,
            false,
            true,
            heapless::Vec::from_slice(&[learned]).unwrap(),
        );
        let mut buffer = [0u8; 512];
        let crc = Crc::<u32>::new(&CRC_32_ISCSI);
        let written = postcard::to_slice_crc32(&old, &mut buffer, crc.digest()).unwrap().len();

        let (back, _) = OperatorRecord::deserialize_from(&buffer[..written]).unwrap();
        assert!(!back.settings.boiler_guard);
        assert_eq!(back.settings.heat_without_tank, HeatWithoutTank::On);
        assert_eq!(back.settings.light_when_hot, PanelLight::Breathing);
        assert_eq!(back.settings.hot_water_seconds, 20);
        assert!(back.first_start_answered && back.level_probe_bad && !back.coffee_not_full);
        assert_eq!(back.learned_volume(RoutineIndex::Function(2), 5), Some(42));
        // And the new settings start at their defaults.
        assert!(back.settings.release_idle_scale);
        assert_eq!(back.settings.scale_idle_minutes, 3);
    }
}
