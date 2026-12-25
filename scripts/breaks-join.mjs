// A probe, never merged: the case of the load line against its break.
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
const file = "ui/src/overview/LoadBreakdown.tsx";
const good = readFileSync(file, "utf8");
const from = "away ? strings.overview.noData : text.pendingCpu";
if (good.split(from).length !== 2) throw new Error("Not once");
for (const [name, text] of [
  ["unbroken", good],
  [
    "always measuring",
    good.replace(from, "away ? text.pendingCpu : text.pendingCpu"),
  ],
]) {
  writeFileSync(file, text);
  const run = spawnSync(
    "node",
    [
      "node_modules/vitest/vitest.mjs",
      "run",
      "--config",
      "ui/vite.config.ts",
      "src/overview/load-not-measured.test.ts",
    ],
    { encoding: "utf8", env: { ...process.env, NO_COLOR: "1" } },
  );
  const out = `${run.stdout}\n${run.stderr}`;
  console.log(
    `BREAK ${name}: exit ${String(run.status)}, ${/Tests +[^\n]+/.exec(out)?.[0] ?? out.slice(-600)}`,
  );
}
writeFileSync(file, good);
