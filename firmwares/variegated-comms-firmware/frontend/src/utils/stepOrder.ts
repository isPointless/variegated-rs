import { RoutineCommand, RoutineExit, RoutineStep } from '../schemas/schemas';

/**
 * Moving and deleting steps without breaking the shot.
 *
 * Exits name a step by its number, so every number has to follow the step it meant. The shots
 * made on the machine lean on that: an amount that ends a later step is also an exit of the steps
 * before it, straight to where that later step goes.
 *
 * Two more things hold after every change:
 * - The last step never goes to "the next step", because there is none.
 * - The first step is the one that starts the brew, whichever step that is now.
 */

/** Swap a step with the one after it. */
export function swapWithNext(steps: RoutineStep[], index: number): RoutineStep[] {
  if (index < 0 || index + 1 >= steps.length) return steps;
  const order = steps.map((_, i) => i);
  [order[index], order[index + 1]] = [order[index + 1], order[index]];
  return arrange(steps, order);
}

/** Take a step out. A jump to it goes to the step that came after it. */
export function removeStep(steps: RoutineStep[], index: number): RoutineStep[] {
  return arrange(
    steps,
    steps.map((_, i) => i).filter((i) => i !== index)
  );
}

/** The steps in a new order, given as their old numbers. Numbers left out are deleted. */
function arrange(steps: RoutineStep[], order: number[]): RoutineStep[] {
  const newNumber = (old: number): number => {
    // The first one at or after it that is still there; past the end when there is none.
    for (let i = old; i < steps.length; i++) {
      const at = order.indexOf(i);
      if (at !== -1) return at;
    }
    return order.length;
  };

  const arranged = order.map((old, number) => ({
    ...steps[old],
    exits: steps[old].exits.map((exit) => follow(exit, number, order.length, newNumber)),
  }));
  return startWithFirst(steps, arranged);
}

function follow(
  exit: RoutineExit,
  number: number,
  count: number,
  newNumber: (old: number) => number
): RoutineExit {
  if (exit.then.type === 'Finished') return exit;
  const target = exit.then.type === 'JumpToStep' ? newNumber(exit.then.value) : number + 1;
  if (target >= count) return { ...exit, then: { type: 'Finished' } };
  if (target === number + 1) return { ...exit, then: { type: 'NextStep' } };
  return { ...exit, then: { type: 'JumpToStep', value: target } };
}

/** What only the first step of a shot does: zero the scale and open the group. */
const startsShot = (command: RoutineCommand): boolean =>
  command.type === 'StartBrewing' || command.type === 'TareGroupScale';

function startWithFirst(before: RoutineStep[], after: RoutineStep[]): RoutineStep[] {
  const starting = before[0]?.entry_command.filter(startsShot) ?? [];
  if (
    after.length === 0 ||
    !starting.some((command) => command.type === 'StartBrewing') ||
    after[0].entry_command.some((command) => command.type === 'StartBrewing')
  ) {
    return after;
  }
  const oldFirst = before[0].entry_command;
  return after.map((step, i) => {
    if (i === 0) return { ...step, entry_command: [...step.entry_command, ...starting] };
    // Not twice, where the old first step is still in the shot.
    const wasFirst = step.entry_command === oldFirst;
    return wasFirst
      ? { ...step, entry_command: step.entry_command.filter((command) => !startsShot(command)) }
      : step;
  });
}
