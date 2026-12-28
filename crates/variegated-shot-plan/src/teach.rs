//! Teaching a stored shot where to stop.
//!
//! Works on the [`Routine`] and not on a [`crate::ShotPlan`], so that it is the same for a shot from
//! the panel and one from the web page, however elaborate that is. The steps stay as they are. What
//! ends the shot is taken out while it is being taught, and replaced by what was taught.

use alloc::vec::Vec;
use core::ops::Range;
use variegated_controller_types::{
    ParameterValue, Routine, RoutineCommand, RoutineExit, RoutineExitCondition,
    RoutinePrerequisite, RoutineStepExitType, SensorCapability, StateCondition,
};

use crate::{number, stop_exits, Until};

/// The steps that make up the shot itself: from where the brew starts up to where it stops for good.
///
/// Steps before it (taring) and after it (whatever follows the stop) have no part in teaching.
/// `None` when nothing is brewed.
pub fn brewing_steps(routine: &Routine) -> Option<Range<usize>> {
    let does = |index: usize, wanted: fn(&RoutineCommand) -> bool| {
        routine.steps[index].entry_command.iter().any(wanted)
    };
    let starts = |index: &usize| does(*index, |c| matches!(c, RoutineCommand::StartBrewing(_)));
    let count = routine.steps.len();
    let first = (0..count).find(starts)?;
    // The last start, because a shot may pause and go on.
    let last = (0..count).rev().find(starts)?;
    let end = (last + 1..count)
        .find(|index| does(*index, |c| matches!(c, RoutineCommand::StopBrewing(_))))
        .unwrap_or(count);
    Some(first..end)
}

/// The shot without its end, so that it runs until a button.
///
/// Only time, ml, weight and "at once" are taken out. A stop on something else, such as a flow that
/// gets too high, is there to protect the shot and stays. `None` when nothing is brewed.
pub fn for_teaching(routine: &Routine) -> Option<Routine> {
    let brewing = brewing_steps(routine)?;
    let mut routine = routine.clone();
    for index in brewing.clone() {
        routine.steps[index].exits.retain(|exit| !is_stop(exit, index, brewing.end));
    }
    Some(routine)
}

/// The shot with `stop` as its only end, checked in every one of its steps.
pub fn with_stop(routine: &Routine, stop: Until) -> Option<Routine> {
    let brewing = brewing_steps(routine)?;
    let mut taught = for_teaching(routine)?;

    // The weight of a web shot may be a parameter, which is asked for when it is run there. Then
    // it is that parameter's usual value which was taught.
    let mut main = |amount: Option<u16>, of: fn(&StateCondition) -> Option<ParameterValue>| {
        let amount = amount?;
        let before = brewing.clone().find_map(|index| {
            let stops = routine.steps[index].exits.iter().filter(|e| is_stop(e, index, brewing.end));
            stops.filter_map(|exit| match &exit.condition {
                RoutineExitCondition::StateConditionMet(condition) => of(condition),
                _ => None,
            }).next()
        });
        if let Some(value @ ParameterValue::Parameter(wanted)) = before
            && let Some(parameter) = taught.parameters.iter_mut().find(|p| p.index == wanted)
        {
            parameter.default = amount as f32;
            return Some(value);
        }
        Some(number(amount))
    };
    let grams = main(stop.grams, |condition| match condition {
        StateCondition::OutputWeightAbove(_, value) => Some(*value),
        _ => None,
    });
    let millilitres = if grams.is_some() {
        stop.millilitres.map(number)
    } else {
        main(stop.millilitres, |condition| match condition {
            StateCondition::InputVolumeAboveRelativeToStart(_, value) => Some(*value),
            _ => None,
        })
    };

    let then = if brewing.end < taught.steps.len() {
        RoutineStepExitType::JumpToStep(brewing.end as u32)
    } else {
        RoutineStepExitType::Finished
    };
    let exits: Vec<_> = stop_exits(grams, millilitres, stop.seconds.map(number), then);
    for index in brewing {
        // In front, so that the shot stops even in the moment a step ends.
        taught.steps[index].exits.splice(0..0, exits.iter().cloned());
    }

    taught.prerequisites.retain(|needed| needed.capability != SensorCapability::Weight);
    if stop.grams.is_some() {
        taught.prerequisites.push(RoutinePrerequisite { capability: SensorCapability::Weight });
    }
    Some(taught)
}

/// Where a plan stops, for showing: a shot from the web page mostly says so in its last step alone.
pub fn stop_shown(plan: &crate::ShotPlan, routine: &Routine) -> Until {
    if plan.stop.is_never() { stop_of(routine) } else { plan.stop }
}

/// Where the whole shot stops, as far as that is a time, ml or weight since its start. Also for a
/// shot the panel can't show the rest of.
///
/// A parameter counts with its usual value. One that is calculated from others is left out, and so
/// is a step's own time: that says nothing about how long the shot takes.
pub fn stop_of(routine: &Routine) -> Until {
    let mut stop = Until::default();
    let Some(brewing) = brewing_steps(routine) else { return stop };
    let value = |value: &ParameterValue| {
        let value = match value {
            ParameterValue::Static(value) => *value,
            ParameterValue::Parameter(wanted) => {
                routine.parameters.iter().find(|p| p.index == *wanted)?.default
            }
            ParameterValue::DerivedParameter(_) => return None,
        };
        Some((value + 0.5) as u16)
    };
    // The last step first: that is where a shot normally ends.
    for index in brewing.clone().rev() {
        for exit in routine.steps[index].exits.iter().filter(|e| is_stop(e, index, brewing.end)) {
            match &exit.condition {
                RoutineExitCondition::AfterDurationRelativeToStart(seconds) => {
                    stop.seconds = stop.seconds.or(value(seconds))
                }
                RoutineExitCondition::StateConditionMet(StateCondition::OutputWeightAbove(_, grams)) => {
                    stop.grams = stop.grams.or(value(grams))
                }
                RoutineExitCondition::StateConditionMet(
                    StateCondition::InputVolumeAboveRelativeToStart(_, millilitres)
                    | StateCondition::InputVolumeAboveWithoutScale(_, millilitres),
                ) => stop.millilitres = stop.millilitres.or(value(millilitres)),
                _ => {}
            }
        }
    }
    stop
}

/// Whether `exit` of step `index` is one that teaching replaces.
fn is_stop(exit: &RoutineExit, index: usize, end: usize) -> bool {
    let leaves = match exit.then {
        RoutineStepExitType::NextStep => index + 1 >= end,
        RoutineStepExitType::JumpToStep(to) => to as usize >= end,
        RoutineStepExitType::Finished => true,
    };
    leaves
        && matches!(
            exit.condition,
            RoutineExitCondition::Always
                | RoutineExitCondition::After(_)
                | RoutineExitCondition::AfterDurationRelativeToStart(_)
                | RoutineExitCondition::StateConditionMet(
                    StateCondition::OutputWeightAbove(..)
                        | StateCondition::InputVolumeAboveRelativeToStart(..)
                        | StateCondition::InputVolumeAboveWithoutScale(..)
                        | StateCondition::InputVolumeAboveInStep(..)
                )
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Over, PlanStep, Ramp, ShotPlan, Target};
    use alloc::string::ToString;
    use alloc::vec;
    use variegated_controller_types::{RoutineParameter, RoutineStep};

    const TAUGHT: Until = Until { seconds: None, millilitres: Some(82), grams: Some(38) };

    fn when(condition: StateCondition, then: RoutineStepExitType) -> RoutineExit {
        RoutineExit::new(RoutineExitCondition::StateConditionMet(condition), then)
    }

    fn step(entry_command: Vec<RoutineCommand>, exits: Vec<RoutineExit>) -> RoutineStep {
        RoutineStep { entry_command, exits, description: None }
    }

    /// More than the panel can show: tares first, weighs against a parameter, protects itself
    /// against channelling, and has a step of its own to stop in.
    fn web_shot() -> Routine {
        let weight = StateCondition::OutputWeightAbove(0, ParameterValue::Parameter(1));
        let channelling = StateCondition::GroupInputFlowRateAbove(0, number(8));
        let mut routine = ShotPlan::default_for(0).to_routine("Turbo");
        routine.parameters = vec![RoutineParameter {
            index: 1,
            name: "Yield".to_string(),
            default: 36.0,
            unit: None,
            linked_attribute: None,
        }];
        routine.steps = vec![
            step(
                vec![RoutineCommand::TareGroupScale(0)],
                vec![RoutineExit::new(RoutineExitCondition::Always, RoutineStepExitType::NextStep)],
            ),
            step(
                vec![
                    RoutineCommand::SetGroupPressure(0, number(3)),
                    RoutineCommand::StartBrewing(0),
                ],
                vec![
                    when(weight, RoutineStepExitType::JumpToStep(3)),
                    RoutineExit::new(
                        RoutineExitCondition::After(number(8)),
                        RoutineStepExitType::NextStep,
                    ),
                ],
            ),
            step(
                vec![RoutineCommand::SetGroupPressure(0, number(9))],
                vec![
                    when(weight, RoutineStepExitType::NextStep),
                    when(channelling, RoutineStepExitType::NextStep),
                    RoutineExit::new(
                        RoutineExitCondition::After(number(30)),
                        RoutineStepExitType::NextStep,
                    ),
                ],
            ),
            step(
                vec![RoutineCommand::StopBrewing(0)],
                vec![RoutineExit::new(RoutineExitCondition::Always, RoutineStepExitType::Finished)],
            ),
        ];
        routine
    }

    #[test]
    fn a_web_shot_runs_its_steps_and_then_waits_for_a_button() {
        let web = web_shot();
        assert!(ShotPlan::from_routine(&web).is_none(), "the panel can't show this one");
        assert_eq!(brewing_steps(&web), Some(1..3));

        let teaching = for_teaching(&web).unwrap();
        assert_eq!(teaching.steps[0], web.steps[0]);
        assert_eq!(teaching.steps[1].exits, web.steps[1].exits[1..], "still goes on after 8 s");
        assert_eq!(teaching.steps[2].exits, web.steps[2].exits[1..2], "only the protection is left");
        assert_eq!(teaching.steps[3], web.steps[3]);
    }

    #[test]
    fn a_taught_web_shot_keeps_everything_but_its_stop() {
        let web = web_shot();
        assert_eq!(stop_of(&web), Until { grams: Some(36), ..Until::default() }, "the parameter's");
        let taught = with_stop(&web, TAUGHT).unwrap();
        assert_eq!(stop_of(&taught), TAUGHT);
        assert_eq!(taught.name, "Turbo");
        assert_eq!(taught.parameters[0].default, 38.0);
        for (index, own) in [(1, &web.steps[1].exits[1..]), (2, &web.steps[2].exits[1..2])] {
            assert_eq!(taught.steps[index].entry_command, web.steps[index].entry_command);
            let exits = &taught.steps[index].exits;
            let to_the_stop = RoutineStepExitType::JumpToStep(3);
            assert_eq!(
                exits[..2],
                [
                    when(StateCondition::OutputWeightAbove(0, ParameterValue::Parameter(1)), to_the_stop),
                    when(StateCondition::InputVolumeAboveWithoutScale(0, number(82)), to_the_stop),
                ]
            );
            assert_eq!(exits[2..], *own);
        }
        assert_eq!(taught.steps[3], web.steps[3]);

        // Again, without a scale this time. Nothing of the first teach is left.
        let again = with_stop(&taught, Until { millilitres: Some(75), ..Until::default() }).unwrap();
        assert_eq!(
            again.steps[2].exits[0],
            when(
                StateCondition::InputVolumeAboveRelativeToStart(0, number(75)),
                RoutineStepExitType::JumpToStep(3)
            )
        );
        assert_eq!(again.steps[2].exits.len(), 2);
        assert!(again.prerequisites.is_empty());
    }

    #[test]
    fn a_shot_from_the_panel_can_still_be_opened_there() {
        let timed = PlanStep {
            until: Until { seconds: Some(5), millilitres: Some(10), grams: None },
            ..PlanStep::holding(Target::Pressure, 30)
        };
        let program = PlanStep { ramp: Some(Ramp { to: 60, over: Over::Seconds(5) }), ..timed };
        let old = Until { seconds: Some(40), millilitres: Some(80), grams: Some(36) };
        for last in [timed, program] {
            let mut plan = ShotPlan { stop: old, ..Default::default() };
            let _ = plan.steps.push(timed);
            let _ = plan.steps.push(last);
            let routine = plan.to_routine("Button 1");

            let teaching = for_teaching(&routine).unwrap();
            assert_eq!(teaching.steps[1].exits, []);

            let taught = ShotPlan::from_routine(&with_stop(&routine, TAUGHT).unwrap()).unwrap();
            assert_eq!(taught.stop, TAUGHT);
            assert_eq!(taught.steps[0], timed);
            // The last step no longer ends by itself, or the shot would never get to its new stop.
            // A program keeps what it ramps over.
            assert_eq!(taught.steps[1], PlanStep { until: Until::default(), ..last });
        }
    }

    #[test]
    fn a_routine_that_brews_nothing_has_nothing_to_teach() {
        let mut routine = web_shot();
        routine.steps.truncate(1);
        assert!(for_teaching(&routine).is_none());
        assert!(with_stop(&routine, TAUGHT).is_none());
    }
}
