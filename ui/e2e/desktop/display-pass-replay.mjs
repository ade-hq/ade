// The CI-only sidecar runs the shipped replay and lets the fixture submit
// structured ADE CLI commands from the role's own delegated process tree.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { setInterval } from "node:timers";

const [replay, ...args] = process.argv.slice(2);
const scenario = process.env.ADE_REPLAY_SCENARIO;
const child = spawn(replay, args, { stdio: "inherit" });
child.on("error", (error) => {
  throw error;
});
let commands;
child.on("exit", (code) => {
  clearInterval(commands);
  process.exit(code ?? 1);
});

if (scenario) {
  const file = join(
    dirname(scenario),
    basename(scenario, ".json") + ".command",
  );
  commands = setInterval(() => {
    if (!existsSync(file)) return;
    const running = file + ".running";
    renameSync(file, running);
    const words = JSON.parse(readFileSync(running, "utf8"));
    if (words[0] === "crash") {
      child.kill("SIGKILL");
      return;
    }
    let result;
    try {
      result = {
        ok: true,
        stdout: execFileSync(process.env.ADE_CLI, [...words, "--json"], {
          encoding: "utf8",
          timeout: 15_000,
          stdio: ["ignore", "pipe", "pipe"],
        }),
      };
    } catch (error) {
      result = { ok: false, stderr: error.stderr?.trim().slice(-400) };
    }
    writeFileSync(file + ".tmp", JSON.stringify(result));
    renameSync(file + ".tmp", file + ".result");
  }, 100);
}
