/** Local completion must never load a model or compete with an active agent. */
export function predictFromHistory(input: string, history: readonly string[]): string {
  if (!input || input.startsWith('*')) return '';
  const frequencies = new Map<string, number>();
  for (const command of history) {
    if (command.startsWith(input) && command.length > input.length) {
      frequencies.set(command, (frequencies.get(command) ?? 0) + 1);
    }
  }
  let result = '';
  let frequency = 0;
  for (const [command, count] of frequencies) {
    if (count > frequency) {
      result = command;
      frequency = count;
    }
  }
  return result;
}
