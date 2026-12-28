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
//! - What a step ramps over is its own: it counts from where the step starts, and concerns no
//!   other step. When to go on is something else, and works as for any step. Without that it goes on
//!   when the ramp is done.
//! - A flow or pressure to go on at is the step's own too. "Below" counts once the value has been
//!   above it in that step, or a step would end before its pump got going.
//! - The ml next to a weight stop only counts when the shot has no scale.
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

/// A flow or pressure at which a step goes on, in tenths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum When {
    Above(u16),
    /// Only once it has been above it in the same step.
    Below(u16),
}

impl When {
    pub const fn value(self) -> u16 {
        match self {
            When::Above(value) | When::Below(value) => value,
        }
    }

    /// How the display writes it.
    pub const fn sign(self) -> char {
        match self {
            When::Above(_) => '>',
            When::Below(_) => '<',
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
}

impl PlanStep {
    /// A step that holds `value` until the shot stops.
    pub const fn holding(target: Target, value: u16) -> Self {
        let until = Until { seconds: None, millilitres: None, grams: None };
        Self { target, value, ramp: None, limit: None, until, flow: None, pressure: None }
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
        Self { stop: Until { millilitres: Some(millilitres), ..Until::default() }, steps }
    }

    /// The step whose ml (or weight) ends step `index`: its own, or that of the first later step
    /// that has one.
    fn inherited(&self, index: usize, amount: impl Fn(&Until) -> Option<u16>) -> Option<(usize, u16)> {
        self.steps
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

    /// Whether step `index` still misses an end.
    ///
    /// Only the last step may run until the shot stops. One with a ramp goes on when that is done. And
    /// a weight alone is not enough, because without a scale it is never reached.
    pub fn needs_an_end(&self, index: usize) -> bool {
        let Some(step) = self.steps.get(index) else { return false };
        let last = index + 1 == self.steps.len();
        if step.is_open_ended() && (last || step.ramp.is_some()) {
            return false;
        }
        let measured = step.flow.is_some() || step.pressure.is_some();
        !measured && step.until.seconds.is_none() && self.millilitres_of(index).is_none()
    }

    /// Write the plan out as a routine the shot engine runs.
    pub fn to_routine(&self, name: &str) -> Routine {
        let steps = (0..self.steps.len()).map(|index| self.routine_step(index)).collect();
        // A weight stop says so up front, which is what makes the panel ask "start anyway?"
        // without a scale. A weight inside a step doesn't: such a step always has another end.
        let prerequisites = if self.stop.grams.is_some() {
            vec![RoutinePrerequisite { capability: SensorCapability::Weight }]
        } else {
            vec![]
        };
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
        let mut exit = |condition, then| exits.push(RoutineExit::new(condition, then));
        let last = self.steps.len() - 1;
        let step = &self.steps[index];

        // Where the shot goes once the value of step `at` is reached.
        let after = |at: usize| {
            if at == last {
                RoutineStepExitType::Finished
            } else if at == index {
                RoutineStepExitType::NextStep
            } else {
                RoutineStepExitType::JumpToStep(at as u32 + 1)
            }
        };
        if let Some((at, grams)) = self.inherited(index, |until| until.grams) {
            exit(weight_above(grams), after(at));
        }
        if let Some((at, millilitres)) = self.inherited(index, |until| until.millilitres) {
            let total = StateCondition::InputVolumeAboveRelativeToStart(GROUP, number(millilitres));
            exit(RoutineExitCondition::StateConditionMet(total), after(at));
        }
        if let Some(seconds) = step.until.seconds {
            exit(RoutineExitCondition::After(number(seconds)), after(index));
        }
        for condition in [step.flow.map(flow_condition), step.pressure.map(pressure_condition)] {
            if let Some(condition) = condition {
                exit(RoutineExitCondition::StateConditionMet(condition), after(index));
            }
        }
        // The end of the ramp, when nothing else says when to go on. The last one stays where it got
        // to until the shot stops.
        if let Some(ramp) = step.ramp
            && step.is_open_ended()
            && index != last
        {
            exit(ramp_done(ramp.over), after(index));
        }
        exits
    }

    /// Read a routine back, or `None` when it does something this model cannot show.
    pub fn from_routine(routine: &Routine) -> Option<Self> {
        let routine = normalised(routine)?;
        if routine.steps.is_empty() || routine.steps.len() > MAX_STEPS {
            return None;
        }
        let last = routine.steps.len() - 1;
        let mut plan = ShotPlan::default();
        for (index, step) in routine.steps.iter().enumerate() {
            plan.steps.push(read_commands(&step.entry_command, index == 0)?).ok()?;
        }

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
                        StateCondition::GroupInputFlowRateFallsBelow(GROUP, value) => {
                            step.flow = Some(When::Below(read_tenths(&value)?))
                        }
                        StateCondition::GroupPressureAbove(GROUP, value) => {
                            step.pressure = Some(When::Above(read_tenths(&value)?))
                        }
                        StateCondition::GroupPressureFallsBelow(GROUP, value) => {
                            step.pressure = Some(When::Below(read_tenths(&value)?))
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
        }

        // The proof. Whatever was missed or misread above makes the plan write a different
        // routine than the one that came in, and then it is not this model's to touch.
        same_shot(&plan.to_routine(&routine.name), &routine).then_some(plan)
    }
}

/// `true` when both run the same shot. The order of exits is left out: apart from which of two is
/// checked first in the same tenth of a second it makes no difference.
fn same_shot(ours: &Routine, theirs: &Routine) -> bool {
    ours.finally == theirs.finally
        && ours.prerequisites == theirs.prerequisites
        && ours.steps.len() == theirs.steps.len()
        && ours.steps.iter().zip(&theirs.steps).all(|(a, b)| {
            a.entry_command == b.entry_command
                && a.exits.len() == b.exits.len()
                && a.exits.iter().all(|exit| b.exits.contains(exit))
                && b.exits.iter().all(|exit| a.exits.contains(exit))
        })
}

/// The routine with the differences taken out that don't change the shot: descriptions, a missing
/// limit command, a separate last step that only stops, and an absent `finally`.
fn normalised(routine: &Routine) -> Option<Routine> {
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

        // [target, limit, start]: put in that order, with "no limit" said out loud on the first
        // step. On a later one a missing limit means the earlier one still holds.
        let starts = step.entry_command.iter().position(|c| *c == RoutineCommand::StartBrewing(GROUP));
        if let Some(at) = starts {
            let start = step.entry_command.remove(at);
            step.entry_command.push(start);
        }
        if index == 0 && step.entry_command.len() == 2 {
            step.entry_command.insert(1, RoutineCommand::ClearGroupLimit(GROUP));
        }
    }
    // The controller stops the brew when a routine ends, with or without being told.
    if routine.finally.is_empty() {
        routine.finally.push(RoutineCommand::StopBrewing(GROUP));
    }
    Some(routine)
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
    let origin = TransitionOrigin::Value(at(step.value));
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
        let TransitionOrigin::Value(start) = origin else { return None };
        let mut step = plain(target, start)?;
        let to = target.stored_value(fixed(end)?)?;
        step.ramp = Some(Ramp { to, over: Over::Seconds(read_number(seconds)?) });
        Some(step)
    };
    let mut step = match target {
        RoutineCommand::SetGroupPressure(GROUP, value) => plain(Target::Pressure, value),
        RoutineCommand::SetGroupFlowRate(GROUP, value) => plain(Target::Flow, value),
        RoutineCommand::SetGroupFixedDutyCycle(GROUP, value) => plain(Target::Duty, value),
        RoutineCommand::SetGroupFullOn(GROUP) => plain(Target::Duty, &ParameterValue::Static(100.0)),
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
        When::Below(flow) => StateCondition::GroupInputFlowRateFallsBelow(GROUP, tenths(flow)),
    }
}

fn pressure_condition(when: When) -> StateCondition {
    match when {
        When::Above(pressure) => StateCondition::GroupPressureAbove(GROUP, tenths(pressure)),
        When::Below(pressure) => StateCondition::GroupPressureFallsBelow(GROUP, tenths(pressure)),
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
        ShotPlan { stop, steps: heapless::Vec::from_slice(steps).unwrap() }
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
        ramp_until.pressure = Some(When::Below(70));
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
        let mut tared = base.clone();
        tared.steps[0].entry_command.insert(0, RoutineCommand::TareGroupScale(0));
        assert_eq!(ShotPlan::from_routine(&tared), None);

        // The plain "below" of the web page may count from the first moment, which this one doesn't.
        let ending_at = |condition| {
            let mut other = base.clone();
            let condition = RoutineExitCondition::StateConditionMet(condition);
            other.steps[0].exits.push(RoutineExit::new(condition, RoutineStepExitType::Finished));
            ShotPlan::from_routine(&other)
        };
        let three = ParameterValue::Static(3.0);
        assert_eq!(ending_at(StateCondition::GroupPressureBelow(0, three)), None);
        assert_eq!(ending_at(StateCondition::BoilerPressureAbove(0, three)), None);
        let shown = ending_at(StateCondition::GroupPressureAbove(0, three)).unwrap();
        assert_eq!(shown.steps[0].pressure, Some(When::Above(30)));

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
}
