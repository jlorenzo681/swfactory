// Spec: src/cli/SPEC.md — the command surface and, later, the run loop.

export const USAGE = `usage: swfactory <command> [options]

  init      detect a verify command, write swfactory.toml and .swfactory/
  run       drain the queue                 [--once] [--retry <task-id>]
  status    print the queue                 (read-only, always exit 0)`;

const COMMANDS = new Set(['init', 'run', 'status']);

/**
 * Returns the process exit code. Prints to stderr: stdout is reserved for
 * results, and no command produces one yet.
 */
export function main(argv: readonly string[]): number {
  const command = argv[0];

  if (command !== undefined && COMMANDS.has(command)) {
    process.stderr.write(`swfactory ${command}: not implemented yet\n`);
    return 2;
  }

  process.stderr.write(`${USAGE}\n`);
  return 2;
}
