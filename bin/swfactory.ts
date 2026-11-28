#!/usr/bin/env node
// Entry point only: argument parsing lives in src/cli, per src/cli/SPEC.md.
import { main } from '../src/cli/index.js';

process.exitCode = main(process.argv.slice(2));
