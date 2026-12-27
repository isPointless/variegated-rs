import {
  GroupBrewControlMode,
  ParameterValue,
  RoutineCommand,
  TransitionOrigin,
} from '../schemas/schemas';

/** Everything the command editor can hold. Each command uses the ones it has. */
export interface RoutineCommandFields {
  index: number;
  /** The value set, or where a ramp ends. */
  value: ParameterValue;
  transitionTime: ParameterValue;
  origin: TransitionOrigin;
  /** The last three belong to the ramp over water only. */
  mode: GroupBrewControlMode;
  start: ParameterValue;
  untilMl: ParameterValue;
}

/** Whether `v` is a tagged variant with one of the given tags. */
function hasTag<T extends string>(v: unknown, tags: readonly T[]): v is { type: T } {
  return (
    typeof v === 'object' &&
    v !== null &&
    tags.includes((v as { type?: unknown }).type as T)
  );
}

// Enumerated rather than "anything with a `type`", because the hazard being guarded against
// is reading one of these *as the other* if a payload's positions ever shift. A tag outside
// the set falls back to the default, which is the safe direction -- but it does mean a new
// variant must be added here or it will not load back into the editor.
const PARAMETER_VALUE_TAGS = ['Static', 'Parameter', 'DerivedParameter'] as const;
const TRANSITION_ORIGIN_TAGS = ['Value', 'CurrentTarget', 'CurrentValue'] as const;

/**
 * What an existing command was carrying, for the editor to open on.
 *
 * **This is the whole of the bug it was written for.** The `command` prop was read for
 * exactly two things -- which type to select, and whether the dialog says "Edit" or "Add" --
 * so every field reverted to its default the moment a saved command was reopened. A
 * transition saved at 9 bar over 5 seconds came back as 0 bar over 1 second, and pressing
 * save wrote those numbers back over the real ones. Every value-carrying command was
 * affected; a transition is simply where it is most visible, having three fields to lose.
 *
 * Read positionally rather than by a per-variant switch, mirroring `commandFrom` in reverse.
 * Every command but the ramp over water is either a bare index or `[index, value, time?,
 * origin?]`, so one path serves all of them -- and a switch would be twenty branches that
 * have to stay in step with the twenty that write them.
 */
export function fieldsOf(command: RoutineCommand | null): RoutineCommandFields {
  const defaults = {
    index: 0,
    value: { type: 'Static', value: 0 } as ParameterValue,
    transitionTime: { type: 'Static', value: 1 } as ParameterValue,
    // See the note on the state below for why the default is the target.
    origin: { type: 'CurrentTarget' } as TransitionOrigin,
    mode: { type: 'Pressure' } as GroupBrewControlMode,
    start: { type: 'Static', value: 0 } as ParameterValue,
    untilMl: { type: 'Static', value: 0 } as ParameterValue,
  };

  if (!command || !('value' in command)) return defaults;

  // The one command with another shape: it names what it moves before the values.
  if (command.type === 'RampGroupTargetOverVolume') {
    const [index, mode, start, end, untilMl] = command.value;
    return { ...defaults, index, mode, start, value: end, untilMl };
  }

  const payload = (command as { value: unknown }).value;
  // A command that carries nothing but which boiler or group it acts on.
  if (typeof payload === 'number') return { ...defaults, index: payload };
  if (!Array.isArray(payload)) return defaults;

  const [index, value, time, origin] = payload as unknown[];
  return {
    ...defaults,
    index: typeof index === 'number' ? index : defaults.index,
    value: hasTag(value, PARAMETER_VALUE_TAGS) ? (value as ParameterValue) : defaults.value,
    transitionTime: hasTag(time, PARAMETER_VALUE_TAGS)
      ? (time as ParameterValue)
      : defaults.transitionTime,
    origin: hasTag(origin, TRANSITION_ORIGIN_TAGS)
      ? (origin as TransitionOrigin)
      : defaults.origin,
  };
}

/** The command those fields describe. The reverse of {@link fieldsOf}. */
export function commandFrom(type: RoutineCommand['type'], fields: RoutineCommandFields): RoutineCommand {
  const { index, value, transitionTime, origin, mode, start, untilMl } = fields;
  switch (type) {
    case 'StartBrewing':
      return { type: 'StartBrewing', value: index };
    case 'StopBrewing':
      return { type: 'StopBrewing', value: index };
    case 'TareGroupScale':
      return { type: 'TareGroupScale', value: index };
    case 'StartPumpingToWaterTap':
      return { type: 'StartPumpingToWaterTap', value: index };
    case 'StopPumpingToWaterTap':
      return { type: 'StopPumpingToWaterTap', value: index };
    case 'StartSteaming':
      return { type: 'StartSteaming', value: index };
    case 'StopSteaming':
      return { type: 'StopSteaming', value: index };
    case 'SetSteamValveOpenness':
      return { type: 'SetSteamValveOpenness', value: [index, value] };
    case 'SetBoilerTemperature':
      return { type: 'SetBoilerTemperature', value: [index, value] };
    case 'SetBoilerPressure':
      return { type: 'SetBoilerPressure', value: [index, value] };
    case 'SetGroupFlowRate':
      return { type: 'SetGroupFlowRate', value: [index, value] };
    case 'SetGroupPressure':
      return { type: 'SetGroupPressure', value: [index, value] };
    case 'SetGroupOutputFlowRate':
      return { type: 'SetGroupOutputFlowRate', value: [index, value] };
    case 'SetGroupFixedDutyCycle':
      return { type: 'SetGroupFixedDutyCycle', value: [index, value] };
    case 'SetGroupFullOn':
      return { type: 'SetGroupFullOn', value: index };
    case 'SetGroupOff':
      return { type: 'SetGroupOff', value: index };
    case 'SetBoilerOff':
      return { type: 'SetBoilerOff', value: index };
    case 'SetGroupFlowRateWithTransition':
      return { type: 'SetGroupFlowRateWithTransition', value: [index, value, transitionTime, origin] };
    case 'SetGroupPressureWithTransition':
      return { type: 'SetGroupPressureWithTransition', value: [index, value, transitionTime, origin] };
    case 'SetGroupOutputFlowRateWithTransition':
      return { type: 'SetGroupOutputFlowRateWithTransition', value: [index, value, transitionTime, origin] };
    case 'SetGroupFixedDutyCycleWithTransition':
      return { type: 'SetGroupFixedDutyCycleWithTransition', value: [index, value, transitionTime, origin] };
    case 'InferGroupPressureIntegral':
      return { type: 'InferGroupPressureIntegral', value: [index, value] };
    case 'InferGroupFlowRateIntegral':
      return { type: 'InferGroupFlowRateIntegral', value: [index, value] };
    case 'InferGroupOutputFlowRateIntegral':
      return { type: 'InferGroupOutputFlowRateIntegral', value: [index, value] };
    case 'SetGroupPressureLimit':
      return { type: 'SetGroupPressureLimit', value: [index, value] };
    case 'SetGroupFlowRateLimit':
      return { type: 'SetGroupFlowRateLimit', value: [index, value] };
    case 'SetGroupOutputFlowRateLimit':
      return { type: 'SetGroupOutputFlowRateLimit', value: [index, value] };
    case 'ClearGroupLimit':
      return { type: 'ClearGroupLimit', value: index };
    case 'RampGroupTargetOverVolume':
      return { type: 'RampGroupTargetOverVolume', value: [index, mode, start, value, untilMl] };
  }
}
