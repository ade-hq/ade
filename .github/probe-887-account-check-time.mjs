import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { cp, mkdir, readFile, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { createInterface } from "node:readline";
import { startRealCore, uuidv7, withOwner } from "../ui/e2e-phone/core.mjs";

const target = process.env.CARGO_TARGET_DIR ?? "target";
const origin = "http://127.0.0.1:4173";
await mkdir(".tmp", { recursive: true });
const relayProcess = spawn(resolve(target, "debug/examples/phone-core"), ["--relay-only"], {
  stdio: ["ignore", "pipe", "inherit"],
});
const stopped = once(relayProcess, "exit");
const lines = createInterface({ input: relayProcess.stdout });
const samples = [];

try {
  const [line] = await once(lines, "line", { signal: AbortSignal.timeout(20_000) });
  const { relay } = JSON.parse(line);
  for (let round = 1; round <= 3; round++) {
    const core = await startRealCore(resolve(target, "debug/ade-core"), origin, relay, {
      accounts: true,
    });
    try {
      const endpoint = JSON.parse(await readFile(resolve(core.home, "../core/port.json"), "utf8"));
      await withOwner(endpoint, origin, async (request) => {
        const { projects } = await request("project.list", {});
        const project_id = projects.find((project) => project.name === core.projectName).id;
        const register = async (client, label, path, make_default) => (await request(
          "account.register",
          { client, label, path, kind: "subscription", make_default },
          uuidv7(),
        )).account;
        const codexHome = resolve(core.home, ".config/other-tool/codex-work");
        const primary = await register("codex", "Codex primary", codexHome, true);
        const measure = async (scenario, account, explicit = false) => {
          const args = { client: account.client, project_id };
          if (explicit) args.account_id = account.id;
          for (let read = 1; read <= 10; read++) {
            const start = performance.now();
            const result = await request("account.resolve", args);
            const ms = performance.now() - start;
            assert.equal(result.account.id, account.id);
            const sample = { scenario, account: account.label, round, read, ms };
            samples.push(sample);
            console.log(JSON.stringify(sample));
          }
        };
        const count = async () => (await request("account.list", {})).accounts.length;
        assert.equal(await count(), 1);
        await measure("one-account default", primary);

        const alternates = [];
        for (const slot of ["second", "third"]) {
          const path = resolve(core.home, `codex-${slot}`);
          await cp(codexHome, path, { recursive: true });
          await writeFile(resolve(path, "identity"), `${slot}@example.invalid`);
          alternates.push(await register("codex", `Codex ${slot}`, path, false));
        }
        const claude = await register("claude_code", "Claude Code primary",
          resolve(core.home, ".config/other-tool/profiles/work"), true);
        assert.equal(await count(), 4);
        await measure("four accounts, Codex default", primary);
        for (const account of alternates)
          await measure("four accounts, explicit Codex", account, true);
        await measure("four accounts, Claude Code default", claude);
      }, ["accounts", "projects"]);
    } finally {
      await core.close();
    }
  }
  for (const scenario of new Set(samples.map((sample) => sample.scenario))) {
    const sorted = samples.filter((sample) => sample.scenario === scenario).sort((a, b) => a.ms - b.ms);
    const percentile = (p) => sorted[Math.ceil(sorted.length * p) - 1].ms;
    console.log(JSON.stringify({ scenario, n: sorted.length, median: percentile(.5), p95: percentile(.95), slowest: sorted.at(-1) }));
  }
  console.log(JSON.stringify({ overallSlowest: samples.reduce((a, b) => a.ms > b.ms ? a : b) }));
} finally {
  lines.close();
  if (relayProcess.exitCode === null && relayProcess.signalCode === null) relayProcess.kill();
  await stopped;
}
