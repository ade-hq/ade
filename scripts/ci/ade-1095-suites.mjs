import { execFileSync, spawnSync } from "node:child_process";
import { rustTestCommands } from "./rust-tests.mjs";

const suite = process.argv[2];
const metadata = JSON.parse(
  execFileSync(
    "cargo",
    ["metadata", "--locked", "--no-deps", "--format-version", "1"],
    { encoding: "utf8" },
  ),
);
const commands = rustTestCommands(metadata)[suite];
let failed = false;
for (const args of commands) {
  const cargoArgs = ["test", "--locked", "--no-fail-fast", ...args];
  console.log("cargo", ...cargoArgs);
  const result = spawnSync("cargo", cargoArgs, { stdio: "inherit" });
  failed ||= result.status !== 0;
}
process.exitCode = Number(failed);
