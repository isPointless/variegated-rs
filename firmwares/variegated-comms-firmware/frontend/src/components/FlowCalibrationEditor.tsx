import { useState } from 'preact/hooks';
import { Alert, Button, Field, TextInput, tokens } from '@variegated-coffee/ui';

/**
 * The meter's figure on a machine nobody has calibrated: 2.79 pulses per ml.
 *
 * Hand-mirrored from `FLOW_METER_CALIBRATION` in the GS3 firmware's `main.rs`, like the other
 * constants the schema exporter does not emit.
 */
export const FLOW_METER_DEFAULT_PULSES_PER_LITER = 2790;

interface FlowCalibrationEditorProps {
  /** As stored; `null` is the firmware's figure. */
  pulsesPerLiter: number | null;
  onSave: (pulsesPerLiter: number | null) => void;
  onCancel: () => void;
}

const RUNS = 3;

type Run = { machine: string; scale: string };

/** A positive number, or nothing. */
const parse = (text: string): number | null => {
  const value = Number.parseFloat(text.trim().replace(',', '.'));
  return Number.isFinite(value) && value > 0 ? value : null;
};

/**
 * Calibrate the flow meter with a scale: what the machine says went through, against what the
 * scale weighed.
 *
 * Water leaving the group weighs what entered cold through the meter, where a gram is a
 * millilitre, so grams need no correction. Each run is measured with the calibration in force
 * when it was pulled, and the new figure scales that one.
 */
export function FlowCalibrationEditor({ pulsesPerLiter, onSave, onCancel }: FlowCalibrationEditorProps) {
  const current = pulsesPerLiter ?? FLOW_METER_DEFAULT_PULSES_PER_LITER;
  const [runs, setRuns] = useState<Run[]>(() => Array.from({ length: RUNS }, () => ({ machine: '', scale: '' })));

  const complete = runs
    .map((run) => ({ machine: parse(run.machine), scale: parse(run.scale) }))
    .filter((run): run is { machine: number; scale: number } => run.machine !== null && run.scale !== null);

  // Totals rather than a mean of ratios, so a longer run counts for more than a short one.
  const machineTotal = complete.reduce((sum, run) => sum + run.machine, 0);
  const scaleTotal = complete.reduce((sum, run) => sum + run.scale, 0);
  const ratio = complete.length > 0 ? machineTotal / scaleTotal : null;
  const proposed = ratio === null ? null : Math.round(current * ratio);
  const offPercent = ratio === null ? null : (ratio - 1) * 100;

  const setRun = (index: number, field: keyof Run, value: string) =>
    setRuns((previous) => previous.map((run, i) => (i === index ? { ...run, [field]: value } : run)));

  const input = (index: number, field: keyof Run, label: string, unit: string) => (
    <Field label={label} unit={unit}>
      {(control) => (
        <TextInput
          {...control}
          numeric
          value={runs[index][field]}
          onInput={(value) => setRun(index, field, value)}
        />
      )}
    </Field>
  );

  return (
    <div>
      <h3 style={{ marginTop: 0, marginBottom: tokens.space.md }}>Flow meter calibration</h3>

      <div style={{ marginBottom: tokens.space.md, fontSize: '0.9rem', lineHeight: 1.45, color: tokens.color.inkMuted }}>
        <p style={{ marginTop: 0 }}>
          Now: <strong>{current}</strong> pulses per litre
          {pulsesPerLiter === null ? ' (the firmware’s figure, never calibrated)' : ''}.
        </p>
        <ol style={{ marginTop: 0, paddingLeft: '1.2rem' }}>
          <li>Machine hot. Take the portafilter out and put a big cup on the scale under the group. Tare.</li>
          <li>Press the brew button and let it run about 30 s, more than 100 g.</li>
          <li>Stop. When it has stopped dripping, write down the ml the machine shows and the grams on the scale.</li>
        </ol>
        <p style={{ marginBottom: 0 }}>One run is enough; more are averaged.</p>
      </div>

      {runs.map((_, index) => (
        <div
          key={index}
          style={{
            display: 'grid',
            gridTemplateColumns: 'auto 1fr 1fr',
            gap: tokens.space.sm,
            alignItems: 'end',
            marginBottom: tokens.space.sm,
          }}
        >
          <span style={{ paddingBottom: tokens.space.sm, color: tokens.color.inkMuted }}>Run {index + 1}</span>
          {input(index, 'machine', 'Machine says', 'ml')}
          {input(index, 'scale', 'Scale says', 'g')}
        </div>
      ))}

      <div style={{ margin: `${tokens.space.md} 0` }}>
        {proposed === null || offPercent === null ? (
          <Alert role="info">Fill in both numbers of at least one run.</Alert>
        ) : (
          <Alert role={Math.abs(offPercent) < 1 ? 'ok' : 'info'}>
            The machine counts {Math.abs(offPercent).toFixed(1)} % {offPercent >= 0 ? 'too much' : 'too little'}
            {' '}over {complete.length} run{complete.length > 1 ? 's' : ''}. New calibration:{' '}
            <strong>{proposed}</strong> pulses per litre.
          </Alert>
        )}
      </div>

      <div style={{ display: 'flex', gap: tokens.space.sm, justifyContent: 'flex-end', flexWrap: 'wrap' }}>
        <Button variant="secondary" onClick={onCancel}>
          Cancel
        </Button>
        <Button variant="secondary" onClick={() => onSave(null)} disabled={pulsesPerLiter === null}>
          Back to the firmware’s figure
        </Button>
        <Button variant="primary" onClick={() => proposed !== null && onSave(proposed)} disabled={proposed === null}>
          {proposed === null ? 'Save' : `Save ${proposed}`}
        </Button>
      </div>
    </div>
  );
}
