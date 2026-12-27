//! Brewing on output flow when there is no scale to measure it.
//!
//! What runs out of the group is measured by the scale. When that is gone the shot isn't over: once
//! the puck is soaked, what goes in is what comes out, and the flow meter measures that. So the
//! same target is held on the way in instead. Not the same shot, but a shot.
//!
//! The stored target isn't touched. This is a way of looking at it, for as long as the shot lasts.

use variegated_controller_types::{GroupBrewControlMode, GroupBrewControlState, GroupBrewLimitMode};

/// Whether the pump follows, or is held back by, what the scale measures.
pub fn uses_output_flow(state: &GroupBrewControlState) -> bool {
    matches!(
        state.mode,
        GroupBrewControlMode::OutputFlowRate | GroupBrewControlMode::OutputFlowRateCurve
    ) || state.limit == GroupBrewLimitMode::MaxOutputFlowRate
}

/// The same target, held at the flow meter. Anything that needs no scale stays as it is.
pub fn on_input_flow(mut state: GroupBrewControlState) -> GroupBrewControlState {
    match state.mode {
        GroupBrewControlMode::OutputFlowRate => {
            state.mode = GroupBrewControlMode::GroupFlowRate;
            state.values.flow_rate = state.values.output_flow_rate;
        }
        GroupBrewControlMode::OutputFlowRateCurve => {
            state.mode = GroupBrewControlMode::GroupFlowRateCurve;
            state.values.flow_rate_curve = state.values.output_flow_rate_curve;
        }
        _ => {}
    }
    if state.limit == GroupBrewLimitMode::MaxOutputFlowRate {
        state.limit = GroupBrewLimitMode::MaxGroupFlowRate;
        state.values.max_group_flow_rate = state.values.max_output_flow_rate;
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_target_and_the_limit_move_to_the_flow_meter() {
        let mut state = GroupBrewControlState::default();
        state.mode = GroupBrewControlMode::OutputFlowRate;
        state.values.output_flow_rate = 2.2;
        state.values.flow_rate = 9.0;
        assert!(uses_output_flow(&state));
        let moved = on_input_flow(state);
        assert_eq!((moved.mode, moved.values.flow_rate), (GroupBrewControlMode::GroupFlowRate, 2.2));
        assert!(!uses_output_flow(&moved));

        state.mode = GroupBrewControlMode::Pressure;
        state.values.pressure = 9.0;
        state.limit = GroupBrewLimitMode::MaxOutputFlowRate;
        state.values.max_output_flow_rate = 2.5;
        let moved = on_input_flow(state);
        assert_eq!((moved.mode, moved.values.pressure), (GroupBrewControlMode::Pressure, 9.0));
        assert_eq!(moved.limit, GroupBrewLimitMode::MaxGroupFlowRate);
        assert_eq!(moved.values.max_group_flow_rate, 2.5);
        assert!(!uses_output_flow(&moved));
    }

    #[test]
    fn a_shot_on_pressure_is_left_alone() {
        let mut state = GroupBrewControlState::default();
        state.mode = GroupBrewControlMode::Pressure;
        state.limit = GroupBrewLimitMode::MaxGroupFlowRate;
        assert_eq!(on_input_flow(state), state);
    }
}
