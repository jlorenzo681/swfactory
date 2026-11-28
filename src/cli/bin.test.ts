// Proves the wiring rather than the behaviour: the compiled bin runs, the
// shebang's interpreter is the one already running the test, stderr carries
// the message and stdout stays empty. Behaviour of each command is tested as
// each command lands. Spec: src/cli/SPEC.md
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { join } from 'node:path';
import { test } from 'node:test';

const BIN = join(process.cwd(), 'dist', 'bin', 'swfactory.js');

function run(...args: string[]) {
  return spawnSync(process.execPath, [BIN, ...args], { encoding: 'utf8' });
}

test('the bin exits 2 with usage on stderr and nothing on stdout', () => {
  const result = run();

  assert.equal(result.status, 2);
  assert.equal(result.stdout, '');
  assert.match(result.stderr, /usage: swfactory <command>/);
  assert.match(result.stderr, /\binit\b/);
  assert.match(result.stderr, /\brun\b/);
  assert.match(result.stderr, /\bstatus\b/);
});

test('a known command is not implemented yet', () => {
  const result = run('status');

  assert.equal(result.status, 2);
  assert.equal(result.stdout, '');
  assert.match(result.stderr, /swfactory status: not implemented yet/);
});

test('an unknown command prints usage, never a stack trace', () => {
  const result = run('deploy');

  assert.equal(result.status, 2);
  assert.match(result.stderr, /usage: swfactory <command>/);
  assert.doesNotMatch(result.stderr, /\bat .*\.js:\d+/);
});
