// ADE-86: test runners refuse to run on the owner's workstation.
//
// The workstation carries the marker file ~/.config/ade/no-local-tests, made by hand outside this
// repository. With the marker present and CI unset, the Vitest and Playwright configs call
// `guardLocalTests` and the run stops with one line on stderr and exit code 2. Machines without
// the marker (CI runners, other people's machines) are not affected. scripts/local-test-guard.sh
// is the twin for the e2e shell scripts and for the cargo test runner, with the same rules.
//
// Escape: ADE_ALLOW_LOCAL_MEASURE=<path of one script> lets one task-approved measurement run.
// For Vitest and Playwright it must equal the one test file named on the command line; anything
// else, including an option this file does not know to take a value, still refuses. A run the
// escape allowed exports ADE_LOCAL_TEST_GUARD_PASSED so that the Playwright workers, which load
// the config again with another command line, and the commands a measurement script starts pass.
import { existsSync, realpathSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

const MARKER = ".config/ade/no-local-tests";

// Options that take the next argument as their value; the other options take none.
const VALUE_OPTIONS = {
  vitest: [
    "-c",
    "--config",
    "-r",
    "--root",
    "--dir",
    "--reporter",
    "--outputFile",
    "--pool",
    "-t",
    "--testNamePattern",
    "--project",
    "--mode",
    "--environment",
    "--shard",
    "--retry",
    "--bail",
    "--maxWorkers",
    "--minWorkers",
    "--maxConcurrency",
    "--testTimeout",
    "--hookTimeout",
    "--exclude",
  ],
  playwright: [
    "-c",
    "--config",
    "-g",
    "--grep",
    "--grep-invert",
    "-j",
    "--workers",
    "--project",
    "--reporter",
    "--retries",
    "--timeout",
    "--output",
    "--shard",
    "--max-failures",
    "--repeat-each",
    "--trace",
    "--tsconfig",
    "--global-timeout",
    "--test-list",
    "--test-list-invert",
  ],
};

// The command that holds the test files: `vitest run <files>`, `playwright test <files>`.
const SUBCOMMANDS = { vitest: "run", playwright: "test" };

/** The arguments that are neither options nor option values, without the subcommand. */
export function fileArguments(kind, args) {
  const valued = new Set(VALUE_OPTIONS[kind]);
  const found = [];
  for (let at = 0; at < args.length; at++) {
    const arg = args[at];
    if (arg === "--") {
      found.push(...args.slice(at + 1));
      break;
    }
    if (arg.startsWith("-") && arg !== "-") {
      if (valued.has(arg)) at++;
      continue;
    }
    found.push(arg);
  }
  return found[0] === SUBCOMMANDS[kind] ? found.slice(1) : found;
}

function real(path) {
  const absolute = resolve(path);
  try {
    return realpathSync(absolute);
  } catch {
    return absolute;
  }
}

/**
 * Stops the process unless it may run tests here. `kind` is "vitest" or "playwright"; `args` is
 * the command line after the program, which is process.argv.slice(2) in the main process.
 */
export function guardLocalTests(
  kind,
  args = process.argv.slice(2),
  env = process.env,
) {
  if (env.CI) return;
  if (!existsSync(join(homedir(), MARKER))) return;
  const allowed = env.ADE_ALLOW_LOCAL_MEASURE;
  if (allowed && env.ADE_LOCAL_TEST_GUARD_PASSED === allowed) return;
  if (allowed) {
    const files = fileArguments(kind, args);
    const [file] = files;
    if (
      files.length === 1 &&
      file !== undefined &&
      real(file) === real(allowed)
    ) {
      env.ADE_LOCAL_TEST_GUARD_PASSED = allowed;
      process.stderr.write(
        `ade-local-test-guard: ${kind} allowed by ADE_ALLOW_LOCAL_MEASURE=${real(allowed)}\n`,
      );
      return;
    }
  }
  process.stderr.write(
    `ade-local-test-guard: refused ${kind}: tests do not run on this workstation (marker ~/${MARKER}); they run in CI. ` +
      `A measurement the task approves runs as ADE_ALLOW_LOCAL_MEASURE=<its one script or test file> with that file alone.\n`,
  );
  process.exit(2);
}
