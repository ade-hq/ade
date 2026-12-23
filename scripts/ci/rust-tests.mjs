#!/usr/bin/env node
// Runs `test:rust` and `test:rust:loopback` in two parts each, so that CI can run them side by
// side: the unit tests of the ade-core library, and everything else.
//   node scripts/ci/rust-tests.mjs library|rest|loopback-library|loopback-rest
// The targets come from Cargo's metadata, so a new test file or crate needs no entry here.
import { execFileSync, spawnSync } from "node:child_process";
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
  for (const args of parts[part]) {
    console.log(`cargo test --locked ${args.join(" ")}`);
    const { status } = spawnSync("cargo", ["test", "--locked", ...args], {
      stdio: "inherit",
    });
    if (status !== 0) process.exit(status ?? 1);
  }
}
