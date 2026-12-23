#!/usr/bin/env node
// Runs `test:rust` and `test:rust:loopback` in parts, so that CI can run them side by side: the
// unit tests of the ade-core library, and everything else. With the loopback, the library's own
// tests are two parts.
//   node scripts/ci/rust-tests.mjs library|rest|loopback-library|loopback-tasks|loopback-rest
// The targets come from Cargo's metadata, so a new test file or crate needs no entry here.
import { execFileSync, spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

const features = ["--features", "ade-core/sandbox"];
const loopbackFeatures = ["--features", "test-loopback,sandbox"];
const otherKinds = new Set(["bin", "test", "example", "bench", "custom-build"]);
// Every test whose path contains this is in loopback-tasks and every other one in loopback-library,
// so a new test needs no entry. `tasks` takes about half of the library's test time.
const tasksModule = "tasks::";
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

export function rustTestCommands({ packages }) {
  const select = (chosen) => chosen.flatMap(({ name }) => ["-p", name]);
  const core = packages.find(({ name }) => name === "ade-core");
  const others = packages.filter((one) => one !== core);
  const libraries = others.filter(({ targets }) => targets.some(isLibrary));
  const withoutLibrary = others.filter((one) => !libraries.includes(one));
  const loopback = [...select([core]), ...loopbackFeatures];
  return {
    // The packages without a library add no tests: they give the dependencies the features they
    // have in the whole workspace.
    library: [[...select([core, ...withoutLibrary]), ...features, "--lib"]],
    rest: [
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
      // `--workspace --lib` would run the ade-core library here too.
      [...select(libraries), "--lib"],
    ],
    "loopback-library": [[...loopback, "--lib", "--", "--skip", tasksModule]],
    "loopback-tasks": [[...loopback, "--lib", "--", tasksModule]],
    "loopback-rest": [
      [...loopback, ...named(core.targets)],
      [...loopback, "--doc"],
    ],
  };
}

// The tests that none of the parts runs, and those that more than one runs.
export function compareParts(whole, parts) {
  if (!whole.length) throw new Error("the list of tests is empty");
  const runs = new Map(whole.map((name) => [name, 0]));
  for (const name of parts.flat()) runs.set(name, (runs.get(name) ?? 0) + 1);
  const names = (chosen) =>
    [...runs].filter(([, count]) => chosen(count)).map(([name]) => name);
  return {
    lost: names((count) => count === 0),
    doubled: names((count) => count > 1),
  };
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

// Both parts of the loopback library against the list without a filter, from the binary that is
// about to run.
function requireWholeLoopbackLibrary(parts) {
  const split = [parts["loopback-library"][0], parts["loopback-tasks"][0]];
  const whole = split[0].slice(0, split[0].indexOf("--"));
  const lists = split.map(listed);
  const all = listed(whole);
  const { lost, doubled } = compareParts(all, lists);
  console.log(
    `${all.length} tests: ${lists[0].length} in loopback-library, ${lists[1].length} in loopback-tasks`,
  );
  for (const name of lost) console.error(`in neither part: ${name}`);
  for (const name of doubled) console.error(`in both parts: ${name}`);
  if (lost.length || doubled.length) process.exit(1);
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const metadata = execFileSync(
    "cargo",
    ["metadata", "--locked", "--no-deps", "--format-version", "1"],
    { encoding: "utf8", maxBuffer: 64 * 1024 * 1024 },
  );
  const parts = rustTestCommands(JSON.parse(metadata));
  // PROBE ADE-584, never merged: one test in neither part, one in both.
  parts["loopback-library"][0].push(
    "--skip",
    "homes::codex_process::tests::only_the_recorded_native_process_is_admitted",
  );
  parts["loopback-tasks"][0].push(
    "git::tests::records_follow_worktrees_that_take_each_others_paths",
  );
  const [part, ...extra] = process.argv.slice(2);
  if (extra.length || !Object.hasOwn(parts, part ?? "")) {
    console.error(`usage: rust-tests.mjs ${Object.keys(parts).join("|")}`);
    process.exit(64);
  }
  if (part === "loopback-library" || part === "loopback-tasks")
    requireWholeLoopbackLibrary(parts);
  for (const args of parts[part]) {
    console.log(`cargo test --locked ${args.join(" ")}`);
    const { status } = spawnSync("cargo", ["test", "--locked", ...args], {
      stdio: "inherit",
    });
    if (status !== 0) process.exit(status ?? 1);
  }
}
