import { useEffect, useState } from 'preact/hooks';
import { memo } from 'preact/compat';
import { Alert, Button, Field, Reading, Select, tokens } from '@variegated-coffee/ui';
import {
  HeatWithoutTank,
  Operation,
  OperatorSetting,
  OperatorSettings,
  PanelLight,
  ScaleStatus,
} from '../schemas/schemas';
import { getWebSocketService } from '../services/websocket';
import { ConfigurationSection } from './ConfigurationSection';
import { NumberField } from './NumberField';

interface OperatorPanelProps {
  settings: OperatorSettings;
  scale: ScaleStatus | null;
}

/** What the display can show, and what the machine clamps to. */
const HOT_WATER = { min: 1, max: 99 };
/** `MIN_SCALE_IDLE_MINUTES` and `MAX_SCALE_IDLE_MINUTES` in the Rust types. */
const SCALE_IDLE = { min: 1, max: 60 };

const LIGHTS = [
  { value: 'Off', label: 'Off' },
  { value: 'Dimmed', label: 'Dimmed' },
  { value: 'Breathing', label: 'Fade' },
  { value: 'On', label: 'On' },
];

const ON_OFF = [
  { value: 'on', label: 'On' },
  { value: 'off', label: 'Off' },
];

/** The command for each setting. One at a time, so that saving here never puts back something
 *  that was changed on the machine in the meantime. */
const settingFor: { [K in keyof OperatorSettings]: (value: OperatorSettings[K]) => OperatorSetting } = {
  boiler_guard: (value) => ({ type: 'BoilerGuard', value }),
  heat_without_tank: (value) => ({ type: 'HeatWithoutTank', value }),
  heat_disabled: (value) => ({ type: 'HeatDisabled', value }),
  fill_while_dispensing: (value) => ({ type: 'FillWhileDispensing', value }),
  light_when_off: (value) => ({ type: 'LightWhenOff', value }),
  light_when_heating: (value) => ({ type: 'LightWhenHeating', value }),
  light_when_hot: (value) => ({ type: 'LightWhenHot', value }),
  hot_water_seconds: (value) => ({ type: 'HotWaterSeconds', value }),
  release_idle_scale: (value) => ({ type: 'ReleaseIdleScale', value }),
  scale_idle_minutes: (value) => ({ type: 'ScaleIdleMinutes', value }),
};

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

async function operate(value: Operation): Promise<void> {
  const ws = getWebSocketService();
  if (!ws) throw new Error('Not connected to the machine');
  await ws.sendCommandAwaitingAck({ type: 'Operate', value });
}

/** The settings that are also in the machine's own menu. */
export const OperatorPanel = memo(({ settings, scale }: OperatorPanelProps) => {
  // Only what was touched here. The rest keeps following the machine.
  const [changes, setChanges] = useState<Partial<OperatorSettings>>({});
  const [valid, setValid] = useState(true);
  const [idleValid, setIdleValid] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // A change is finished when the machine reports it back.
  useEffect(() => {
    setChanges((current) => {
      const open = Object.entries(current).filter(
        ([key, value]) => !same(value, settings[key as keyof OperatorSettings])
      );
      return open.length === Object.keys(current).length ? current : Object.fromEntries(open);
    });
  }, [settings]);

  const shown = { ...settings, ...changes };
  const dirty = Object.keys(changes).length > 0;

  const change = <K extends keyof OperatorSettings>(key: K, value: OperatorSettings[K]) =>
    setChanges((current) => {
      const { [key]: _previous, ...rest } = current;
      const others = rest as Partial<OperatorSettings>;
      return same(value, settings[key]) ? others : { ...others, [key]: value };
    });

  const send = async (operations: Operation[]) => {
    setSaving(true);
    setError(null);
    try {
      for (const operation of operations) await operate(operation);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setSaving(false);
    }
  };

  const save = () =>
    send(
      (Object.keys(changes) as (keyof OperatorSettings)[]).map((key) => ({
        type: 'Set',
        value: (settingFor[key] as (value: unknown) => OperatorSetting)(changes[key]),
      }))
    );

  const onOff = (
    key: 'boiler_guard' | 'heat_disabled' | 'fill_while_dispensing' | 'release_idle_scale',
    label: string,
    help: string
  ) => (
    <Field label={label} help={help}>
      {(control) => (
        <Select
          {...control}
          value={shown[key] ? 'on' : 'off'}
          onChange={(value) => change(key, value === 'on')}
          options={ON_OFF}
        />
      )}
    </Field>
  );

  const light = (
    key: 'light_when_off' | 'light_when_heating' | 'light_when_hot',
    label: string,
    options = LIGHTS
  ) => (
    <Field label={label}>
      {(control) => (
        <Select
          {...control}
          value={shown[key].type}
          onChange={(value) => change(key, { type: value } as PanelLight)}
          options={options}
        />
      )}
    </Field>
  );

  return (
    <ConfigurationSection title="Machine settings">
      <div style={{ display: 'flex', flexDirection: 'column', gap: tokens.space.md }}>
        {onOff(
          'boiler_guard',
          'Boiler guard',
          'Opens the group only while the pump turns. Keep it on for a machine without the restrictor in the group.'
        )}
        <Field
          label="Heat without tank"
          help="Hot: a boiler that was already hot when the machine was switched on keeps heating, a cold one waits for water."
        >
          {(control) => (
            <Select
              {...control}
              value={shown.heat_without_tank.type}
              onChange={(value) => change('heat_without_tank', { type: value } as HeatWithoutTank)}
              options={[
                { value: 'Off', label: 'Off' },
                { value: 'Hot', label: 'Hot' },
                { value: 'On', label: 'On' },
              ]}
            />
          )}
        </Field>
        {onOff('heat_disabled', 'Disable heaters', 'On: neither boiler heats, whatever else is set.')}
        {onOff(
          'fill_while_dispensing',
          'Fill during hot water',
          'On: the steam boiler may refill while hot water runs.'
        )}
        <NumberField
          label="Hot water time"
          unit="s"
          value={shown.hot_water_seconds}
          onChange={(value) => change('hot_water_seconds', Math.round(value))}
          min={HOT_WATER.min}
          max={HOT_WATER.max}
          onValidityChange={setValid}
        />
        {light('light_when_off', 'Button lights when off')}
        {light('light_when_heating', 'Button lights while heating')}
        {light(
          'light_when_hot',
          'Button lights when ready',
          LIGHTS.filter((option) => option.value !== 'Off')
        )}

        {onOff(
          'release_idle_scale',
          'Let the scale sleep',
          'On: when the weight has not moved and nobody has used the machine for the time below, the machine lets go of the scale so it can switch itself off. Pressing any button on the machine connects it again.'
        )}
        <NumberField
          label="Scale idle time"
          unit="min"
          value={shown.scale_idle_minutes}
          onChange={(value) => change('scale_idle_minutes', Math.round(value))}
          min={SCALE_IDLE.min}
          max={SCALE_IDLE.max}
          disabled={!shown.release_idle_scale}
          onValidityChange={setIdleValid}
        />

        {scale && (
          <div style={{ display: 'flex', gap: tokens.space.md, alignItems: 'center', flexWrap: 'wrap' }}>
            <Reading
              label="Scale"
              value={`${scale.name || 'Unnamed'}${
                scale.connected ? '' : scale.connecting ? ' (connecting…)' : ' (not connected)'
              }`}
            />
            {scale.saved ? (
              <Button variant="secondary" size="sm" disabled={saving} onClick={() => void send([{ type: 'ForgetScale' }])}>
                Forget this scale
              </Button>
            ) : (
              <Button variant="secondary" size="sm" disabled={saving} onClick={() => void send([{ type: 'SaveScale' }])}>
                Always use this scale
              </Button>
            )}
          </div>
        )}

        {error && <Alert role="danger">{error}</Alert>}

        <div>
          <Button variant="primary" onClick={() => void save()} disabled={!dirty || !valid || !idleValid || saving}>
            {saving ? 'Saving…' : 'Save'}
          </Button>
        </div>
      </div>
    </ConfigurationSection>
  );
});
