import { useState } from 'preact/hooks';
import { Alert, Button, Field, TextInput, tokens } from '@variegated-coffee/ui';
import { PidParameters, Limits } from '../schemas/schemas';
import { NumberField } from './NumberField';
import { WithInfo } from './InfoTip';

interface PidParametersEditorProps {
  title: string;
  parameters: PidParameters;
  onSave: (params: PidParameters) => void;
  onCancel: () => void;
  /**
   * What the gains act on, so each field can say what it is in.
   *
   * A PID gain is not dimensionless: `kp` for a temperature loop is percent output per
   * degree of error. Twelve near-identical fields per boiler said nothing about their
   * units, which was half of finding 10.
   */
  errorUnit?: string;
  outputUnit?: string;
  /**
   * One of the pump's loops, holding `quantity` ("pressure", "flow").
   *
   * Turns on the (i) explanations and the translation under each number. **The pump's loops
   * compute on the pump's own 0-255 scale, not in percent**, and step in milliseconds, so a
   * `kp` of 20.4 is 8 % of the pump per bar and a `ki` of 0.0102 is 4 % per second per bar.
   * The numbers stay as the firmware stores them; the line under each says what they mean.
   */
  pump?: { quantity: string };
}

/** The pump's full scale. Its loops are clamped to 0-255. */
const PUMP_FULL_SCALE = 255;
/** The loops step in milliseconds, so a rate per step-millisecond is this many per second. */
const MS_PER_SECOND = 1000;

const pumpPercent = (value: number) => (value * 100) / PUMP_FULL_SCALE;

/** Plain-language meaning of a pump gain, from its current value. */
const pumpGainMeaning = (term: 'kp' | 'ki' | 'kd', value: number, unit: string): string => {
  if (!Number.isFinite(value)) return '';
  switch (term) {
    case 'kp':
      return `≈ ${pumpPercent(value).toFixed(1)} % pump per ${unit} off target.`;
    case 'ki':
      return `≈ ${(pumpPercent(value) * MS_PER_SECOND).toFixed(1)} % pump added per second, per ${unit} off target.`;
    case 'kd':
      return `≈ ${(pumpPercent(value) / MS_PER_SECOND).toFixed(3)} % pump per ${unit}/s of change.`;
  }
};

type TermKey = 'kp' | 'ki' | 'kd';
type FieldKey = 'positive_scale' | 'negative_scale' | 'upper' | 'lower';

/** What each of the pump loop's numbers does, and what turning it up or down changes. */
const pumpExplanation = (term: TermKey, field: FieldKey, q: string): string => {
  const table: Record<TermKey, Record<FieldKey, string>> = {
    kp: {
      positive_scale:
        `The instant push when the ${q} is under target: the pump is turned up by this number times how far under it is. ` +
        `Up: climbs to the target faster, but too high overshoots and wobbles around it. ` +
        `Down: smoother but slower, and it stops short of the target until the build-up (Ki) catches up.`,
      negative_scale:
        `The same push, when the ${q} is over target: how hard the pump backs off. ` +
        `Up: an overshoot is pulled back quicker; too high and the pump stutters. Down: an overshoot lasts longer.`,
      upper:
        `The most the instant push may add on its own. Empty means no cap. ` +
        `Lower it if the pump slams to full at the start; raise it or leave it empty if the start is too timid.`,
      lower: `The most the instant push may take away when over target. Empty means no cap.`,
    },
    ki: {
      positive_scale:
        `The build-up: every second the ${q} is under target, the pump is turned up a little more, by this number times the gap. ` +
        `It is what finally holds the target and removes a gap that stays. ` +
        `Up: reaches and holds the target sooner; too high and it overshoots, then swings slowly up and down. ` +
        `Down: calmer, but it can sit under target for many seconds.`,
      negative_scale:
        `How fast the build-up unwinds while the ${q} is over target. ` +
        `Up: an overshoot is undone quicker. Down: it stays over for longer.`,
      upper:
        `The most the build-up can add. Close to the target the instant push is nearly zero, so the build-up does almost all the work: ` +
        `if this is lower than what the puck needs to hold the target, the ${q} stops short of it. 255 is the whole pump.`,
      lower:
        `How far the build-up can pull the pump down. A little below zero lets it take back an overshoot; ` +
        `far below zero and it can wind down so far that it is slow to come back.`,
    },
    kd: {
      positive_scale:
        `The brake: reacts to how fast the ${q} is changing, not how far off it is, to stop a fast climb before it overshoots. ` +
        `Used while under target. 0 turns it off, which is the default. ` +
        `Up: less overshoot, but it also magnifies noise in the reading, so too high makes the pump jittery.`,
      negative_scale:
        `The same brake, used while the ${q} is over target. 0 turns it off. ` +
        `Up: damps a fast drop more; too high makes the pump jittery.`,
      upper: `The most the brake can add. Keeps a noisy reading from yanking the pump up. Empty means no cap.`,
      lower: `The most the brake can take away. Keeps a noisy reading from yanking the pump down. Empty means no cap.`,
    },
  };
  return table[term][field];
};

// Editable representation of limits - allows null during editing
type EditableLimits = {
  upper: number | null;
  lower: number | null;
};

// Convert schema Limits to editable form (Infinity becomes null for UI)
const fromLimits = (limits: Limits | null | undefined): EditableLimits => {
  if (!limits) {
    return { upper: null, lower: null };
  }
  return {
    upper: limits.upper === Infinity ? null : limits.upper,
    lower: limits.lower === -Infinity ? null : limits.lower
  };
};

/**
 * Back to the schema's form, where an absent bound is an infinity.
 *
 * # The bug this replaces
 *
 * The previous version required **both** bounds to be finite and threw away *both* if only
 * one was: a term clamped to "at most 40, no lower bound" was stored as unbounded in both
 * directions. That is a silent loss of a safety limit on a boiler — the field kept showing
 * 40 until the next configuration push replaced it, so nothing on screen said the limit had
 * gone.
 *
 * The two bounds are independent, so they convert independently.
 */
const toLimits = (editable: EditableLimits): Limits => ({
  upper: editable.upper !== null && isFinite(editable.upper) ? editable.upper : Infinity,
  lower: editable.lower !== null && isFinite(editable.lower) ? editable.lower : -Infinity,
});

// Editable representation of a PID term
type EditablePidTerm = {
  positive_scale: number;
  negative_scale: number;
  limits: EditableLimits;
};

// Editable representation of PID parameters
type EditablePidParameters = {
  kp: EditablePidTerm;
  ki: EditablePidTerm;
  kd: EditablePidTerm;
};

// Convert schema parameters to editable form
const fromParameters = (params: PidParameters): EditablePidParameters => ({
  kp: {
    positive_scale: params.kp.positive_scale ?? 0,
    negative_scale: params.kp.negative_scale ?? 0,
    limits: fromLimits(params.kp.limits)
  },
  ki: {
    positive_scale: params.ki.positive_scale ?? 0,
    negative_scale: params.ki.negative_scale ?? 0,
    limits: fromLimits(params.ki.limits)
  },
  kd: {
    positive_scale: params.kd.positive_scale ?? 0,
    negative_scale: params.kd.negative_scale ?? 0,
    limits: fromLimits(params.kd.limits)
  }
});

// Convert editable parameters back to schema form
const toParameters = (editable: EditablePidParameters): PidParameters => ({
  kp: {
    positive_scale: editable.kp.positive_scale,
    negative_scale: editable.kp.negative_scale,
    limits: toLimits(editable.kp.limits)
  },
  ki: {
    positive_scale: editable.ki.positive_scale,
    negative_scale: editable.ki.negative_scale,
    limits: toLimits(editable.ki.limits)
  },
  kd: {
    positive_scale: editable.kd.positive_scale,
    negative_scale: editable.kd.negative_scale,
    limits: toLimits(editable.kd.limits)
  }
});

export const PidParametersEditor = ({
  title,
  parameters,
  onSave,
  onCancel,
  errorUnit,
  outputUnit,
  pump,
}: PidParametersEditorProps) => {
  // Use editable types for state management
  const [localParams, setLocalParams] = useState<EditablePidParameters>(
    fromParameters(parameters)
  );
  const [invalidFields, setInvalidFields] = useState<Record<string, true>>({});
  /*
   * Limit fields keep their own draft text, because they are the one case `NumberField`
   * does not cover: empty is a legitimate value here (it means unbounded), where every
   * other numeric field in this frontend treats an empty box as an error.
   */
  const [limitDrafts, setLimitDrafts] = useState<Record<string, string>>({});

  const invalid = Object.keys(invalidFields).length > 0;

  const handleSave = () => {
    if (invalid) return;
    onSave(toParameters(localParams));
  };

  const updateTerm = (
    term: 'kp' | 'ki' | 'kd',
    field: 'positive_scale' | 'negative_scale',
    value: number
  ) => {
    setLocalParams((prev) => ({ ...prev, [term]: { ...prev[term], [field]: value } }));
  };

  const updateLimit = (term: 'kp' | 'ki' | 'kd', subfield: 'upper' | 'lower', value: number | null) => {
    setLocalParams((prev) => ({
      ...prev,
      [term]: { ...prev[term], limits: { ...prev[term].limits, [subfield]: value } },
    }));
  };

  const validity = (key: string) => (valid: boolean) =>
    setInvalidFields((prev) => {
      if (valid) {
        const { [key]: _unused, ...rest } = prev;
        return rest;
      }
      return { ...prev, [key]: true };
    });

  const renderTermEditor = (
    termKey: 'kp' | 'ki' | 'kd',
    termName: string,
    term: EditablePidTerm
  ) => {
    /** A gain. Required, so an empty box is an error rather than a zero. */
    const gainField = (field: 'positive_scale' | 'negative_scale', label: string, help: string) => {
      const control = (
        <NumberField
          label={label}
          value={term[field]}
          onChange={(value) => updateTerm(termKey, field, value)}
          onValidityChange={validity(`${termKey}_${field}`)}
          help={pump ? `${help} ${pumpGainMeaning(termKey, term[field], errorUnit ?? 'unit')}` : help}
          // A pump gain is in pump steps (0-255), not in percent: the help says what it is in %.
          unit={pump ? undefined : errorUnit && outputUnit ? `${outputUnit}/${errorUnit}` : undefined}
        />
      );
      return pump ? (
        <WithInfo info={pumpExplanation(termKey, field, pump.quantity)}>{control}</WithInfo>
      ) : (
        control
      );
    };

    /** A limit. Optional, and an empty box genuinely means unbounded. */
    const limitField = (subfield: 'upper' | 'lower', label: string) => {
      const key = `${termKey}_limits_${subfield}`;
      const committed = term.limits[subfield];
      const invalidHere = invalidFields[key] === true;

      const limitHelp =
        pump && committed !== null
          ? `= ${pumpPercent(committed).toFixed(0)} % of the pump. Empty means no limit.`
          : 'Empty means no limit.';

      const field = (
        <Field
          label={label}
          // The help moves below the control. "Upper Limit (empty = no limit)" put it
          // inside the label, where it wrapped onto a second line and pushed the label
          // away from its own input.
          help={invalidHere ? undefined : limitHelp}
          error={invalidHere ? 'Enter a number, or leave empty for no limit.' : undefined}
          unit={pump ? 'of 255' : outputUnit}
        >
          {(control) => (
            <TextInput
              {...control}
              numeric
              value={limitDrafts[key] ?? (committed === null ? '' : String(committed))}
              onInput={(value) => {
                setLimitDrafts((prev) => ({ ...prev, [key]: value }));
                if (value.trim() === '') {
                  validity(key)(true);
                  updateLimit(termKey, subfield, null);
                  return;
                }
                const parsed = Number.parseFloat(value.trim());
                if (!Number.isFinite(parsed)) {
                  validity(key)(false);
                } else {
                  validity(key)(true);
                  updateLimit(termKey, subfield, parsed);
                }
              }}
              onBlur={() => {
                if (invalidHere) return;
                setLimitDrafts((prev) => {
                  const { [key]: _unused, ...rest } = prev;
                  return rest;
                });
              }}
            />
          )}
        </Field>
      );
      return pump ? (
        <WithInfo info={pumpExplanation(termKey, subfield, pump.quantity)}>{field}</WithInfo>
      ) : (
        field
      );
    };

    return (
      <div
        style={{
          marginBottom: tokens.space.lg,
          padding: tokens.space.md,
          backgroundColor: tokens.color.surfaceSunken,
          borderRadius: tokens.radius.md,
          border: `1px solid ${tokens.color.border}`,
        }}
      >
        <h4 style={{ marginTop: 0, marginBottom: tokens.space.sm, fontSize: '0.95rem' }}>
          {termName}
        </h4>

        <div
          style={{
            display: 'grid',
            gridTemplateColumns: 'repeat(auto-fit, minmax(11rem, 1fr))',
            gap: tokens.space.sm,
          }}
        >
          {/* The asymmetry is the reason these are two fields rather than one gain, so it
              is worth saying which direction each acts in -- a boiler heats but cannot
              cool, so the negative scale is usually zero and is not a typo. */}
          {gainField('positive_scale', 'Positive scale', 'Applied when the reading is below target.')}
          {gainField('negative_scale', 'Negative scale', 'Applied when the reading is above target.')}
          {limitField('upper', 'Upper limit')}
          {limitField('lower', 'Lower limit')}
        </div>
      </div>
    );
  };

  return (
    <div>
      <h3 style={{ marginTop: 0, marginBottom: tokens.space.md }}>{title}</h3>

      {pump && (
        <div style={{ marginBottom: tokens.space.md, fontSize: '0.9rem', lineHeight: 1.45, color: tokens.color.inkMuted }}>
          <p style={{ marginTop: 0 }}>
            A plain PID, no fuzzy logic. Ten times a second three parts are added up, and the sum is the
            pump speed, from 0 to 255 (0 to 100 %):
          </p>
          <ul style={{ marginTop: 0, paddingLeft: '1.2rem' }}>
            <li><strong>Proportional (Kp)</strong>: an instant push, bigger the further the {pump.quantity} is from target.</li>
            <li><strong>Integral (Ki)</strong>: a slow build-up for as long as it is off target. This is what holds the target.</li>
            <li><strong>Derivative (Kd)</strong>: a brake on fast changes. Off (0) by default.</li>
          </ul>
          <p style={{ marginBottom: 0 }}>
            Each part has a <em>positive scale</em>, used while the {pump.quantity} is under target, and a{' '}
            <em>negative scale</em>, used while it is over. The numbers are in the pump's own 0-255 steps; the
            line under each says what it means in %. Press (i) for what turning a value up or down does.
            A change applies straight away, also during a shot.
          </p>
        </div>
      )}

      {renderTermEditor('kp', 'Proportional (Kp)', localParams.kp)}
      {renderTermEditor('ki', 'Integral (Ki)', localParams.ki)}
      {renderTermEditor('kd', 'Derivative (Kd)', localParams.kd)}

      {invalid && (
        <div style={{ marginBottom: tokens.space.md }}>
          <Alert role="danger">
            Some fields do not hold a number. Fix them before saving — these gains go
            straight to a boiler's control loop.
          </Alert>
        </div>
      )}

      <div style={{ display: 'flex', gap: tokens.space.sm, justifyContent: 'flex-end' }}>
        <Button variant="secondary" onClick={onCancel}>
          Cancel
        </Button>
        <Button variant="primary" onClick={handleSave} disabled={invalid}>
          Save changes
        </Button>
      </div>
    </div>
  );
};
