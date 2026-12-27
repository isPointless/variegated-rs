#!/usr/bin/env tsx
/**
 * The web page against shots the machine made itself (`fixtures/machine_shots`).
 *
 * - Every command and exit in them has a readable line, and opens in the editor as what it is.
 * - Moving and deleting steps keeps every jump pointing at the step it meant.
 */
import assert from 'node:assert/strict';
import { readFileSync } from 'fs';
import { deserialize, serialize, seq } from '@variegated-coffee/serde-postcard-ts';
import { RoutineSchema, type Routine, type RoutineStep } from '../src/schemas/schemas';
import { commandFrom, fieldsOf } from '../src/utils/routineCommandFields';
import { getRoutineCommandSummary } from '../src/utils/routineCommandText';
import { formatExitCondition } from '../src/utils/exitConditionFormatter';
import { formatCommand } from '../src/utils/commandFormatter';
import { removeStep, swapWithNext } from '../src/utils/stepOrder';

const bytes = new Uint8Array(readFileSync(new URL('../fixtures/machine_shots.bin', import.meta.url)));
const schema = seq(RoutineSchema);
const shots = deserialize(schema, bytes).value as Routine[];

// Opened in the editor and saved again without a change, command by command.
const saved = shots.map((shot) => ({
  ...shot,
  steps: shot.steps.map((step) => ({
    ...step,
    entry_command: step.entry_command.map((command) => commandFrom(command.type, fieldsOf(command))),
  })),
}));
assert.deepEqual(Buffer.from(serialize(schema, saved)), Buffer.from(bytes));

for (const shot of shots) {
  for (const step of shot.steps) {
    for (const command of step.entry_command) {
      for (const text of [getRoutineCommandSummary(command), formatCommand(command)]) {
        assert.doesNotMatch(text, /unknown|undefined|\?/i, command.type);
      }
    }
    for (const exit of step.exits) {
      assert.doesNotMatch(formatExitCondition(exit), /unknown|undefined/i);
    }
  }
}

/** A shot of named steps. `go` is where each one's only exit leads. */
const shot = (...go: (number | 'next' | 'end')[]): RoutineStep[] =>
  go.map((to, i) => ({
    description: `s${i}`,
    entry_command: i === 0 ? [{ type: 'SetGroupOff', value: 0 }, { type: 'StartBrewing', value: 0 }] : [],
    exits: [
      {
        condition: { type: 'Always' },
        then: to === 'next' ? { type: 'NextStep' } : to === 'end' ? { type: 'Finished' } : { type: 'JumpToStep', value: to },
        description: null,
      },
    ],
  }));
const show = (steps: RoutineStep[]) =>
  steps
    .map((step) => {
      const then = step.exits[0].then;
      const starts = step.entry_command.some((c) => c.type === 'StartBrewing') ? '*' : '';
      return `${step.description}${starts}>${then.type === 'JumpToStep' ? then.value : then.type === 'NextStep' ? 'next' : 'end'}`;
    })
    .join(' ');

assert.equal(show(removeStep(shot(3, 'next', 'next', 'end'), 1)), 's0*>2 s2>next s3>end');
assert.equal(show(removeStep(shot(2, 'next', 'next', 'end'), 2)), 's0*>2 s1>next s3>end');
assert.equal(show(removeStep(shot(2, 'next', 'end'), 2)), 's0*>end s1>end');
assert.equal(show(removeStep(shot(2, 'next', 'end'), 1)), 's0*>next s2>end');
assert.equal(show(removeStep(shot('next', 'end'), 0)), 's1*>end');
assert.equal(show(swapWithNext(shot(3, 'next', 'next', 'end'), 1)), 's0*>3 s2>next s1>next s3>end');
assert.equal(show(swapWithNext(shot(2, 'next', 'next', 'end'), 2)), 's0*>3 s1>next s3>end s2>end');
assert.equal(show(swapWithNext(shot('next', 'next', 'end'), 0)), 's1*>next s0>next s2>end');
assert.equal(show(swapWithNext(shot('next', 'end'), 1)), show(shot('next', 'end')));

console.log(`${shots.length} machine-made shots survive the editor, and steps can be moved and deleted`);
