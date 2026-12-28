import { useState } from 'preact/hooks';
import { Alert, Field, Reading, ReadingGroup, Select, tokens } from '@variegated-coffee/ui';
import { Configuration, WaterDispersalPumpStrategy } from '../schemas/schemas';
import {
  ConfigurationSection,
  EntityDetailHeader,
  SettingRow,
  optionalUnit,
  optionalValue,
} from './ConfigurationSection';
import { useMachine } from '../contexts/MachineContext';
import { getWebSocketService } from '../services/websocket';

interface WaterTapConfigurationDetailProps {
  entityKey: number;
  name: string;
  configuration: Configuration;
  onNavigateToParameter: (category: string) => void;
}

/** The same steps as TEA + PUMP on the machine. Slower than 10% the pump may not turn. */
const PUMP_SPEEDS = [10, 20, 30, 40, 50, 60, 70, 80, 90, 100];

export const WaterTapConfigurationDetail = ({
  entityKey,
  name,
  configuration,
  onNavigateToParameter
}: WaterTapConfigurationDetailProps) => {
  const { getTankName } = useMachine();
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const tapConfig = configuration.water_tap_configurations.get(entityKey);

  if (!tapConfig) {
    return <Alert role="warn">No configuration for this water tap.</Alert>;
  }

  const speed = tapConfig.pump_strategy.type === 'AlwaysPump' ? tapConfig.pump_strategy.value : 0;
  const speeds = speed === 0 || PUMP_SPEEDS.includes(speed)
    ? PUMP_SPEEDS
    : [...PUMP_SPEEDS, speed].sort((a, b) => a - b);

  const setSpeed = async (percent: number) => {
    const strategy: WaterDispersalPumpStrategy =
      percent === 0 ? { type: 'NoPump' } : { type: 'AlwaysPump', value: percent };
    setSaving(true);
    setError(null);
    try {
      const ws = getWebSocketService();
      if (!ws) throw new Error('Not connected to the machine');
      await ws.sendCommandAwaitingAck({
        type: 'SetWaterDispersalPumpStrategy',
        value: [entityKey, strategy],
      });
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  const { temperature_target, flow_rate_limit, max_dispense_time_seconds } = tapConfig;

  return (
    <div>
      <EntityDetailHeader name={name} index={entityKey} />

      <ConfigurationSection title="Basic settings">
        <div style={{ marginBottom: tokens.space.md }}>
          <Field
            label="Pump speed for hot water"
            help="Off: hot water runs on the pressure of the steam boiler alone. Saved right away."
          >
            {(control) => (
              <Select
                {...control}
                value={String(speed)}
                disabled={saving}
                onChange={(value) => void setSpeed(Number(value))}
                options={[
                  { value: '0', label: 'Off' },
                  ...speeds.map((percent) => ({ value: String(percent), label: `${percent}%` })),
                ]}
              />
            )}
          </Field>
          {error && <Alert role="danger">{error}</Alert>}
        </div>
        <ReadingGroup>
          <Reading
            label="Supply tank"
            value={
              tapConfig.supply_tank_index !== null && tapConfig.supply_tank_index !== undefined
                ? getTankName(tapConfig.supply_tank_index)
                : '—'
            }
          />

          <Reading
            label="Temperature target"
            value={optionalValue(temperature_target, 1)}
            unit={optionalUnit(temperature_target, '°C')}
          />

          <Reading
            label="Flow rate limit"
            value={optionalValue(flow_rate_limit, 1)}
            unit={optionalUnit(flow_rate_limit, 'mL/s')}
          />

          <Reading
            label="Max dispense time"
            value={optionalValue(max_dispense_time_seconds, 0)}
            unit={optionalUnit(max_dispense_time_seconds, 's')}
          />
        </ReadingGroup>
      </ConfigurationSection>

      <ConfigurationSection title="Pump">
        <SettingRow
          title="Pump parameters"
          description="Duty cycle, ramp times, flow sensor"
          configured={tapConfig.pump_configuration !== null && tapConfig.pump_configuration !== undefined}
          onEdit={() => onNavigateToParameter('pump_config')}
        />
      </ConfigurationSection>
    </div>
  );
};
