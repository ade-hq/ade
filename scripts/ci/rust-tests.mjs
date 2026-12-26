#!/usr/bin/env node
// Runs `test:rust` and `test:rust:loopback` in parts, so that CI can run them side by side: the
// unit tests of the ade-core library, which are two parts themselves, and everything else.
//   node scripts/ci/rust-tests.mjs library|library-control|rest
//   node scripts/ci/rust-tests.mjs loopback-library|loopback-tasks|loopback-rest
// The two macOS jobs run them whole but for the libraries' tests, which they share; each writes
// its list of these to a file, and `gate` compares the two lists:
//   node scripts/ci/rust-tests.mjs macos-workspace|macos-loopback <list file>
//   node scripts/ci/rust-tests.mjs macos-lists <folder of both lists>
// The targets come from Cargo's metadata, so a new test file or crate needs no entry here.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { once } from "node:events";
import {
  appendFileSync,
  existsSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { macOSParts } from "./native-jobs.mjs";
import { linesOf, outcomesOf, programsOf } from "./windows-report.mjs";

const features = ["--features", "ade-core/sandbox"];
const loopbackFeatures = ["--features", "test-loopback,sandbox"];
const coreWithLoopback = ["-p", "ade-core", ...loopbackFeatures];
const otherKinds = new Set(["bin", "test", "example", "bench", "custom-build"]);
// The library's tests in two parts, without the loopback and with it: every test whose path contains
// one of `paths` is in the part `chosen` and every other one in the part `others`, so a new test
// needs no entry. The paths are there for their time alone: with them each part takes about half.
// `beside` names integration tests of ade-core that run after the part `others` and not in the rest,
// which took the longest. A target that is renamed is in the rest again.
const libraryParts = [
  {
    others: "library",
    chosen: "library-control",
    paths: ["ipc::control"],
    beside: ["claude_adapter"],
  },
  {
    others: "loopback-library",
    chosen: "loopback-tasks",
    paths: ["tasks::", "ipc::control"],
    beside: ["claude_adapter", "ade_cli"],
  },
];
// On macOS these run with the loopback alone, and every other library test without it, in the build
// closer to the released one. `git::tests::cleanup` starts no core and reaches no code that the
// loopback changes; `ipc::websocket` exists only with it. Linux runs both builds whole.
const macOSLoopbackPaths = ["git::tests::cleanup", "ipc::websocket"];
const skipped = (paths) => paths.flatMap((path) => ["--skip", path]);
const isBeside = ({ beside }, { name, kind }) =>
  kind.includes("test") && beside.includes(name);
const splitLibrary = (parts, args, core) => {
  const { others, chosen, paths } = parts;
  const own = named(core.targets.filter((target) => isBeside(parts, target)));
  return {
    [others]: [
      [...args, "--lib", "--", ...skipped(paths)],
      ...(own.length ? [[...args, ...own]] : []),
    ],
    [chosen]: [[...args, "--lib", "--", ...paths]],
  };
};
const isLibrary = ({ kind }) => !kind.some((name) => otherKinds.has(name));
const needsLoopback = (target) =>
  target["required-features"]?.includes("test-loopback");

// The binaries and integration tests by name: `--tests` would take the libraries along. Cargo
// refuses a named target whose features are missing, so none is left out silently.
function named(targets) {
  const flags = targets
    .filter(({ test }) => test)
    .flatMap(({ name, kind }) =>
      ["bin", "test"]
        .filter((flag) => kind.includes(flag))
        .map((flag) => `--${flag}=${name}`),
    );
  return [...new Set(flags)];
}

// Everything but the libraries' unit tests, with the features of the whole workspace, and the same
// of ade-core with the loopback.
const workspaceRest = (packages) => [
  [
    "--workspace",
    ...features,
    ...named(
      packages
        .flatMap(({ targets }) => targets)
        .filter((target) => !needsLoopback(target)),
    ),
  ],
  ["--workspace", ...features, "--doc"],
];
const loopbackRest = ({ targets }) => [
  [...coreWithLoopback, ...named(targets)],
  [...coreWithLoopback, "--doc"],
];
const coreOf = (packages) => packages.find(({ name }) => name === "ade-core");
const without = (core, parts) => ({
  ...core,
  targets: core.targets.filter((target) => !isBeside(parts, target)),
});

export function rustTestCommands({ packages }) {
  const select = (chosen) => chosen.flatMap(({ name }) => ["-p", name]);
  const core = coreOf(packages);
  const others = packages.filter((one) => one !== core);
  const libraries = others.filter(({ targets }) => targets.some(isLibrary));
  const withoutLibrary = others.filter((one) => !libraries.includes(one));
  const [plainParts, loopbackParts] = libraryParts;
  return {
    // The packages without a library add no tests: they give the dependencies the features they
    // have in the whole workspace.
    ...splitLibrary(
      plainParts,
      [...select([core, ...withoutLibrary]), ...features],
      core,
    ),
    rest: [
      ...workspaceRest(
        packages.map((one) => (one === core ? without(core, plainParts) : one)),
      ),
      // `--workspace --lib` would run the ade-core library here too.
      [...select(libraries), "--lib"],
    ],
    ...splitLibrary(loopbackParts, coreWithLoopback, core),
    "loopback-rest": loopbackRest(without(core, loopbackParts)),
  };
}

// What each macOS job runs, by its part in native-jobs.mjs: the packages and features of `build`, of
// their libraries' tests those that `filter` leaves, and all of `rest`. Every command of a job names
// the same packages and features, so the job compiles once.
export function macOSTests({ packages }) {
  return {
    workspace: {
      build: ["--workspace", ...features],
      filter: skipped(macOSLoopbackPaths),
      rest: workspaceRest(packages),
    },
    loopback: {
      build: coreWithLoopback,
      filter: macOSLoopbackPaths,
      rest: loopbackRest(coreOf(packages)),
    },
  };
}

// Refuses parts that do not run each test of the whole list once, and a part that runs none: a
// filter that no longer matches would leave all the time to the other part. `parts` gives the
// tests of each part by the part's name.
export function requireEachTestOnce(whole, parts) {
  const runs = new Map(whole.map((name) => [name, 0]));
  for (const name of Object.values(parts).flat())
    runs.set(name, (runs.get(name) ?? 0) + 1);
  const problems = Object.entries({ "the whole list": whole, ...parts })
    .filter(([, tests]) => !tests.length)
    .map(([list]) => `no test in ${list}`);
  for (const [name, count] of runs) {
    if (count === 0) problems.push(`in neither part: ${name}`);
    if (count > 1) problems.push(`in both parts: ${name}`);
  }
  if (problems.length) throw new Error(problems.join("\n"));
}

// The names a test binary lists for these arguments, without running a test.
function listed(args) {
  const list = args.includes("--") ? args : [...args, "--"];
  return execFileSync(
    "cargo",
    ["test", "--locked", ...list, "--list", "--format", "terse"],
    {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
      stdio: ["ignore", "pipe", "inherit"],
    },
  )
    .split("\n")
    .filter((line) => line.endsWith(": test"))
    .map((line) => line.slice(0, -": test".length));
}

// Both parts of the library against the list without a filter, from the binary that is about to
// run.
function requireWholeLibrary(commands, { others, chosen }) {
  const parts = Object.fromEntries(
    [others, chosen].map((part) => [part, listed(commands[part][0])]),
  );
  const [library] = commands[others];
  const whole = listed(library.slice(0, library.indexOf("--")));
  const counts = Object.entries(parts).map(
    ([part, tests]) => `${tests.length} in ${part}`,
  );
  console.log(`${whole.length} tests: ${counts.join(", ")}`);
  requireEachTestOnce(whole, parts);
}

function cargoTest(args) {
  const all = ["test", "--locked", ...args];
  console.log(`cargo ${all.join(" ")}`);
  return spawnSync("cargo", all, { stdio: "inherit" }).status ?? 1;
}

// One red command does not hide the others.
async function runAll(commands, part) {
  let failed = false;
  let incomplete = false;
  let ran = 0;
  let didNothing = 0;
  const reasons = [];
  const skipProblems = [];
  for (const args of commands) {
    const all = ["test", "--locked", ...args];
    console.log(`cargo ${all.join(" ")}`);
    // Keep the Cargo program headers, libtest results and raw skip records in
    // their original order, including when they arrive in the same write.
    const child = spawn(
      "bash",
      ["-c", 'exec cargo "$@" 2>&1', "cargo", ...all],
      {
        stdio: ["inherit", "pipe", "inherit"],
      },
    );
    const output = [];
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (chunk) => {
      output.push(chunk);
      process.stdout.write(chunk);
    });
    let code;
    try {
      [code] = await once(child, "close");
    } catch (error) {
      console.error(error.message);
    }
    failed ||= code !== 0;
    const programs = programsOf(linesOf(output.join("")));
    incomplete ||=
      code !== 0 && (!programs.length || !args.includes("--no-fail-fast"));
    for (const program of programs) {
      const result = outcomesOf(program);
      if (program.some((line) => /^running \d+ tests?$/.test(line)))
        incomplete ||= !result.complete;
      ran += result.ran;
      didNothing += result.left.size;
      if (result.skipProblem)
        skipProblems.push(`${program[0].trim()}: ${result.skipProblem}`);
      for (const [name, reason] of result.left)
        reasons.push(`${program[0].trim()}: ${name}: ${reason}`);
    }
  }
  const summary = [
    `### Rust tests (${part})`,
    "",
    skipProblems.length
      ? "Ran and did nothing counts are unknown."
      : `${ran} ran, ${didNothing} did nothing here${incomplete ? " (count incomplete)" : ""}.`,
    ...(skipProblems.length
      ? ["", ...skipProblems.map((problem) => `- ${problem}`)]
      : []),
    ...(reasons.length ? ["", "~~~text", ...reasons, "~~~"] : []),
  ].join("\n");
  console.log(summary);
  if (process.env.GITHUB_STEP_SUMMARY)
    appendFileSync(process.env.GITHUB_STEP_SUMMARY, `${summary}\n`);
  return failed ? 1 : 0;
}

// The library tests of a build that each of `filters` leaves, every one under the name of its
// library, from the binaries that are about to run.
function libraryTests(build, filters) {
  const output = { encoding: "utf8", maxBuffer: 256 * 1024 * 1024 };
  const binaries = execFileSync(
    "cargo",
    [
      "test",
      "--locked",
      ...build,
      "--lib",
      "--no-run",
      "--message-format=json-render-diagnostics",
    ],
    { ...output, stdio: ["ignore", "pipe", "inherit"] },
  )
    .split("\n")
    .filter(Boolean)
    .map((line) => JSON.parse(line))
    .filter(({ executable, profile }) => executable && profile?.test);
  return filters.map((filter) =>
    binaries.flatMap(({ executable, target }) =>
      execFileSync(
        executable,
        [...filter, "--list", "--format", "terse"],
        output,
      )
        .split("\n")
        .filter((line) => line.endsWith(": test"))
        .map((line) => `${target.name}::${line.slice(0, -": test".length)}`),
    ),
  );
}

// Checks one macOS job's share of the library tests before they run, and keeps the list for `gate`.
function listMacOSTests(tests, part, file) {
  const other = macOSParts.find((name) => name !== part);
  const [whole, run, left] = libraryTests(tests[part].build, [
    [],
    tests[part].filter,
    tests[other].filter,
  ]);
  console.log(
    `${whole.length} library tests in this build: ${run.length} selected here, ${left.length} selected for the ${other} job`,
  );
  requireEachTestOnce(whole, { [part]: run, [other]: left });
  writeFileSync(file, JSON.stringify({ whole, run }));
}

function runMacOSTests(tests, part, file) {
  const { build, filter, rest } = tests[part];
  // All targets at once compile faster than the libraries first.
  const compiled = cargoTest([...build, "--no-run"]);
  if (compiled !== 0) return compiled;
  listMacOSTests(tests, part, file);
  return runAll(
    [
      [...build, "--lib", "--no-fail-fast", "--", ...filter],
      ...rest.map((args) => [...args, "--no-fail-fast"]),
    ],
    `macos-${part}`,
  );
}

// Refuses library tests that no macOS job runs. Each job can check only its own build: a test that
// exists in one build alone, in a path left to the other job, shows only when both lists are
// compared.
export function requireEveryMacOSTest(lists) {
  const run = new Set(Object.values(lists).flatMap((list) => list.run));
  const problems = [];
  for (const [part, { whole, run: own }] of Object.entries(lists)) {
    if (!whole.length || !own.length)
      problems.push(`no test in the list of the ${part} job`);
    for (const name of whole)
      if (!run.has(name))
        problems.push(`built in the ${part} job, run in no macOS job: ${name}`);
  }
  if (problems.length) throw new Error(problems.join("\n"));
  return run.size;
}

export const macOSListName = (part) => `ade-macos-tests-${part}`;

function readMacOSLists(directory) {
  const files = macOSParts.map((part) => [
    part,
    join(directory, macOSListName(part), "macos-tests.json"),
  ]);
  const missing = files.filter(([, file]) => !existsSync(file));
  if (missing.length)
    throw new Error(
      `Missing macOS test lists: ${missing.map(([part]) => macOSListName(part)).join(", ")}`,
    );
  return Object.fromEntries(
    files.map(([part, file]) => [part, JSON.parse(readFileSync(file, "utf8"))]),
  );
}

function main([part, ...rest]) {
  if (part === "macos-lists" && rest.length === 1) {
    const lists = readMacOSLists(rest[0]);
    console.log(
      `${requireEveryMacOSTest(lists)} library tests selected across the macOS jobs`,
    );
    return 0;
  }
  const metadata = JSON.parse(
    execFileSync(
      "cargo",
      ["metadata", "--locked", "--no-deps", "--format-version", "1"],
      { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
    ),
  );
  const macOSPart = macOSParts.find((name) => part === `macos-${name}`);
  if (macOSPart && rest.length === 1)
    return runMacOSTests(macOSTests(metadata), macOSPart, rest[0]);
  const parts = rustTestCommands(metadata);
  if (rest.length || !Object.hasOwn(parts, part ?? "")) {
    const macOS = macOSParts.map((name) => `macos-${name}`).join("|");
    console.error(
      [
        `usage: rust-tests.mjs ${Object.keys(parts).join("|")}`,
        `       rust-tests.mjs ${macOS} <list file>`,
        "       rust-tests.mjs macos-lists <folder>",
      ].join("\n"),
    );
    return 64;
  }
  const split = libraryParts.find(({ others, chosen }) =>
    [others, chosen].includes(part),
  );
  if (split) {
    const [library, beside] = parts[part];
    // Together they compile faster than one after the other.
    const compiled = beside
      ? cargoTest([
          ...library.slice(0, library.indexOf("--")),
          ...beside.filter((arg) => arg.startsWith("--test=")),
          "--no-run",
        ])
      : 0;
    if (compiled !== 0) return compiled;
    requireWholeLibrary(parts, split);
  }
  return runAll(parts[part], part);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href)
  process.exitCode = await main(process.argv.slice(2));
