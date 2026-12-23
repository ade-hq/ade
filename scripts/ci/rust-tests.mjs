#!/usr/bin/env node
// Runs the tests of `test:rust` in two parts, so that CI can run them side by side:
//   node scripts/ci/rust-tests.mjs core-library   the unit tests of the ade-core library
//   node scripts/ci/rust-tests.mjs rest           everything else
// The targets come from Cargo's metadata, so a new test file or crate needs no entry here.
import { execFileSync, spawnSync } from "node:child_process";
import { pathToFileURL } from "node:url";

const features = ["--features", "ade-core/sandbox"];
// The loopback job runs these. Any other missing feature makes Cargo refuse the named target.
const loopback = "test-loopback";
const otherKinds = new Set(["bin", "test", "example", "bench", "custom-build"]);
const isLibrary = ({ kind }) => !kind.some((name) => otherKinds.has(name));

export function rustTestCommands({ packages }) {
  const libraries = [];
  const withoutLibrary = [];
  const targets = new Set();
  for (const { name, targets: own } of packages) {
    if (name !== "ade-core")
      (own.some(isLibrary) ? libraries : withoutLibrary).push(name);
    for (const { name: target, kind, test, ...rest } of own) {
      if (!test || rest["required-features"]?.includes(loopback)) continue;
      for (const flag of ["bin", "test"])
        if (kind.includes(flag)) targets.add(`--${flag}=${target}`);
    }
  }
  const select = (names) => names.flatMap((name) => ["-p", name]);
  return {
    // The packages without a library add no tests: they give the dependencies the features they
    // have in the whole workspace.
    "core-library": [
      [...select(["ade-core", ...withoutLibrary]), ...features, "--lib"],
    ],
    rest: [
      ["--workspace", ...features, ...targets],
      ["--workspace", ...features, "--doc"],
      // `--workspace --lib` would run the ade-core library here too.
      [...select(libraries), "--lib"],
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
    console.error("usage: rust-tests.mjs core-library|rest");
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
