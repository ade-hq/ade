#!/usr/bin/env node
// Runs `test:rust` and `test:rust:loopback` in parts, so that CI can run them side by side: the
// unit tests of the ade-core library and everything else.
//   node scripts/ci/rust-tests.mjs library|library-control|library-control-rest|library-control-open-wait
//   node scripts/ci/rust-tests.mjs library-control-account-plan|library-standing|library-standing-stopped-work|rest
//   node scripts/ci/rust-tests.mjs loopback-library|loopback-tasks|loopback-open-wait|loopback-account-plan|loopback-standing|loopback-rest
// The Windows comparison collects a separate log and exit code for each workspace command.
//   node scripts/ci/rust-tests.mjs windows-core-library|windows-core-accounts|windows-workspace-targets|windows-workspace-libraries|windows-workspace-docs
//   node scripts/ci/rust-tests.mjs windows-loopback-other|windows-loopback-docs
// Each macOS library job writes its full and selected lists for comparison in `gate`:
//   node scripts/ci/rust-tests.mjs macos-workspace|macos-control|macos-loopback|macos-loopback-rest <list file>
//   node scripts/ci/rust-tests.mjs macos-loopback-targets
//   node scripts/ci/rust-tests.mjs macos-lists <folder of lists>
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
const accountPlan = "ipc::control::tests::account_plan::";
const standingPaths = [`${accountPlan}standing::`];
const controlAccountPlanPaths = [
  "dispatch_wake",
  "extra_usage",
  "failed_answers",
  "mail_wake",
  "paid_sign_in",
].map((module) => `${accountPlan}${module}::`);
const loopbackOpenWaitPaths = [
  "adopted_codex_recovery",
  "answer_letters",
  "choice",
  "codex_task_hook_wait",
  "introduction",
  "kept_reserve",
  "open_wait",
  "room_wakes",
  "shared_codex_home",
  "standing::limit_move",
  "viewed_tab",
  "window_close",
].map((module) => `${accountPlan}${module}::`);
const windowsLibrary = {
  others: "windows-core-library",
  chosen: "windows-core-accounts",
  paths: [...standingPaths, `${accountPlan}paid_sign_in::`],
};
// `paths` selects the tests in `chosen`, its second and third shares if present, and `standing`.
// `standingSplit` takes a subtree out of `standing`, which runs its complement.
// The rest run in `others`.
// `beside` names integration tests of ade-core that run after the part `others` and not in the rest,
// which took the longest. A target that is renamed is in the rest again.
const libraryParts = [
  {
    others: "library",
    chosen: "library-control",
    paths: ["ipc::control"],
    // Keep the combined selector for callers outside the Linux matrix.
    controlSplit: {
      rest: "library-control-rest",
      openWait: "library-control-open-wait",
      paths: loopbackOpenWaitPaths.filter(
        (path) => !path.startsWith(standingPaths[0]),
      ),
    },
    second: {
      name: "library-control-account-plan",
      paths: controlAccountPlanPaths,
    },
    standing: "library-standing",
    standingPaths,
    standingSplit: {
      name: "library-standing-stopped-work",
      path: `${accountPlan}standing::stopped_work::`,
    },
    beside: [],
  },
  {
    others: "loopback-library",
    chosen: "loopback-tasks",
    paths: ["tasks::", "ipc::control"],
    second: {
      name: "loopback-account-plan",
      paths: [...controlAccountPlanPaths, `${accountPlan}standing::restart::`],
    },
    third: {
      name: "loopback-open-wait",
      paths: loopbackOpenWaitPaths,
    },
    standing: "loopback-standing",
    standingPaths,
    beside: ["claude_adapter"],
  },
];
// On macOS these library tests use the loopback build. The rest use the workspace build.
// The account-plan fixtures use local IPC. The loopback WebSocket listener, notice-link capture,
// hook routing override, and fault injection are inactive in those fixtures. Both builds use
// the same payer, extra-charge, and move decisions. Linux and Windows cover both builds.
const macOSLoopbackPaths = [
  "git::tests::cleanup",
  "ipc::websocket",
  "ipc::control::tests::account_plan::paid_sign_in::",
];
const skipped = (paths) => paths.flatMap((path) => ["--skip", path]);
export const windowsLoopbackFilters = {
  rest: skipped(windowsLibrary.paths),
  standing: windowsLibrary.paths,
};
const isBeside = ({ beside }, { name, kind }) =>
  kind.includes("test") && beside.includes(name);
const shares = ({ second, third }) => [second, third].filter(Boolean);
const sharePaths = (parts) => shares(parts).flatMap(({ paths }) => paths);
const standingInShares = (parts) =>
  sharePaths(parts).filter((path) =>
    parts.standingPaths.some((standingPath) => path.startsWith(standingPath)),
  );
const standingFilter = (parts) => [
  ...parts.standingPaths,
  ...skipped(standingInShares(parts)),
  ...(parts.standingSplit ? skipped([parts.standingSplit.path]) : []),
];
const splitLibrary = (parts, args, core) => {
  const { others, chosen, controlSplit, standing, standingSplit, paths } =
    parts;
  const library = [...args, "--lib", "--"];
  const control = [
    ...library,
    ...paths,
    ...skipped([...parts.standingPaths, ...sharePaths(parts)]),
  ];
  const own = named(core.targets.filter((target) => isBeside(parts, target)));
  return {
    [others]: [
      [...library, ...skipped(paths)],
      ...(own.length ? [[...args, ...own]] : []),
    ],
    [chosen]: [control],
    ...(controlSplit
      ? {
          [controlSplit.rest]: [[...control, ...skipped(controlSplit.paths)]],
          [controlSplit.openWait]: [[...library, ...controlSplit.paths]],
        }
      : {}),
    ...Object.fromEntries(
      shares(parts).map((share) => [
        share.name,
        [[...library, ...share.paths]],
      ]),
    ),
    [standing]: [[...library, ...standingFilter(parts)]],
    ...(standingSplit
      ? { [standingSplit.name]: [[...library, standingSplit.path]] }
      : {}),
  };
};

const libraryPartNames = ({
  others,
  chosen,
  controlSplit,
  second,
  third,
  standing,
  standingSplit,
}) =>
  [
    others,
    ...(controlSplit ? [controlSplit.rest, controlSplit.openWait] : [chosen]),
    second?.name,
    third?.name,
    standing,
    standingSplit?.name,
  ].filter(Boolean);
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
  const [targets, docs] = workspaceRest(packages);
  const windowsLoopback = loopbackRest(core);
  if (windowsLoopback.length !== 2)
    throw new Error("Every Windows loopback command needs its own receipt");
  const [loopbackTargets, loopbackDocs] = windowsLoopback;
  const coreBuild = [...select([core, ...withoutLibrary]), ...features];
  const windowsCore = [...coreBuild, "--lib", "--no-fail-fast", "--"];
  const otherLibraries = [...select(libraries), "--lib"];
  return {
    // The packages without a library add no tests: they give the dependencies the features they
    // have in the whole workspace.
    ...splitLibrary(plainParts, coreBuild, core),
    rest: [
      ...workspaceRest(
        packages.map((one) => (one === core ? without(core, plainParts) : one)),
      ),
      // `--workspace --lib` would run the ade-core library here too.
      otherLibraries,
    ],
    ...splitLibrary(loopbackParts, coreWithLoopback, core),
    "loopback-rest": loopbackRest(without(core, loopbackParts)),
    [windowsLibrary.others]: [
      [...windowsCore, ...skipped(windowsLibrary.paths)],
    ],
    [windowsLibrary.chosen]: [[...windowsCore, ...windowsLibrary.paths]],
    "windows-workspace-targets": [[...targets, "--no-fail-fast"]],
    // Keep the desktop package selected so it still enables the platform's window feature.
    "windows-workspace-libraries": [
      [...select(others), "--lib", "--no-fail-fast"],
    ],
    "windows-workspace-docs": [[...docs, "--no-fail-fast"]],
    "windows-loopback-other": [[...loopbackTargets, "--no-fail-fast"]],
    "windows-loopback-docs": [[...loopbackDocs, "--no-fail-fast"]],
  };
}

// What each macOS job runs, by its part in native-jobs.mjs: the packages and features of `build`, of
// their libraries' tests those that `filter` leaves, and all of `rest`. Every command of a job names
// the same packages and features, so the job compiles once.
export function macOSTests({ packages }) {
  const [plain, loopback] = libraryParts;
  const workspace = ["--workspace", ...features];
  const onLoopback = [...macOSLoopbackPaths, ...loopback.standingPaths];
  return {
    workspace: {
      build: workspace,
      filter: skipped([...onLoopback, ...plain.paths]),
      rest: workspaceRest(packages),
    },
    control: {
      build: workspace,
      filter: [...plain.paths, ...skipped(onLoopback)],
      rest: [],
    },
    loopback: {
      build: coreWithLoopback,
      filter: loopback.standingPaths,
      rest: [],
    },
    "loopback-rest": {
      build: coreWithLoopback,
      filter: macOSLoopbackPaths,
      rest: [],
    },
  };
}

export function macOSLoopbackTargetCommands({ packages }) {
  const [targets, docs] = loopbackRest(coreOf(packages));
  return [
    ["test", "--locked", ...targets, "--no-fail-fast"],
    // The unqualified test build compiled this as an ordinary example executable.
    [
      "build",
      "--locked",
      ...coreWithLoopback,
      "--profile",
      "test",
      "--example",
      "scan-homes",
    ],
    ["test", "--locked", ...docs, "--no-fail-fast"],
  ];
}

// Refuses parts that do not run each test of the whole list once, and a part that runs none: a
// filter that no longer matches would leave all the time to the other part. `parts` gives the
// tests of each part by the part's name.
export function requireEachTestOnce(whole, parts) {
  const expected = new Set(whole);
  const runs = new Map(whole.map((name) => [name, 0]));
  for (const name of Object.values(parts).flat())
    runs.set(name, (runs.get(name) ?? 0) + 1);
  const problems = Object.entries({ "the whole list": whole, ...parts })
    .filter(([, tests]) => !tests.length)
    .map(([list]) => `no test in ${list}`);
  if (expected.size !== whole.length)
    problems.push("the whole list repeats a test");
  for (const [name, count] of runs) {
    if (!expected.has(name)) problems.push(`outside the whole list: ${name}`);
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
    .split(/\r?\n/)
    .filter((line) => line.endsWith(": test"))
    .map((line) => line.slice(0, -": test".length));
}

// Check every share against the unfiltered list from the binary that is about to run.
function requireWholeLibrary(commands, split) {
  // Keep Cargo’s listing-only Running lines out of the Windows test receipts.
  const names = (args) =>
    listed(split === windowsLibrary ? ["--quiet", ...args] : args);
  const parts = Object.fromEntries(
    libraryPartNames(split).map((part) => [part, names(commands[part][0])]),
  );
  const [library] = commands[split.others];
  const whole = names(library.slice(0, library.indexOf("--")));
  requireEachTestOnce(whole, parts);
  const chosen = whole.filter((name) =>
    split.paths.some((path) => name.includes(path)),
  ).length;
  console.log(
    `${whole.length} tests before splitting ${split.chosen}: ${whole.length - chosen} in ${split.others}, ${chosen} in ${split.chosen}`,
  );
  const counts = Object.entries(parts).map(
    ([part, tests]) => `${tests.length} in ${part}`,
  );
  console.log(`${whole.length} tests: ${counts.join(", ")}`);
}

function cargo(args) {
  console.log(`cargo ${args.join(" ")}`);
  return spawnSync("cargo", args, { stdio: "inherit" }).status ?? 1;
}

const cargoTest = (args) => cargo(["test", "--locked", ...args]);

// One red command does not hide the others.
async function runAll(commands, part, prefix = ["test", "--locked"]) {
  let failed = false;
  let incomplete = false;
  let ran = 0;
  let didNothing = 0;
  const reasons = [];
  const skipProblems = [];
  for (const args of commands) {
    const all = [...prefix, ...args];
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
  const [whole, ...selected] = libraryTests(tests[part].build, [
    [],
    ...macOSParts.map((name) => tests[name].filter),
  ]);
  const parts = Object.fromEntries(
    macOSParts.map((name, i) => [name, selected[i]]),
  );
  requireEachTestOnce(whole, parts);
  const run = parts[part];
  console.log(
    `${whole.length} library tests in this build: ${run.length} selected for ${part}`,
  );
  writeFileSync(file, JSON.stringify({ whole, run }));
}

function runMacOSTests(tests, part, file) {
  const { build, filter, rest } = tests[part];
  // Compile all targets together only on the machines that run them.
  const compiled = cargoTest([
    ...build,
    ...(rest.length ? [] : ["--lib"]),
    "--no-run",
  ]);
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

// A test unique to one build can be missed if its filter runs on the other build.
export function requireEveryMacOSTest(lists) {
  const run = new Set();
  const problems = [];
  for (const [part, { whole, run: own }] of Object.entries(lists)) {
    if (!whole.length || !own.length)
      problems.push(`no test in the list of the ${part} job`);
    const built = new Set(whole);
    for (const name of own) {
      if (!built.has(name))
        problems.push(`not built in the ${part} job: ${name}`);
      if (run.has(name)) problems.push(`run twice on macOS: ${name}`);
      run.add(name);
    }
  }
  for (const [part, { whole }] of Object.entries(lists)) {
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
  if (part === "verify-loopback-lists" && !rest.length) {
    const names = (filter) =>
      listed(["--quiet", ...coreWithLoopback, "--lib", "--", ...filter]);
    const whole = names([]);
    const standing = names(windowsLoopbackFilters.standing);
    const other = names(windowsLoopbackFilters.rest);
    requireEachTestOnce(whole, { standing, other });
    console.log(
      `${whole.length} loopback library tests: ${standing.length} in standing and paid sign-in, ${other.length} in the rest`,
    );
    return 0;
  }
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
  if (part === "macos-loopback-targets" && !rest.length)
    return runAll(
      macOSLoopbackTargetCommands(metadata),
      "macos-loopback-targets",
      [],
    );
  const parts = rustTestCommands(metadata);
  if (rest.length || !Object.hasOwn(parts, part ?? "")) {
    const macOS = macOSParts.map((name) => `macos-${name}`).join("|");
    console.error(
      [
        `usage: rust-tests.mjs ${Object.keys(parts).join("|")}`,
        `       rust-tests.mjs ${macOS} <list file>`,
        "       rust-tests.mjs macos-loopback-targets",
        "       rust-tests.mjs macos-lists <folder>",
        "       rust-tests.mjs verify-loopback-lists",
      ].join("\n"),
    );
    return 64;
  }
  const split = [...libraryParts, windowsLibrary].find(
    (parts) => parts.chosen === part || libraryPartNames(parts).includes(part),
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
