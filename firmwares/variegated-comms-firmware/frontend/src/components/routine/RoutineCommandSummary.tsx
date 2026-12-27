import { RoutineCommand } from '../../schemas/schemas';
import { useMachine } from '../../contexts/MachineContext';
import { getRoutineCommandSummary } from '../../utils/routineCommandText';

interface RoutineCommandSummaryProps {
  command: RoutineCommand;
}

export function RoutineCommandSummary({ command }: RoutineCommandSummaryProps) {
  const machine = useMachine();
  return <span>{getRoutineCommandSummary(command, machine.getBoilerName, machine.getGroupName, machine.getWaterTapName, machine.getSteamWandName)}</span>;
}
