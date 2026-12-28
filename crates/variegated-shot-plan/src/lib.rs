//! A shot as the machine's own panel shows it: when to stop, and up to eight steps.
//!
//! The machine stores and runs a [`Routine`], which can express far more than two rows of sixteen
//! characters can show. A [`ShotPlan`] is the part of it that fits. [`ShotPlan::to_routine`]
//! writes one out, [`ShotPlan::from_routine`] reads one back, and the reading is strict: a shot
//! that uses anything this model doesn't have gives `None`, so it can be run but not opened here,
//! and therefore not damaged here either.
//!
//! # What the plan's words become
//!
//! - *Stop shot at* becomes an exit on **every** step, because the engine only looks at the step
//!   it is in.
//! - The ml and weight of a step count from the start of the shot. Reaching the value of a later
//!   step ends every step before it, which is a jump over them.
//! - The ml next to a weight stop only counts when the shot has no scale.
//! - What a step ramps over is its own: it counts from where the step starts, and concerns no
//!   other step. When to go on is something else, and works as for any step. Without that it goes on
//!   when the ramp is done.
//! - A flow or pressure to go on at is the step's own too. "Falls below" counts once the value has
//!   been above it in that step, or a step would end before its pump got going.
//!
//! # What a shot from the web page may do differently
//!
//! It is read as the same shot when it only says things in another way: preparation in a step of
//! its own, a target or limit that is left out because it still holds, a separate last step that
//! stops. What means something else is remembered: [`PlanStep::carries_on`],
//! [`PlanStep::ignores_later`] and [`ShotPlan::tares`].
#![no_std]

extern crate alloc;

mod editor;
pub mod teach;

pub use editor::{Edit, Editor, Outcome, Rows, Screen, ROW_WIDTH};

use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use variegated_controller_types::{
    GroupBrewControlMode, GroupIndex, ParameterValue, Routine, RoutineCommand, RoutineExit,
    RoutineExitCondition, RoutinePrerequisite, RoutineStep, RoutineStepExitType, RoutineType,
    SensorCapability, StateCondition, TransitionOrigin, ROUTINE_FORMAT_VERSION,
};

/// The machine has one group.
const GROUP: GroupIndex = 0;

pub(crate) const WEIGHT: RoutinePrerequisite = RoutinePrerequisite { capability: SensorCapability::Weight };

/// Most steps one shot can have on the panel.
pub const MAX_STEPS: usize = 8;

/// When something ends. All `None` means it doesn't by itself; the first one reached wins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Until {
    pub seconds: Option<u16>,
    /// Since the start of the shot, also for a step.
    pub millilitres: Option<u16>,
    /// Since the start of the shot, also for a step.
    pub grams: Option<u16>,
}

/// Stands for an arrow down in the text of the editor, which is ASCII. The display has a character
/// of its own for it.
pub const FALLS_BELOW: char = '\\';

/// A flow or pressure at which a step goes on, in tenths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Above(u16),
    /// Also when it is so from the first moment.
    Below(u16),
    /// Only once it has been above it in the same step.
    FallsBelow(u16),
}

impl When {
    pub const fn value(self) -> u16 {
        match self {
            When::Above(value) | When::Below(value) | When::FallsBelow(value) => value,
        }
    }

    /// How the display writes it.
    pub const fn sign(self) -> char {
        match self {
            When::Above(_) => '>',
            When::Below(_) => '<',
            When::FallsBelow(_) => FALLS_BELOW,
        }
    }
}

/// How far a ramp goes, counted from where its step starts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Over {
    Seconds(u16),
    Millilitres(u16),
}

/// A value that moves in a straight line, and then stays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ramp {
    /// Where it ends up, in the same measure as the value it starts from.
    pub to: u16,
    pub over: Over,
}

impl Until {
    pub const fn is_never(&self) -> bool {
        self.seconds.is_none() && self.millilitres.is_none() && self.grams.is_none()
    }
}

/// What a step holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Target {
    #[default]
    Pressure,
    Flow,
    /// Pump speed, which the firmware calls duty.
    Duty,
}

impl Target {
    /// The letter on the display, the same one as during a shot.
    pub const fn letter(self) -> char {
        match self {
            Target::Pressure => 'P',
            Target::Flow => 'F',
            Target::Duty => 'D',
        }
    }

    /// A stored number as the engine wants it. Pressure and flow are kept in tenths, so that
    /// adding 0.1 ten times is exactly one; pump speed is in whole percent.
    fn engine_value(self, stored: u16) -> f32 {
        match self {
            Target::Pressure | Target::Flow => stored as f32 / 10.0,
            Target::Duty => stored as f32,
        }
    }

    fn stored_value(self, value: f32) -> Option<u16> {
        let scaled = if self == Target::Duty { value } else { value * 10.0 };
        whole(scaled)
    }

    const fn mode(self) -> GroupBrewControlMode {
        match self {
            Target::Pressure => GroupBrewControlMode::Pressure,
            Target::Flow => GroupBrewControlMode::GroupFlowRate,
            Target::Duty => GroupBrewControlMode::FixedDutyCycle,
        }
    }
}

/// One step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanStep {
    pub target: Target,
    /// Tenths of a bar or ml/s, or whole percent.
    pub value: u16,
    /// `None` for a value that stays the same.
    pub ramp: Option<Ramp>,
    /// In tenths: at most this flow while holding a pressure, otherwise at most this pressure.
    pub limit: Option<u16>,
    pub until: Until,
    /// Goes on at this flow.
    pub flow: Option<When>,
    /// Goes on at this pressure.
    pub pressure: Option<When>,
    /// The ramp starts from whatever was asked for last, instead of from [`Self::value`]. That is
    /// normally where the step before it ended, and `value` follows it. See
    /// [`ShotPlan::start_of`].
    pub carries_on: bool,
    /// The ml and weight of later steps don't end this one. The panel always lets them; a shot
    /// from the web page has to say so in every step, and mostly doesn't.
    pub ignores_later: bool,
}

impl PlanStep {
    /// A step that holds `value` until the shot stops.
    pub const fn holding(target: Target, value: u16) -> Self {
        let until = Until { seconds: None, millilitres: None, grams: None };
        Self {
            target,
            value,
            ramp: None,
            limit: None,
            until,
            flow: None,
            pressure: None,
            carries_on: false,
            ignores_later: false,
        }
    }

    /// Whether nothing of its own says when to go on.
    pub const fn is_open_ended(&self) -> bool {
        self.until.is_never() && self.flow.is_none() && self.pressure.is_none()
    }
}

/// See the module documentation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShotPlan {
    pub stop: Until,
    /// The scale is set to zero when it starts. The panel's screens don't show it.
    pub tares: bool,
    pub steps: heapless::Vec<PlanStep, MAX_STEPS>,
}

/// What the four shot buttons do until somebody changes them, in ml.
pub const DEFAULT_MILLILITRES: [u16; 4] = [40, 80, 55, 110];

impl ShotPlan {
    /// The shot of a button that was never set: 9 bar, at most 4 ml/s, an amount per button.
    pub fn default_for(button: usize) -> Self {
        let millilitres = DEFAULT_MILLILITRES.get(button).copied().unwrap_or(DEFAULT_MILLILITRES[0]);
        let mut steps = heapless::Vec::new();
        let _ = steps.push(PlanStep { limit: Some(40), ..PlanStep::holding(Target::Pressure, 90) });
        Self { stop: Until { millilitres: Some(millilitres), ..Until::default() }, tares: false, steps }
    }

    /// The step whose ml (or weight) ends step `index`: its own, or that of the first later step
    /// that has one.
    fn inherited(&self, index: usize, amount: impl Fn(&Until) -> Option<u16>) -> Option<(usize, u16)> {
        let reach = if self.steps[index].ignores_later { index + 1 } else { self.steps.len() };
        self.steps[..reach]
            .iter()
            .enumerate()
            .skip(index)
            .find_map(|(at, step)| amount(&step.until).map(|value| (at, value)))
    }

    /// The ml that ends step `index`, and whether that value belongs to a later step.
    pub fn millilitres_of(&self, index: usize) -> Option<(u16, bool)> {
        self.inherited(index, |until| until.millilitres).map(|(at, value)| (value, at != index))
    }

    /// The weight that ends step `index`, and whether that value belongs to a later step.
    pub fn grams_of(&self, index: usize) -> Option<(u16, bool)> {
        self.inherited(index, |until| until.grams).map(|(at, value)| (value, at != index))
    }

    /// Whether something says when step `index` goes on.
    ///
    /// A ramp does by itself. A weight alone doesn't count, because without a scale it is never
    /// reached.
    pub(crate) fn says_when(&self, index: usize) -> bool {
        let Some(step) = self.steps.get(index) else { return false };
        step.is_open_ended() && step.ramp.is_some()
            || step.flow.is_some()
            || step.pressure.is_some()
            || step.until.seconds.is_some()
            || self.millilitres_of(index).is_some()
    }

    /// Whether step `index` still misses an end. Only the last step may run until the shot stops.
    pub fn needs_an_end(&self, index: usize) -> bool {
        index + 1 < self.steps.len() && !self.says_when(index)
    }

    /// Where step `index` starts. `None` for a ramp that starts from wherever the machine is, after
    /// a step that held something else.
    pub fn start_of(&self, index: usize) -> Option<u16> {
        let step = self.steps.get(index)?;
        if !step.carries_on {
            return Some(step.value);
        }
        let before = self.steps[..index].last().filter(|before| before.target == step.target)?;
        Some(before.ramp.map_or(before.value, |ramp| ramp.to))
    }

    /// Let the ramps that carry on follow the step before them. After every change.
    pub(crate) fn settle(&mut self) {
        for index in 0..self.steps.len() {
            let start = self.start_of(index);
            let step = &mut self.steps[index];
            // Only a ramp over time can.
            let Some(Ramp { to, over: Over::Seconds(_) }) = step.ramp else {
                step.carries_on = false;
                continue;
            };
            if step.carries_on {
                step.value = start.unwrap_or(to);
            }
        }
    }

    /// Whether this shot can't do without a scale: it stops on weight, or its last step ends on
    /// nothing else.
    fn needs_weight(&self) -> bool {
        let last = self.steps.len().wrapping_sub(1);
        let by_weight = self.steps.get(last).is_some_and(|step| step.until.grams.is_some());
        self.stop.grams.is_some() || by_weight && !self.says_when(last)
    }

    /// Write the plan out as a routine the shot engine runs.
    pub fn to_routine(&self, name: &str) -> Routine {
        let steps = (0..self.steps.len()).map(|index| self.routine_step(index)).collect();
        // Said up front, which is what makes the panel ask "start anyway?" without a scale.
        let prerequisites = if self.needs_weight() { vec![WEIGHT] } else { vec![] };
        Routine {
            version: ROUTINE_FORMAT_VERSION,
            routine_type: RoutineType::HardwareButtonMapped,
            name: name.to_string(),
            parameters: vec![],
            derived_parameters: vec![],
            steps,
            finally: vec![RoutineCommand::StopBrewing(GROUP)],
            prerequisites,
            shot_annotations: vec![],
        }
    }

    fn routine_step(&self, index: usize) -> RoutineStep {
        let step = &self.steps[index];
        // The target first, the brew last: started the other way round, the pump would run on
        // whatever the previous shot left behind until the next command arrives.
        let mut entry_command = vec![target_command(step), limit_command(step)];
        if index == 0 {
            entry_command.push(RoutineCommand::StartBrewing(GROUP));
            if self.tares {
                entry_command.insert(0, RoutineCommand::TareGroupScale(GROUP));
            }
        }
        RoutineStep { entry_command, exits: self.exits(index), description: None }
    }

    fn exits(&self, index: usize) -> Vec<RoutineExit> {
        // First in every step, so that the shot stops even in the moment a step ends.
        let mut exits = stop_exits(
            self.stop.grams.map(number),
            self.stop.millilitres.map(number),
            self.stop.seconds.map(number),
            RoutineStepExitType::Finished,
        );
        exits.extend(self.amount_exits(index).into_iter().map(|(_, exit)| exit));
        let last = self.steps.len() - 1;
        let step = &self.steps[index];
        let then = self.after(index, index);
        let mut exit = |condition| exits.push(RoutineExit::new(condition, then));
        if let Some(seconds) = step.until.seconds {
            exit(RoutineExitCondition::After(number(seconds)));
        }
        for condition in [step.flow.map(flow_condition), step.pressure.map(pressure_condition)] {
            if let Some(condition) = condition {
                exit(RoutineExitCondition::StateConditionMet(condition));
            }
        }
        // The end of the ramp, when nothing else says when to go on. The last one stays where it got
        // to until the shot stops.
        if let Some(ramp) = step.ramp
            && step.is_open_ended()
            && index != last
        {
            exit(ramp_done(ramp.over));
        }
        exits
    }

    /// Where the shot goes from step `index` once the value of step `at` is reached.
    fn after(&self, index: usize, at: usize) -> RoutineStepExitType {
        if at + 1 == self.steps.len() {
            RoutineStepExitType::Finished
        } else if at == index {
            RoutineStepExitType::NextStep
        } else {
            RoutineStepExitType::JumpToStep(at as u32 + 1)
        }
    }

    /// The exits of step `index` on ml and weight, each with the step the value belongs to.
    fn amount_exits(&self, index: usize) -> heapless::Vec<(usize, RoutineExit), 2> {
        let grams = self.inherited(index, |until| until.grams);
        let millilitres = self.inherited(index, |until| until.millilitres);
        let grams = grams.map(|(at, grams)| (at, weight_above(grams)));
        let millilitres = millilitres.map(|(at, millilitres)| {
            let total = StateCondition::InputVolumeAboveRelativeToStart(GROUP, number(millilitres));
            (at, RoutineExitCondition::StateConditionMet(total))
        });
        grams
            .into_iter()
            .chain(millilitres)
            .map(|(at, condition)| (at, RoutineExit::new(condition, self.after(index, at))))
            .collect()
    }

    /// Read a routine back, or `None` when it does something this model cannot show.
    pub fn from_routine(routine: &Routine) -> Option<Self> {
        Self::read(routine).map(|(plan, _)| plan)
    }

    /// As [`Self::from_routine`], with for each step which one of `routine` it came from.
    pub(crate) fn read(routine: &Routine) -> Option<(Self, Vec<usize>)> {
        let (routine, origins) = normalised(routine)?;
        if routine.steps.is_empty() || routine.steps.len() > MAX_STEPS {
            return None;
        }
        let last = routine.steps.len() - 1;
        let mut plan = ShotPlan::default();
        for (index, step) in routine.steps.iter().enumerate() {
            let mut commands = step.entry_command.as_slice();
            if let [RoutineCommand::TareGroupScale(GROUP), rest @ ..] = commands {
                plan.tares = true;
                commands = rest;
            }
            plan.steps.push(read_commands(commands, index == 0)?).ok()?;
        }
        plan.settle();

        // The exits, last step first: only then is a value known to be a step's own or a later
        // one's.
        plan.stop = read_stop(&routine);
        for index in (0..=last).rev() {
            let step = &mut plan.steps[index];
            for exit in &routine.steps[index].exits {
                let own_end = matches!(exit.then, RoutineStepExitType::NextStep)
                    || matches!(exit.then, RoutineStepExitType::Finished) && index == last;
                match exit.condition {
                    RoutineExitCondition::After(value) if own_end => {
                        step.until.seconds = Some(read_number(&value)?)
                    }
                    RoutineExitCondition::StateConditionMet(
                        StateCondition::InputVolumeAboveRelativeToStart(GROUP, value),
                    ) if own_end => {
                        let value = read_number(&value)?;
                        if index != last || plan.stop.grams.is_some() || Some(value) != plan.stop.millilitres {
                            step.until.millilitres = Some(value);
                        }
                    }
                    RoutineExitCondition::StateConditionMet(StateCondition::OutputWeightAbove(GROUP, value))
                        if own_end =>
                    {
                        let value = read_number(&value)?;
                        if index != last || Some(value) != plan.stop.grams {
                            step.until.grams = Some(value);
                        }
                    }
                    RoutineExitCondition::StateConditionMet(condition) if own_end => match condition {
                        StateCondition::GroupInputFlowRateAbove(GROUP, value) => {
                            step.flow = Some(When::Above(read_tenths(&value)?))
                        }
                        StateCondition::GroupInputFlowRateBelow(GROUP, value) => {
                            step.flow = Some(When::Below(read_tenths(&value)?))
                        }
                        StateCondition::GroupInputFlowRateFallsBelow(GROUP, value) => {
                            step.flow = Some(When::FallsBelow(read_tenths(&value)?))
                        }
                        StateCondition::GroupPressureAbove(GROUP, value) => {
                            step.pressure = Some(When::Above(read_tenths(&value)?))
                        }
                        StateCondition::GroupPressureBelow(GROUP, value) => {
                            step.pressure = Some(When::Below(read_tenths(&value)?))
                        }
                        StateCondition::GroupPressureFallsBelow(GROUP, value) => {
                            step.pressure = Some(When::FallsBelow(read_tenths(&value)?))
                        }
                        _ => {}
                    },
                    _ => {}
                }
            }
            // Going on when the ramp is done is what a ramp does by itself.
            if let Some(Ramp { over: Over::Seconds(seconds), .. }) = step.ramp
                && index != last
                && step.until == (Until { seconds: Some(seconds), ..Until::default() })
            {
                step.until = Until::default();
            }
            let mut passed_on = plan.amount_exits(index);
            passed_on.retain(|(at, _)| *at != index);
            let exits = &routine.steps[index].exits;
            plan.steps[index].ignores_later = !passed_on.is_empty()
                && !passed_on.iter().any(|(_, theirs)| exits.iter().any(|e| e.condition == theirs.condition));
        }

        // The proof. Whatever was missed or misread above makes the plan write a different
        // routine than the one that came in, and then it is not this model's to touch.
        same_shot(&plan.to_routine(&routine.name), &routine).then_some((plan, origins))
    }
}

/// `true` when both run the same shot. The order of exits is left out: apart from which of two is
/// checked first in the same tenth of a second it makes no difference. So is whether it asks for a
/// scale first, which is no part of the shot itself.
fn same_shot(ours: &Routine, theirs: &Routine) -> bool {
    ours.finally == theirs.finally
        && theirs.prerequisites.iter().all(|needed| *needed == WEIGHT)
        && ours.steps.len() == theirs.steps.len()
        && ours.steps.iter().zip(&theirs.steps).all(|(a, b)| {
            a.entry_command == b.entry_command
                && a.exits.len() == b.exits.len()
                && a.exits.iter().all(|exit| b.exits.contains(exit))
                && b.exits.iter().all(|exit| a.exits.contains(exit))
        })
}

/// The routine with the differences taken out that don't change the shot, and for each of its steps
/// which one of the original it came from.
///
/// Those are: descriptions, steps that only prepare, "full on" for 100%, the order of commands, a
/// target or limit that still holds, a separate last step that only stops, and an absent `finally`.
fn normalised(routine: &Routine) -> Option<(Routine, Vec<usize>)> {
    if !routine.parameters.is_empty() || !routine.derived_parameters.is_empty() {
        return None;
    }
    let mut routine = routine.clone();
    if routine.steps.len() > 1 && routine.steps.last().is_some_and(only_stops) {
        routine.steps.pop();
        let gone = routine.steps.len();
        for (index, step) in routine.steps.iter_mut().enumerate() {
            for exit in &mut step.exits {
                let leads_to = match exit.then {
                    RoutineStepExitType::NextStep => index + 1,
                    RoutineStepExitType::JumpToStep(to) => to as usize,
                    RoutineStepExitType::Finished => continue,
                };
                if leads_to == gone {
                    exit.then = RoutineStepExitType::Finished;
                }
            }
        }
    }
    let origins = fold_preparation(&mut routine.steps);
    let last = routine.steps.len().checked_sub(1)?;
    for (index, step) in routine.steps.iter_mut().enumerate() {
        for exit in &mut step.exits {
            exit.description = None;
            // Going past the last step is not something the engine survives.
            if index == last && matches!(exit.then, RoutineStepExitType::NextStep) {
                return None;
            }
            if matches!(exit.then, RoutineStepExitType::JumpToStep(to) if to as usize == index + 1) {
                exit.then = RoutineStepExitType::NextStep;
            }
        }
        step.exits.retain(|exit| !matches!(exit.condition, RoutineExitCondition::Never));

        for command in &mut step.entry_command {
            if *command == RoutineCommand::SetGroupFullOn(GROUP) {
                *command = RoutineCommand::SetGroupFixedDutyCycle(GROUP, ParameterValue::Static(100.0));
            }
        }
        step.entry_command.sort_by_key(place);
        let one_of_each = step.entry_command.windows(2).all(|pair| place(&pair[0]) != place(&pair[1]));
        // Setting the scale to zero halfway changes what every weight means.
        if !one_of_each || index > 0 && step.entry_command.iter().any(|c| place(c) == Place::Tare) {
            return None;
        }
    }
    for index in 0..=last {
        for wanted in [Place::Target, Place::Limit] {
            let commands = &routine.steps[index].entry_command;
            if commands.iter().any(|command| place(command) == wanted) {
                continue;
            }
            let command = match (index, wanted) {
                (0, Place::Limit) => RoutineCommand::ClearGroupLimit(GROUP),
                (0, _) => return None,
                _ => still_holds(&routine.steps, index, wanted)?,
            };
            let at = commands.iter().take_while(|command| place(command) < wanted).count();
            routine.steps[index].entry_command.insert(at, command);
        }
    }
    // The controller stops the brew when a routine ends, with or without being told.
    if routine.finally.is_empty() {
        routine.finally.push(RoutineCommand::StopBrewing(GROUP));
    }
    Some((routine, origins))
}

/// The order of a step's commands. They are all carried out at the same moment, so it says nothing
/// about the shot.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Tare,
    /// And anything this model doesn't know, which it then stumbles over.
    Target,
    Limit,
    Start,
}

fn place(command: &RoutineCommand) -> Place {
    match command {
        RoutineCommand::TareGroupScale(_) => Place::Tare,
        RoutineCommand::ClearGroupLimit(_)
        | RoutineCommand::SetGroupFlowRateLimit(..)
        | RoutineCommand::SetGroupPressureLimit(..) => Place::Limit,
        RoutineCommand::StartBrewing(_) => Place::Start,
        _ => Place::Target,
    }
}

/// Put the commands of steps that go on at once in the step they go on to. Returns where each of
/// the steps that are left came from.
fn fold_preparation(steps: &mut Vec<RoutineStep>) -> Vec<usize> {
    let mut origins: Vec<usize> = (0..steps.len()).collect();
    let mut index = 0;
    while index + 1 < steps.len() {
        let next = RoutineStepExitType::JumpToStep(index as u32 + 1);
        let goes_on = matches!(
            steps[index].exits.as_slice(),
            [RoutineExit { condition: RoutineExitCondition::Always, then, .. }]
                if *then == RoutineStepExitType::NextStep || *then == next
        );
        // Whoever jumps over the preparation doesn't get it.
        let skipped = steps
            .iter()
            .enumerate()
            .any(|(at, step)| at != index && step.exits.iter().any(|exit| exit.then == next));
        if !goes_on || skipped {
            index += 1;
            continue;
        }
        let preparation = steps.remove(index);
        origins.remove(index);
        steps[index].entry_command.splice(0..0, preparation.entry_command);
        for exit in steps.iter_mut().flat_map(|step| &mut step.exits) {
            if let RoutineStepExitType::JumpToStep(to) = &mut exit.then
                && *to as usize > index
            {
                *to -= 1;
            }
        }
    }
    origins
}

/// The target or limit that step `index` leaves as it was. `None` when that depends on which step it
/// comes from, or when it is a ramp, which may be anywhere by then.
fn still_holds(steps: &[RoutineStep], index: usize, wanted: Place) -> Option<RoutineCommand> {
    let mut before = steps[..index].iter().enumerate().filter(|(at, step)| {
        step.exits.iter().any(|exit| match exit.then {
            RoutineStepExitType::NextStep => at + 1 == index,
            RoutineStepExitType::JumpToStep(to) => to as usize == index,
            RoutineStepExitType::Finished => false,
        })
    });
    let command = |step: &RoutineStep| step.entry_command.iter().find(|c| place(c) == wanted).cloned();
    let holds = command(before.next()?.1)?;
    let steady = wanted == Place::Limit
        || matches!(
            holds,
            RoutineCommand::SetGroupPressure(..)
                | RoutineCommand::SetGroupFlowRate(..)
                | RoutineCommand::SetGroupFixedDutyCycle(..)
        );
    (steady && before.all(|(_, step)| command(step).as_ref() == Some(&holds))).then_some(holds)
}

fn only_stops(step: &RoutineStep) -> bool {
    step.entry_command == [RoutineCommand::StopBrewing(GROUP)]
        && matches!(
            step.exits.as_slice(),
            [RoutineExit { condition: RoutineExitCondition::Always, then: RoutineStepExitType::Finished, .. }]
        )
}

/// *Stop shot at*: the conditions that end the shot from every single step.
fn read_stop(routine: &Routine) -> Until {
    let first = &routine.steps[0];
    let mut stop = Until::default();
    for exit in &first.exits {
        let everywhere = exit.then == RoutineStepExitType::Finished
            && routine.steps.iter().all(|step| step.exits.contains(exit));
        if !everywhere {
            continue;
        }
        match exit.condition {
            RoutineExitCondition::AfterDurationRelativeToStart(value) => {
                stop.seconds = stop.seconds.or(read_number(&value))
            }
            RoutineExitCondition::StateConditionMet(
                StateCondition::InputVolumeAboveRelativeToStart(GROUP, value)
                | StateCondition::InputVolumeAboveWithoutScale(GROUP, value),
            ) => stop.millilitres = stop.millilitres.or(read_number(&value)),
            // A weight that only ends the last step looks the same, but doesn't ask for a scale.
            RoutineExitCondition::StateConditionMet(StateCondition::OutputWeightAbove(GROUP, value))
                if !routine.prerequisites.is_empty() =>
            {
                stop.grams = stop.grams.or(read_number(&value))
            }
            _ => {}
        }
    }
    stop
}

fn target_command(step: &PlanStep) -> RoutineCommand {
    let at = |stored| ParameterValue::Static(step.target.engine_value(stored));
    let Some(ramp) = step.ramp else {
        let value = at(step.value);
        return match step.target {
            Target::Pressure => RoutineCommand::SetGroupPressure(GROUP, value),
            Target::Flow => RoutineCommand::SetGroupFlowRate(GROUP, value),
            Target::Duty => RoutineCommand::SetGroupFixedDutyCycle(GROUP, value),
        };
    };
    let end = ramp.to;
    let seconds = match ramp.over {
        Over::Seconds(seconds) => seconds,
        Over::Millilitres(millilitres) => {
            return RoutineCommand::RampGroupTargetOverVolume(
                GROUP,
                step.target.mode(),
                at(step.value),
                at(end),
                number(millilitres),
            )
        }
    };
    let origin = if step.carries_on {
        TransitionOrigin::CurrentTarget
    } else {
        TransitionOrigin::Value(at(step.value))
    };
    match step.target {
        Target::Pressure => {
            RoutineCommand::SetGroupPressureWithTransition(GROUP, at(end), number(seconds), origin)
        }
        Target::Flow => {
            RoutineCommand::SetGroupFlowRateWithTransition(GROUP, at(end), number(seconds), origin)
        }
        Target::Duty => {
            RoutineCommand::SetGroupFixedDutyCycleWithTransition(GROUP, at(end), number(seconds), origin)
        }
    }
}

/// A pressure is limited in flow, and anything else in pressure.
fn limit_command(step: &PlanStep) -> RoutineCommand {
    let Some(limit) = step.limit else { return RoutineCommand::ClearGroupLimit(GROUP) };
    let limit = tenths(limit);
    match step.target {
        Target::Pressure => RoutineCommand::SetGroupFlowRateLimit(GROUP, limit),
        Target::Flow | Target::Duty => RoutineCommand::SetGroupPressureLimit(GROUP, limit),
    }
}

fn read_commands(commands: &[RoutineCommand], first: bool) -> Option<PlanStep> {
    let (target, limit) = match (commands, first) {
        ([target, limit, RoutineCommand::StartBrewing(GROUP)], true) => (target, limit),
        ([target, limit], false) => (target, limit),
        _ => return None,
    };

    let plain = |target: Target, value: &ParameterValue| {
        Some(PlanStep::holding(target, target.stored_value(fixed(value)?)?))
    };
    let ramp = |target: Target, end: &ParameterValue, seconds: &ParameterValue, origin: &TransitionOrigin| {
        let to = target.stored_value(fixed(end)?)?;
        let mut step = match origin {
            TransitionOrigin::Value(start) => plain(target, start)?,
            TransitionOrigin::CurrentTarget => {
                PlanStep { carries_on: true, ..PlanStep::holding(target, to) }
            }
            TransitionOrigin::CurrentValue => return None,
        };
        step.ramp = Some(Ramp { to, over: Over::Seconds(read_number(seconds)?) });
        Some(step)
    };
    let mut step = match target {
        RoutineCommand::SetGroupPressure(GROUP, value) => plain(Target::Pressure, value),
        RoutineCommand::SetGroupFlowRate(GROUP, value) => plain(Target::Flow, value),
        RoutineCommand::SetGroupFixedDutyCycle(GROUP, value) => plain(Target::Duty, value),
        RoutineCommand::SetGroupPressureWithTransition(GROUP, end, seconds, origin) => {
            ramp(Target::Pressure, end, seconds, origin)
        }
        RoutineCommand::SetGroupFlowRateWithTransition(GROUP, end, seconds, origin) => {
            ramp(Target::Flow, end, seconds, origin)
        }
        RoutineCommand::SetGroupFixedDutyCycleWithTransition(GROUP, end, seconds, origin) => {
            ramp(Target::Duty, end, seconds, origin)
        }
        RoutineCommand::RampGroupTargetOverVolume(GROUP, mode, start, end, over) => {
            let target = [Target::Pressure, Target::Flow, Target::Duty]
                .into_iter()
                .find(|target| target.mode() == *mode)?;
            let mut step = plain(target, start)?;
            let to = target.stored_value(fixed(end)?)?;
            step.ramp = Some(Ramp { to, over: Over::Millilitres(read_number(over)?) });
            Some(step)
        }
        _ => None,
    }?;

    step.limit = match (limit, step.target) {
        (RoutineCommand::ClearGroupLimit(GROUP), _) => None,
        (RoutineCommand::SetGroupFlowRateLimit(GROUP, value), Target::Pressure)
        | (RoutineCommand::SetGroupPressureLimit(GROUP, value), Target::Flow | Target::Duty) => {
            Some(read_tenths(value)?)
        }
        _ => return None,
    };
    Some(step)
}

/// The exits that end a shot, for each of its steps. The ml next to a weight only count without a
/// scale.
fn stop_exits(
    grams: Option<ParameterValue>,
    millilitres: Option<ParameterValue>,
    seconds: Option<ParameterValue>,
    then: RoutineStepExitType,
) -> Vec<RoutineExit> {
    let weight = grams.map(|grams| StateCondition::OutputWeightAbove(GROUP, grams));
    let volume = millilitres.map(|millilitres| match grams {
        Some(_) => StateCondition::InputVolumeAboveWithoutScale(GROUP, millilitres),
        None => StateCondition::InputVolumeAboveRelativeToStart(GROUP, millilitres),
    });
    let amounts = weight.into_iter().chain(volume).map(RoutineExitCondition::StateConditionMet);
    let time = seconds.map(RoutineExitCondition::AfterDurationRelativeToStart);
    amounts.chain(time).map(|condition| RoutineExit::new(condition, then)).collect()
}

/// Counted from where the step starts, like the ramp itself.
fn ramp_done(over: Over) -> RoutineExitCondition {
    match over {
        Over::Seconds(seconds) => RoutineExitCondition::After(number(seconds)),
        Over::Millilitres(millilitres) => RoutineExitCondition::StateConditionMet(
            StateCondition::InputVolumeAboveInStep(GROUP, number(millilitres)),
        ),
    }
}

fn flow_condition(when: When) -> StateCondition {
    match when {
        When::Above(flow) => StateCondition::GroupInputFlowRateAbove(GROUP, tenths(flow)),
        When::Below(flow) => StateCondition::GroupInputFlowRateBelow(GROUP, tenths(flow)),
        When::FallsBelow(flow) => StateCondition::GroupInputFlowRateFallsBelow(GROUP, tenths(flow)),
    }
}

fn pressure_condition(when: When) -> StateCondition {
    match when {
        When::Above(pressure) => StateCondition::GroupPressureAbove(GROUP, tenths(pressure)),
        When::Below(pressure) => StateCondition::GroupPressureBelow(GROUP, tenths(pressure)),
        When::FallsBelow(pressure) => StateCondition::GroupPressureFallsBelow(GROUP, tenths(pressure)),
    }
}

fn weight_above(grams: u16) -> RoutineExitCondition {
    RoutineExitCondition::StateConditionMet(StateCondition::OutputWeightAbove(GROUP, number(grams)))
}

const fn number(value: u16) -> ParameterValue {
    ParameterValue::Static(value as f32)
}

const fn tenths(value: u16) -> ParameterValue {
    ParameterValue::Static(value as f32 / 10.0)
}

fn fixed(value: &ParameterValue) -> Option<f32> {
    match value {
        ParameterValue::Static(value) => Some(*value),
        _ => None,
    }
}

fn read_number(value: &ParameterValue) -> Option<u16> {
    whole(fixed(value)?)
}

fn read_tenths(value: &ParameterValue) -> Option<u16> {
    whole(fixed(value)? * 10.0)
}

/// The value as a whole number, if it is one give or take rounding.
fn whole(value: f32) -> Option<u16> {
    if !(0.0..=999.0).contains(&value) {
        return None;
    }
    let rounded = (value + 0.5) as u16;
    let off = value - rounded as f32;
    (-0.01..=0.01).contains(&off).then_some(rounded)
}

/// The name a button's shot gets when it had none.
pub fn button_shot_name(button: usize) -> String {
    alloc::format!("Button {}", button + 1)
}

#[cfg(test)]
mod tests {
    extern crate std;

    use super::*;

    pub(crate) fn step(target: Target, value: u16) -> PlanStep {
        PlanStep::holding(target, value)
    }

    fn until(seconds: Option<u16>, millilitres: Option<u16>, grams: Option<u16>) -> Until {
        Until { seconds, millilitres, grams }
    }

    pub(crate) fn plan(stop: Until, steps: &[PlanStep]) -> ShotPlan {
        ShotPlan { stop, tares: false, steps: heapless::Vec::from_slice(steps).unwrap() }
    }

    fn round_trip(plan: &ShotPlan) {
        // Through the stored bytes, because that is how a shot reaches the web page and returns.
        let bytes = postcard::to_allocvec(&plan.to_routine("Shot")).unwrap();
        assert!(bytes.len() <= variegated_controller_types::ROUTINE_MAX_ENCODED_LEN);
        let routine: Routine = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(ShotPlan::from_routine(&routine).as_ref(), Some(plan));
    }

    #[test]
    fn the_defaults_survive() {
        for button in 0..4 {
            round_trip(&ShotPlan::default_for(button));
        }
        assert_eq!(ShotPlan::default_for(3).stop.millilitres, Some(110));
    }

    #[test]
    fn steps_programs_and_every_stop_survive() {
        let mut preinfuse = step(Target::Flow, 20);
        preinfuse.limit = Some(30);
        preinfuse.until = until(Some(10), None, None);
        let mut hold = step(Target::Pressure, 90);
        hold.limit = Some(40);
        hold.until = until(Some(20), Some(30), Some(25));
        let mut over_time = step(Target::Pressure, 90);
        over_time.ramp = Some(Ramp { to: 60, over: Over::Seconds(15) });
        over_time.until = until(Some(20), Some(50), None);
        let mut over_volume = step(Target::Duty, 80);
        over_volume.ramp = Some(Ramp { to: 30, over: Over::Millilitres(25) });
        let mut measured = step(Target::Pressure, 30);
        measured.flow = Some(When::Below(10));
        measured.pressure = Some(When::Above(105));
        let mut ramp_until = over_time;
        ramp_until.until = Until::default();
        ramp_until.pressure = Some(When::FallsBelow(70));
        // Goes on by itself.
        let to_the_end = PlanStep { ramp: Some(Ramp { to: 60, over: Over::Seconds(15) }), ..hold };
        let to_the_end = PlanStep { until: Until::default(), ..to_the_end };
        for stop in [
            until(None, None, None),
            until(None, Some(80), None),
            until(None, Some(80), Some(36)),
            until(Some(40), Some(80), Some(36)),
            until(None, None, Some(36)),
        ] {
            round_trip(&plan(stop, &[preinfuse, hold, over_time, over_volume, to_the_end]));
            round_trip(&plan(stop, &[over_volume, to_the_end, over_time, hold, preinfuse]));
            round_trip(&plan(stop, &[preinfuse, hold, over_time]));
            round_trip(&plan(stop, &[measured, ramp_until, preinfuse]));
            round_trip(&plan(stop, &[hold, ramp_until, measured]));
            round_trip(&plan(stop, &[hold, ramp_until]));
        }
    }

    /// Ends on the last step alone work like a stop of the whole shot, and may come back as one.
    #[test]
    fn ends_on_the_last_step_alone_can_be_opened_again() {
        let mut last = step(Target::Pressure, 90);
        last.until = until(None, Some(30), Some(25));
        let mut first = step(Target::Pressure, 30);
        first.until = until(Some(5), None, None);
        for steps in [&[last][..], &[first, last][..]] {
            let routine = plan(Until::default(), steps).to_routine("x");
            let read = ShotPlan::from_routine(&routine).unwrap();
            assert!(same_shot(&read.to_routine("x"), &routine));
        }
    }

    #[test]
    fn eight_full_steps_still_fit_in_storage() {
        let mut steps = std::vec::Vec::new();
        for index in 0..8u16 {
            let mut one = step(Target::Pressure, 90);
            one.ramp = Some(Ramp { to: 60, over: Over::Seconds(90) });
            one.limit = Some(40);
            one.until = until(Some(100), Some(20 + index), Some(10 + index));
            one.flow = Some(When::Below(10));
            one.pressure = Some(When::Above(95));
            steps.push(one);
        }
        round_trip(&plan(until(Some(119), Some(90), Some(80)), &steps));
    }

    #[test]
    fn a_later_amount_ends_the_steps_before_it() {
        let first = PlanStep { until: until(Some(10), None, None), ..step(Target::Pressure, 30) };
        let second = PlanStep { until: until(None, Some(30), None), ..step(Target::Pressure, 60) };
        let third = step(Target::Pressure, 90);
        let plan = plan(until(None, Some(80), None), &[first, second, third]);
        assert_eq!(plan.millilitres_of(0), Some((30, true)));
        assert_eq!(plan.millilitres_of(1), Some((30, false)));
        assert_eq!(plan.millilitres_of(2), None);

        let exits = &plan.to_routine("x").steps[0].exits;
        let thirty = StateCondition::InputVolumeAboveRelativeToStart(0, ParameterValue::Static(30.0));
        assert!(exits.contains(&RoutineExit::new(
            RoutineExitCondition::StateConditionMet(thirty),
            RoutineStepExitType::JumpToStep(2)
        )));
    }

    fn exits_of(plan: &ShotPlan, index: usize) -> std::vec::Vec<(RoutineExitCondition, RoutineStepExitType)> {
        plan.to_routine("x").steps[index].exits.iter().map(|exit| (exit.condition, exit.then)).collect()
    }

    /// How far a ramp goes and when to go on are two things.
    #[test]
    fn a_program_goes_on_after_its_ramp_unless_told_when() {
        let total = |ml| {
            RoutineExitCondition::StateConditionMet(StateCondition::InputVolumeAboveRelativeToStart(
                0,
                number(ml),
            ))
        };
        let first = PlanStep { until: until(Some(10), None, None), ..step(Target::Pressure, 30) };
        let ramp = Some(Ramp { to: 40, over: Over::Millilitres(40) });
        let mut program = PlanStep { ramp, ..step(Target::Pressure, 90) };
        let last = step(Target::Pressure, 40);

        let by_itself = plan(until(None, Some(80), None), &[first, program, last]);
        // What it ramps over says nothing about the total, so it can't end the step before it.
        assert_eq!(by_itself.millilitres_of(0), None);
        assert_eq!(exits_of(&by_itself, 1), [
            (total(80), RoutineStepExitType::Finished),
            (ramp_done(Over::Millilitres(40)), RoutineStepExitType::NextStep),
        ]);
        round_trip(&by_itself);

        program.until = until(None, Some(70), None);
        let told = plan(until(None, Some(80), None), &[first, program, last]);
        assert_eq!(told.millilitres_of(0), Some((70, true)));
        assert_eq!(exits_of(&told, 1), [
            (total(80), RoutineStepExitType::Finished),
            (total(70), RoutineStepExitType::NextStep),
        ]);
        round_trip(&told);

        // The last one stays where it got to.
        program.until = Until::default();
        let holds = plan(until(None, Some(80), None), &[first, program]);
        assert_eq!(exits_of(&holds, 1), [(total(80), RoutineStepExitType::Finished)]);
        round_trip(&holds);
    }

    #[test]
    fn the_volume_beside_a_weight_waits_for_a_missing_scale() {
        let routine = plan(until(None, Some(80), Some(36)), &[step(Target::Pressure, 90)]).to_routine("x");
        let conditions: std::vec::Vec<_> = routine.steps[0].exits.iter().map(|exit| exit.condition).collect();
        assert!(conditions.contains(&RoutineExitCondition::StateConditionMet(
            StateCondition::InputVolumeAboveWithoutScale(0, ParameterValue::Static(80.0))
        )));
        assert_eq!(routine.prerequisites.len(), 1);
    }

    #[test]
    fn what_misses_an_end_is_found() {
        let open = step(Target::Pressure, 30);
        let weight = PlanStep { until: until(None, None, Some(20)), ..open };
        let timed = PlanStep { until: until(Some(5), None, None), ..open };
        let program = PlanStep { ramp: Some(Ramp { to: 60, over: Over::Seconds(9) }), ..open };
        assert!(plan(Until::default(), &[open, timed]).needs_an_end(0));
        assert!(!plan(Until::default(), &[timed, open]).needs_an_end(1));
        assert!(plan(Until::default(), &[weight, open]).needs_an_end(0));
        // A program goes on by itself, but not on a weight that may never come.
        assert!(!plan(Until::default(), &[program, open]).needs_an_end(0));
        let weighed = PlanStep { until: weight.until, ..program };
        assert!(plan(Until::default(), &[weighed, open]).needs_an_end(0));
        // A flow or pressure is measured without a scale.
        let measured = PlanStep { flow: Some(When::Below(10)), ..weight };
        assert!(!plan(Until::default(), &[measured, open]).needs_an_end(0));
        // A later step's ml ends it too.
        let volume = PlanStep { until: until(None, Some(30), None), ..open };
        assert!(!plan(Until::default(), &[open, volume]).needs_an_end(0));
    }

    /// A web shot of the common shape: its own stop step, descriptions, no limit.
    #[test]
    fn a_simple_web_shot_can_be_opened() {
        let mut routine = plan(until(None, None, Some(36)), &[step(Target::Pressure, 90)]).to_routine("Web");
        routine.finally.clear();
        routine.steps[0].description = Some("Brew".into());
        routine.steps[0].entry_command = vec![
            RoutineCommand::StartBrewing(0),
            RoutineCommand::SetGroupPressure(0, ParameterValue::Static(9.0)),
        ];
        routine.steps[0].exits[0].then = RoutineStepExitType::NextStep;
        routine.steps.push(RoutineStep {
            entry_command: vec![RoutineCommand::StopBrewing(0)],
            exits: vec![RoutineExit::new(RoutineExitCondition::Always, RoutineStepExitType::Finished)],
            description: None,
        });
        let plan = ShotPlan::from_routine(&routine).unwrap();
        assert_eq!(plan.stop.grams, Some(36));
        assert_eq!(plan.steps[0].value, 90);
    }

    #[test]
    fn anything_more_is_left_alone() {
        let base = ShotPlan::default_for(0).to_routine("x");
        let ending_at = |condition| {
            let mut other = base.clone();
            let condition = RoutineExitCondition::StateConditionMet(condition);
            other.steps[0].exits.push(RoutineExit::new(condition, RoutineStepExitType::Finished));
            ShotPlan::from_routine(&other)
        };
        let three = ParameterValue::Static(3.0);
        assert_eq!(ending_at(StateCondition::BoilerPressureAbove(0, three)), None);
        for (condition, when) in [
            (StateCondition::GroupPressureAbove(0, three), When::Above(30)),
            (StateCondition::GroupPressureBelow(0, three), When::Below(30)),
            (StateCondition::GroupPressureFallsBelow(0, three), When::FallsBelow(30)),
        ] {
            assert_eq!(ending_at(condition).unwrap().steps[0].pressure, Some(when));
        }
        // Off closes the group, and 0% doesn't.
        let mut off = base.clone();
        off.steps[0].entry_command[0] = RoutineCommand::SetGroupOff(0);
        assert_eq!(ShotPlan::from_routine(&off), None);

        // Two of the same, or an end of the whole shot in the first of two steps.
        let two = plan(Until::default(), &[
            PlanStep { flow: Some(When::Above(30)), ..step(Target::Pressure, 30) },
            step(Target::Pressure, 90),
        ]);
        let mut twice = two.to_routine("x");
        let again = StateCondition::GroupInputFlowRateAbove(0, ParameterValue::Static(4.0));
        let again = RoutineExitCondition::StateConditionMet(again);
        twice.steps[0].exits.push(RoutineExit::new(again, RoutineStepExitType::NextStep));
        assert_eq!(ShotPlan::from_routine(&twice), None);
        let mut too_much = two.to_routine("x");
        too_much.steps[0].exits.push(RoutineExit::new(again, RoutineStepExitType::Finished));
        assert_eq!(ShotPlan::from_routine(&too_much), None);

        let mut too_fine = base.clone();
        too_fine.steps[0].entry_command[0] =
            RoutineCommand::SetGroupPressure(0, ParameterValue::Static(9.05));
        assert_eq!(ShotPlan::from_routine(&too_fine), None);

        let mut parameterised = base;
        parameterised.steps[0].entry_command[0] =
            RoutineCommand::SetGroupPressure(0, ParameterValue::Parameter(0));
        assert_eq!(ShotPlan::from_routine(&parameterised), None);
    }

    fn web_step(entry_command: &[RoutineCommand], exits: &[RoutineExit]) -> RoutineStep {
        RoutineStep { entry_command: entry_command.to_vec(), exits: exits.to_vec(), description: None }
    }

    fn web_shot(steps: &[RoutineStep]) -> Routine {
        let mut routine = ShotPlan::default_for(0).to_routine("Web");
        routine.finally.clear();
        routine.steps = steps.to_vec();
        routine
    }

    const START: RoutineCommand = RoutineCommand::StartBrewing(0);

    fn pressure(bar: f32) -> RoutineCommand {
        RoutineCommand::SetGroupPressure(0, ParameterValue::Static(bar))
    }

    fn after(seconds: u16) -> RoutineExit {
        RoutineExit::new(RoutineExitCondition::After(number(seconds)), RoutineStepExitType::NextStep)
    }

    fn at_weight(grams: u16) -> RoutineExit {
        RoutineExit::new(weight_above(grams), RoutineStepExitType::Finished)
    }

    /// The shot most people build: fill, then brew to a weight. Only the last step looks at it.
    #[test]
    fn a_weight_in_the_last_step_alone_can_be_opened() {
        let mut routine =
            web_shot(&[web_step(&[pressure(3.0), START], &[after(10)]), web_step(&[pressure(9.0)], &[at_weight(36)])]);
        for prerequisites in [vec![], vec![WEIGHT]] {
            routine.prerequisites = prerequisites;
            let plan = ShotPlan::from_routine(&routine).unwrap();
            assert_eq!((plan.stop, plan.steps[1].until.grams), (Until::default(), Some(36)));
            // So the first step runs its ten seconds whatever the scale says, and shows no `=36g`.
            assert!(plan.steps[0].ignores_later);
            assert_eq!(plan.grams_of(0), None);
            assert_eq!(plan.to_routine("x").prerequisites, [WEIGHT]);
            round_trip(&plan);
        }
    }

    /// A limit that isn't repeated still holds.
    #[test]
    fn a_missing_limit_or_target_is_the_one_before() {
        let limit = RoutineCommand::SetGroupFlowRateLimit(0, ParameterValue::Static(2.5));
        let steps = [
            web_step(&[limit, START, pressure(3.0)], &[after(10)]),
            web_step(&[pressure(9.0)], &[after(20)]),
            web_step(&[], &[at_weight(36)]),
        ];
        let plan = ShotPlan::from_routine(&web_shot(&steps)).unwrap();
        assert_eq!(plan.steps.iter().map(|step| (step.value, step.limit)).collect::<Vec<_>>(), [
            (30, Some(25)),
            (90, Some(25)),
            (90, Some(25)),
        ]);
        // On a flow target a limit on flow is something else than this can show.
        let mut mixed = web_shot(&steps);
        mixed.steps[1].entry_command[0] = RoutineCommand::SetGroupFlowRate(0, ParameterValue::Static(2.0));
        assert_eq!(ShotPlan::from_routine(&mixed), None);
        // Nor where a jump makes it depend on the way there.
        let mut jumping = web_shot(&steps);
        jumping.steps[1].entry_command.push(RoutineCommand::ClearGroupLimit(0));
        assert!(ShotPlan::from_routine(&jumping).is_some());
        let over = StateCondition::InputVolumeAboveRelativeToStart(0, number(30));
        let over = RoutineExitCondition::StateConditionMet(over);
        jumping.steps[0].exits.push(RoutineExit::new(over, RoutineStepExitType::JumpToStep(2)));
        jumping.steps[1].exits.push(RoutineExit::new(over, RoutineStepExitType::NextStep));
        assert_eq!(ShotPlan::from_routine(&jumping), None);
    }

    /// The shape the machine's own volumetric shot has.
    #[test]
    fn preparation_in_steps_of_its_own_is_folded_in() {
        let at_once = RoutineExit::new(RoutineExitCondition::Always, RoutineStepExitType::NextStep);
        let stop = RoutineCommand::StopBrewing(0);
        let finish = RoutineExit::new(RoutineExitCondition::Always, RoutineStepExitType::Finished);
        let volume = StateCondition::InputVolumeAboveRelativeToStart(0, number(40));
        let volume = RoutineExitCondition::StateConditionMet(volume);
        let routine = web_shot(&[
            web_step(&[RoutineCommand::TareGroupScale(0)], &[at_once.clone()]),
            web_step(&[RoutineCommand::SetGroupFullOn(0)], &[at_once.clone()]),
            web_step(&[START], &[at_once]),
            web_step(&[], &[RoutineExit::new(volume, RoutineStepExitType::JumpToStep(4))]),
            web_step(&[stop], &[finish]),
        ]);
        let (plan, origins) = ShotPlan::read(&routine).unwrap();
        assert_eq!((plan.steps[0].target, plan.steps[0].value), (Target::Duty, 100));
        assert_eq!((plan.stop.millilitres, plan.tares, origins), (Some(40), true, vec![3]));
        round_trip(&plan);
    }

    #[test]
    fn a_ramp_can_carry_on_from_the_step_before() {
        let to = |bar| {
            let bar = ParameterValue::Static(bar);
            RoutineCommand::SetGroupPressureWithTransition(0, bar, number(15), TransitionOrigin::CurrentTarget)
        };
        let routine = web_shot(&[
            web_step(&[to(9.0), START], &[after(20)]),
            web_step(&[to(4.0)], &[at_weight(36)]),
        ]);
        let mut plan = ShotPlan::from_routine(&routine).unwrap();
        // The first one starts at whatever pressure there is.
        assert_eq!((plan.start_of(0), plan.start_of(1)), (None, Some(90)));
        round_trip(&plan);
        plan.steps[0].ramp = Some(Ramp { to: 80, over: Over::Seconds(15) });
        plan.settle();
        assert_eq!((plan.start_of(1), plan.steps[1].value), (Some(80), 80));
        // Over ml it needs a number to start from.
        plan.steps[1].ramp = Some(Ramp { to: 40, over: Over::Millilitres(15) });
        plan.settle();
        assert_eq!((plan.steps[1].carries_on, plan.steps[1].value), (false, 80));
    }
}
