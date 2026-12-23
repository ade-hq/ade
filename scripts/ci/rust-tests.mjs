#!/usr/bin/env node
// Runs `test:rust` and `test:rust:loopback` in two parts each, so that CI can run them side by
// side: the unit tests of the ade-core library, and everything else.
//   node scripts/ci/rust-tests.mjs library|rest|loopback-library|loopback-rest
// The targets come from Cargo's metadata, so a new test file or crate needs no entry here.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

const features = ["--features", "ade-core/sandbox"];
const loopbackFeatures = ["--features", "test-loopback,sandbox"];
const otherKinds = new Set(["bin", "test", "example", "bench", "custom-build"]);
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
    "loopback-library": [[...loopback, "--lib"]],
    "loopback-rest": [
      [...loopback, ...named(core.targets)],
      [...loopback, "--doc"],
    ],
  };
}

// PROBE ADE-584, never merged. Does the npm case fail because `observe` reads R while it is still the
// shell, and then the child of the Codex that R has become? The case itself is not changed. It runs
// for a fixed time under load, then again with its process stopped for a moment, as a busy machine
// does, and both once more with the children read before R.
const probeFile = "crates/ade-core/src/homes/codex_process.rs";
const probeCase =
  "homes::codex_process::tests::an_npm_stand_in_codex_that_replaces_its_launcher_is_confirmed";
const readsRootFirst = `        Shape::NpmLauncher(native) => {
            running(root, native).or_else(|| match procs.children(root).as_slice() {
                [child] => running(*child, native),
                _ => None,
            })
        }
`;
const readsChildrenFirst = `        Shape::NpmLauncher(native) => {
            let child = match procs.children(root).as_slice() {
                [child] => running(*child, native),
                _ => None,
            };
            running(root, native).or(child)
        }
`;

function probeBinary(args) {
  const { status, stdout } = spawnSync(
    "cargo",
    ["test", "--locked", ...args, "--no-run", "--message-format", "json"],
    {
      encoding: "utf8",
      maxBuffer: 256 * 1024 * 1024,
      stdio: ["ignore", "pipe", "inherit"],
    },
  );
  if (status !== 0) process.exit(status ?? 1);
  return stdout
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line))
    .find(({ executable, profile }) => executable && profile?.test).executable;
}

const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function probeOnce(binary, stops) {
  const child = spawn(binary, ["--exact", probeCase, "--nocapture"], {
    stdio: ["ignore", "pipe", "pipe"],
  });
  let output = "";
  for (const stream of [child.stdout, child.stderr])
    stream.on("data", (data) => (output += data));
  const ended = new Promise((resolve) => child.on("close", resolve));
  if (stops) {
    await pause(5 + Math.random() * 90);
    if (child.exitCode === null) {
      child.kill("SIGSTOP");
      await pause(60);
      child.kill("SIGCONT");
    }
  }
  return { code: await ended, output };
}

async function probeArm(name, binary, stops, seconds) {
  const burners = Array.from({ length: stops ? 0 : 8 }, () =>
    spawn("sh", ["-c", "while :; do :; done"], { stdio: "ignore" }),
  );
  const end = Date.now() + seconds * 1000;
  let runs = 0;
  const failures = new Map();
  await Promise.all(
    Array.from({ length: stops ? 6 : 12 }, async () => {
      while (Date.now() < end) {
        const { code, output } = await probeOnce(binary, stops);
        runs += 1;
        if (code === 0) continue;
        const reason =
          /panicked at [^:]+:(\d+):\d+:\n([^\n]*(?:\n +(?:left|right): [^\n]*)*)/.exec(
            output,
          );
        const line = reason
          ? readFileSync(probeFile, "utf8").split("\n")[reason[1] - 1].trim()
          : `exit ${code}: ${output.slice(-300)}`;
        const seen = failures.get(line) ?? { count: 0, samples: [] };
        seen.count += 1;
        if (seen.samples.length < 3 && reason) seen.samples.push(reason[2]);
        failures.set(line, seen);
      }
    }),
  );
  for (const burner of burners) burner.kill("SIGKILL");
  const failed = [...failures.values()].reduce(
    (sum, { count }) => sum + count,
    0,
  );
  console.log(`PROBE ${name}: ${runs} runs, ${failed} failed`);
  for (const [line, { count, samples }] of failures)
    console.log(`PROBE   ${count} x ${line} ${JSON.stringify(samples)}`);
}

async function probe(args) {
  for (const order of ["R first", "children first"]) {
    if (order === "children first") {
      const source = readFileSync(probeFile, "utf8");
      if (!source.includes(readsRootFirst)) throw new Error("observe differs");
      writeFileSync(
        probeFile,
        source.replace(readsRootFirst, readsChildrenFirst),
      );
    }
    const binary = probeBinary(args);
    await probeArm(`${order}, load`, binary, false, 90);
    await probeArm(`${order}, short stops`, binary, true, 60);
  }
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
  if (part === "loopback-library") await probe(parts[part][0]);
  else console.log(`PROBE: ${part} is left out`);
}
