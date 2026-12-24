#!/usr/bin/env node
// Runs `test:rust` and `test:rust:loopback` in parts, so that CI can run them side by side: the
// unit tests of the ade-core library, which are two parts themselves, and everything else.
//   node scripts/ci/rust-tests.mjs library|library-control|rest
//   node scripts/ci/rust-tests.mjs loopback-library|loopback-tasks|loopback-rest
// The targets come from Cargo's metadata, so a new test file or crate needs no entry here.
import { execFileSync, spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

const features = ["--features", "ade-core/sandbox"];
const loopbackFeatures = ["--features", "test-loopback,sandbox"];
const otherKinds = new Set(["bin", "test", "example", "bench", "custom-build"]);
// The library's tests in two parts, without the loopback and with it: every test whose path contains
// one of `paths` is in the part `chosen` and every other one in the part `others`, so a new test
// needs no entry. The paths are there for their time alone: with them each part takes about half.
const libraryParts = [
  { others: "library", chosen: "library-control", paths: ["ipc::control"] },
  {
    others: "loopback-library",
    chosen: "loopback-tasks",
    paths: ["tasks::", "ipc::control"],
  },
];
const splitLibrary = ({ others, chosen, paths }, args) => ({
  [others]: [
    [...args, "--lib", "--", ...paths.flatMap((path) => ["--skip", path])],
  ],
  [chosen]: [[...args, "--lib", "--", ...paths]],
});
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
  const [plainParts, loopbackParts] = libraryParts;
  return {
    // The packages without a library add no tests: they give the dependencies the features they
    // have in the whole workspace.
    ...splitLibrary(plainParts, [
      ...select([core, ...withoutLibrary]),
      ...features,
    ]),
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
    ...splitLibrary(loopbackParts, loopback),
    "loopback-rest": [
      [...loopback, ...named(core.targets)],
      [...loopback, "--doc"],
    ],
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
  const [part, ...extra] = process.argv.slice(2);
  if (extra.length || !Object.hasOwn(parts, part ?? "")) {
    console.error(`usage: rust-tests.mjs ${Object.keys(parts).join("|")}`);
    process.exit(64);
  }
  const split = libraryParts.find(({ others, chosen }) =>
    [others, chosen].includes(part),
  );
  if (split) requireWholeLibrary(parts, split);
  for (const args of parts[part]) {
    console.log(`cargo test --locked ${args.join(" ")}`);
    const { status } = spawnSync("cargo", ["test", "--locked", ...args], {
      stdio: "inherit",
    });
    if (status !== 0) process.exit(status ?? 1);
  }
}
