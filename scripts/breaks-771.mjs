// A probe, never merged: the unit case against the source without the mend.
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
const file = "ui/src/data/core-source.ts";
const mended = readFileSync(file, "utf8");
const once = (from, to) => {
  if (mended.split(from).length !== 2) throw new Error(`Not once: ${from}`);
  return mended.replace(from, to);
};
const breaks = {
  unbroken: mended,
  "the source before the mend": readFileSync(
    "scripts/core-source-before.txt",
    "utf8",
  ),
  "one call alone, the search": once(
    'ask("search.query", args)',
    'live().request("search.query", args)',
  ),
  "ask throws at once": once("  async function ask<", "  function ask<"),
  "one inside a returned part": once(
    "review: async (account_id)",
    "review: (account_id)",
  ),
};
for (const [name, text] of Object.entries(breaks)) {
  writeFileSync(file, text);
  const run = spawnSync(
    "node",
    [
      "node_modules/vitest/vitest.mjs",
      "run",
      "--config",
      "ui/vite.config.ts",
      "src/data/no-throw.test.ts",
    ],
    { encoding: "utf8", env: { ...process.env, NO_COLOR: "1" } },
  );
  const out = `${run.stdout}\n${run.stderr}`;
  const names = [
    ...new Set(
      [...out.matchAll(/"name": "([^"]+)"/g)].map((found) => found[1]),
    ),
  ];
  const said = /Tests +[^\n]+/.exec(out)?.[0] ?? `NO RESULT ${out.slice(-600)}`;
  console.log(
    `BREAK ${name}: exit ${String(run.status)}, ${said}, ${String(names.length)} named: ${names.join(", ")}`,
  );
}
writeFileSync(file, mended);
