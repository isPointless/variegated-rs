import { useState } from 'preact/hooks';
import { Button, Dialog, Field, Select, tokens } from '@variegated-coffee/ui';
import { GroupBrewControlMode, RoutineCommand, ParameterValue, RoutineParameter, DerivedParameter, ParameterUnit, TransitionOrigin } from '../../schemas/schemas';
import { ParameterValueEditor } from './ParameterValueEditor';
import { EntitySelector, EntityType } from '../EntitySelector';
import { commandFrom, fieldsOf } from '../../utils/routineCommandFields';
import { volumeRampQuantity } from '../../utils/routineCommandText';

type CommandType = RoutineCommand['type'];

interface RoutineCommandBuilderProps {
  command: RoutineCommand | null;
  onSave: (command: RoutineCommand) => void;
  onCancel: () => void;
  parameters: RoutineParameter[];
  derivedParameters: DerivedParameter[];
}

export function RoutineCommandBuilder({ command, onSave, onCancel, parameters, derivedParameters }: RoutineCommandBuilderProps) {
  const [commandType, setCommandType] = useState<CommandType>(
    command ? command.type : 'StartBrewing'
  );
  // Seeded from the command being edited rather than from fixed defaults -- see `fieldsOf`.
  const initial = fieldsOf(command);
  const [index, setIndex] = useState<number>(initial.index);
  const [value, setValue] = useState<ParameterValue>(initial.value);
  const [transitionTime, setTransitionTime] = useState<ParameterValue>(initial.transitionTime);
  // Where the ramp starts. `CurrentTarget` for a new command, deliberately: it means
  // "continue from wherever the last ramp left the setpoint", which is what a transition
  // almost always means. The old implicit behaviour was `CurrentValue` -- anchoring to the
  // *measurement* -- which turned a "decline to 4 bar over 30 s" into a flat line on a real
  // machine, because pressure had only reached 3.995 bar by the time the command ran.
  const [transitionOrigin, setTransitionOrigin] = useState<TransitionOrigin>(initial.origin);
  // Only `Value` carries a payload; the other two are unit variants. Seeded from the origin
  // when it is one, so reopening a transition that started from an explicit 6 bar shows 6
  // rather than the placeholder.
  const [originValue, setOriginValue] = useState<ParameterValue>(
    initial.origin.type === 'Value' ? initial.origin.value : { type: 'Static', value: 0 }
  );
  const origin: TransitionOrigin =
    transitionOrigin.type === 'Value' ? { type: 'Value', value: originValue } : transitionOrigin;

  const [mode, setMode] = useState<GroupBrewControlMode>(initial.mode);
  const [start, setStart] = useState<ParameterValue>(initial.start);
  const [untilMl, setUntilMl] = useState<ParameterValue>(initial.untilMl);
  const overWater = commandType === 'RampGroupTargetOverVolume';

  const handleSave = () => {
    onSave(commandFrom(commandType, { index, value, transitionTime, origin, mode, start, untilMl }));
  };

  const needsIndex = true; // All commands need an index
  const needsValue = [
    'SetSteamValveOpenness',
    'SetBoilerTemperature',
    'SetBoilerPressure',
    'SetGroupFlowRate',
    'SetGroupPressure',
    'SetGroupOutputFlowRate',
    'SetGroupFixedDutyCycle',
    'SetGroupFlowRateWithTransition',
    'SetGroupPressureWithTransition',
    'SetGroupOutputFlowRateWithTransition',
    'SetGroupFixedDutyCycleWithTransition',
    'InferGroupPressureIntegral',
    'InferGroupFlowRateIntegral',
    'InferGroupOutputFlowRateIntegral',
    'SetGroupPressureLimit',
    'SetGroupFlowRateLimit',
    'SetGroupOutputFlowRateLimit',
    'RampGroupTargetOverVolume'
  ].includes(commandType);

  const needsTransition = commandType.includes('WithTransition');

  const getValueUnit = (): ParameterUnit | null => {
    if (overWater) return volumeRampQuantity(mode).unit;
    if (commandType.includes('Temperature')) return { type: 'Celsius' };
    if (commandType.includes('Pressure')) return { type: 'Bar' };
    if (commandType.includes('FlowRate')) return { type: 'MillilitersPerSecond' };
    if (commandType.includes('DutyCycle')) return { type: 'Percent' };
    if (commandType.includes('Openness')) return { type: 'Percent' };
    return null;
  };

  const getEntityType = (): EntityType => {
    if (commandType.includes('Boiler')) return 'boiler';
    if (commandType.includes('WaterTap')) return 'water_tap';
    if (commandType.includes('Steam')) return 'steam_wand';
    return 'group'; // Default for brewing, scale, and group commands
  };

  return (
    <Dialog
      title={command ? 'Edit command' : 'Add command'}
      onClose={onCancel}
      width="600px"
      footer={
        <>
          <Button variant="secondary" onClick={onCancel}>
            Cancel
          </Button>
          <Button variant="primary" onClick={handleSave}>
            Save
          </Button>
        </>
      }
    >
      <div style={{ display: 'flex', flexDirection: 'column', gap: tokens.space.md }}>
        {/* The command names drop the "Set Group" prefix that every option in a group
            already carries in its heading -- twenty-three options each repeating the
            category they are filed under is what made this list hard to read. */}
        <Field label="Command">
          {(control) => (
            <Select
              {...control}
              value={commandType}
              onChange={(value) => setCommandType(value as CommandType)}
              options={[
                { value: 'StartBrewing', label: 'Start brewing', group: 'Brewing' },
                { value: 'StopBrewing', label: 'Stop brewing', group: 'Brewing' },

                { value: 'SetBoilerTemperature', label: 'Hold a temperature', group: 'Boiler' },
                { value: 'SetBoilerPressure', label: 'Hold a pressure', group: 'Boiler' },
                { value: 'SetBoilerOff', label: 'Turn off', group: 'Boiler' },

                { value: 'SetGroupFlowRate', label: 'Hold a flow rate', group: 'Group' },
                { value: 'SetGroupPressure', label: 'Hold a pressure', group: 'Group' },
                { value: 'SetGroupOutputFlowRate', label: 'Hold an output flow rate', group: 'Group' },
                { value: 'SetGroupFixedDutyCycle', label: 'Hold a duty cycle', group: 'Group' },
                { value: 'SetGroupFullOn', label: 'Full on', group: 'Group' },
                { value: 'SetGroupOff', label: 'Off', group: 'Group' },

                { value: 'SetGroupFlowRateWithTransition', label: 'Ramp to a flow rate', group: 'Group — ramped' },
                { value: 'SetGroupPressureWithTransition', label: 'Ramp to a pressure', group: 'Group — ramped' },
                { value: 'SetGroupOutputFlowRateWithTransition', label: 'Ramp to an output flow rate', group: 'Group — ramped' },
                { value: 'SetGroupFixedDutyCycleWithTransition', label: 'Ramp to a duty cycle', group: 'Group — ramped' },

                { value: 'RampGroupTargetOverVolume', label: 'Move a target over water', group: 'Group — ramped' },

                { value: 'SetGroupPressureLimit', label: 'Limit the pressure', group: 'Group — limits' },
                { value: 'SetGroupFlowRateLimit', label: 'Limit the flow rate', group: 'Group — limits' },
                { value: 'SetGroupOutputFlowRateLimit', label: 'Limit the output flow rate', group: 'Group — limits' },
                { value: 'ClearGroupLimit', label: 'Remove the limit', group: 'Group — limits' },

                { value: 'InferGroupPressureIntegral', label: 'Infer the pressure integral', group: 'Group — bumpless transfer' },
                { value: 'InferGroupFlowRateIntegral', label: 'Infer the flow rate integral', group: 'Group — bumpless transfer' },
                { value: 'InferGroupOutputFlowRateIntegral', label: 'Infer the output flow rate integral', group: 'Group — bumpless transfer' },

                { value: 'TareGroupScale', label: 'Tare the scale', group: 'Scale' },

                { value: 'StartPumpingToWaterTap', label: 'Start pumping', group: 'Water tap' },
                { value: 'StopPumpingToWaterTap', label: 'Stop pumping', group: 'Water tap' },

                { value: 'StartSteaming', label: 'Start steaming', group: 'Steam wand' },
                { value: 'StopSteaming', label: 'Stop steaming', group: 'Steam wand' },
                { value: 'SetSteamValveOpenness', label: 'Set valve openness', group: 'Steam wand' },
              ]}
            />
          )}
        </Field>

        {/* Entity selector */}
        {needsIndex && (
          <EntitySelector
            entityType={getEntityType()}
            index={index}
            onChange={setIndex}
          />
        )}

        {/* A ramp over water says what it moves and where it starts, before where it ends. */}
        {overWater && (
          <>
            <Field label="What moves">
              {(control) => (
                <Select
                  {...control}
                  value={mode.type}
                  onChange={(next) => setMode({ type: next } as GroupBrewControlMode)}
                  options={[
                    { value: 'Pressure', label: 'Pressure' },
                    { value: 'GroupFlowRate', label: 'Flow rate' },
                    { value: 'FixedDutyCycle', label: 'Duty cycle' },
                  ]}
                />
              )}
            </Field>
            <ParameterValueEditor
              value={start}
              onChange={setStart}
              label="From"
              unit={getValueUnit()}
              parameters={parameters}
              derivedParameters={derivedParameters}
            />
          </>
        )}

        {/* Value (for parameterizable commands) */}
        {needsValue && (
          <ParameterValueEditor
            value={value}
            onChange={setValue}
            label={overWater ? 'To' :
                   commandType.includes('Temperature') ? 'Temperature' :
                   commandType.includes('Pressure') ? 'Pressure' :
                   commandType.includes('FlowRate') ? 'Flow Rate' :
                   commandType.includes('DutyCycle') ? 'Duty Cycle' : 'Value'}
            unit={getValueUnit()}
            parameters={parameters}
            derivedParameters={derivedParameters}
          />
        )}

        {overWater && (
          <ParameterValueEditor
            value={untilMl}
            onChange={setUntilMl}
            label="Reached at (water since the start of the shot)"
            unit={{ type: 'Milliliters' }}
            parameters={parameters}
            derivedParameters={derivedParameters}
          />
        )}

        {/* Transition Time */}
        {needsTransition && (
          <ParameterValueEditor
            value={transitionTime}
            onChange={setTransitionTime}
            label="Transition Time"
            unit={{ type: 'Seconds' }}
            parameters={parameters}
            derivedParameters={derivedParameters}
          />
        )}

        {/* Where the ramp starts. See the note on `transitionOrigin` above for why this is
            a choice rather than an assumption, and why the default is the target. */}
        {needsTransition && (
          <div>
            <Field
              label="Ramp from"
              help={
                transitionOrigin.type === 'CurrentTarget'
                  ? 'Starts where the previous step left the setpoint. Usually what you want.'
                  : transitionOrigin.type === 'CurrentValue'
                    ? 'Starts at the measured reading. If the machine is lagging behind its setpoint, a declining transition can end up ramping upward.'
                    : 'Starts at a value you name, whatever the machine is doing.'
              }
            >
              {(control) => (
                <Select
                  {...control}
                  value={transitionOrigin.type}
                  onChange={(value) => {
                    const type = value as TransitionOrigin['type'];
                    setTransitionOrigin(
                      type === 'Value' ? { type: 'Value', value: originValue } : { type },
                    );
                  }}
                  options={[
                    { value: 'CurrentTarget', label: 'The current target' },
                    { value: 'CurrentValue', label: 'The current measured value' },
                    { value: 'Value', label: 'A specific value' },
                  ]}
                />
              )}
            </Field>
            {transitionOrigin.type === 'Value' && (
              <div style={{ marginTop: tokens.space.sm }}>
                <ParameterValueEditor
                  value={originValue}
                  onChange={(v) => {
                    setOriginValue(v);
                    setTransitionOrigin({ type: 'Value', value: v });
                  }}
                  label="Start from"
                  unit={getValueUnit()}
                  parameters={parameters}
                  derivedParameters={derivedParameters}
                />
              </div>
            )}
          </div>
        )}

      </div>
    </Dialog>
  );
}
