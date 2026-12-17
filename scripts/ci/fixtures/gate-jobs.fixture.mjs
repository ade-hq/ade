import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { parse } from "yaml";
import { chooseLane, diagnosticJobs, gateJobPlan } from "../lane.mjs";
import { requireGateResults } from "../gate-results.mjs";

const workflow = parse(
  readFileSync(
    new URL("../../../.github/workflows/gate.yml", import.meta.url),
    "utf8",
  ),
);
const fullRef = "refs/heads/full/worker/task";
const browser = ["browser-webkit", "browser-chromium"];
const desktop = ["desktop-smoke", "desktop-core"];
const full = diagnosticJobs.filter((job) => job !== "cross");
const core = ["crates/ade-core/src/lib.rs"];
const ui = ["ui/e2e/projects.spec.ts"];
const docs = ["docs/product.md"];
const without = (jobs, ...removed) =>
  jobs.filter((job) => !removed.includes(job));

function planFor(paths, ref = fullRef, event = "push", green = "") {
  const context = { ref, event };
  const lane = chooseLane(context, {
    greenRun: () => green,
    mainChanges: () => paths,
    workChanges: () => paths,
    labels: () => [],
  });
  return { ...lane, plan: gateJobPlan(context, lane) };
}

function resultsFor({ plan }) {
  return {
    plan: "success",
    ...Object.fromEntries(
      diagnosticJobs.map((job) => [
        job,
        plan.skipped[job] ? "skipped" : "success",
      ]),
    ),
  };
}

for (const [description, paths, expected, ref, event] of [
  ["standalone UI specs", ui, without(full, ...desktop, "phone")],
  ["shared UI source", ["ui/src/main.tsx"], full],
  ["core-only", core, without(full, ...browser)],
  [
    "core fixtures used in a browser",
    ["crates/ade-core/tests/fixtures/reply.json"],
    full,
  ],
  ["docs-only", docs, ["history-and-dependencies"]],
  ["workflow-only", [".github/workflows/gate.yml"], full],
  ["unknown path", ["new-area/unknown.txt", ...ui], full],
  ["unavailable or empty diff", [], full],
  ["UI and core combined", [...ui, ...core], full],
  ["main product push", core, full, "refs/heads/main"],
  ["integration ref", core, full, "refs/heads/full/worker/int-ade-b16"],
  ["nightly", [], full, "refs/heads/main", "schedule"],
]) {
  test(description, () => {
    const plan = planFor(paths, ref, event);
    const results = resultsFor(plan);
    assert.deepEqual(
      diagnosticJobs.filter((job) => results[job] === "success"),
      expected,
    );
    requireGateResults({ ...plan, combinedCross: "success" }, results);
  });
}

test("a planned job must pass and the combined cross checks must run", () => {
  const plan = { ...planFor(core), combinedCross: "success" };
  const results = resultsFor(plan);
  for (const result of [undefined, "skipped", "failure", "cancelled"])
    assert.throws(() =>
      requireGateResults(plan, { ...results, phone: result }),
    );
  assert.throws(() =>
    requireGateResults({ ...plan, plan: undefined }, results),
  );
  assert.throws(() =>
    requireGateResults({ ...plan, combinedCross: "skipped" }, results),
  );
});

test("no prerequisites can be omitted from the aggregate", () => {
  assert.deepEqual(workflow.jobs.gate.needs, ["plan", ...diagnosticJobs]);
});

test("a prior exact-head run is evidenced by its run ID", () => {
  const green = planFor(core, "refs/heads/main", "push", "123");
  const results = resultsFor(green);
  requireGateResults({ ...green, greenRun: green.green }, results);
  assert.throws(() => requireGateResults(green, results));
});

test("a browser suite that was planned fails on missing selections", () => {
  const verifier = new URL("../browser-shards.mjs", import.meta.url);
  for (const [paths, status] of [
    [core, 0],
    [ui, 1],
  ]) {
    const { plan } = planFor(paths);
    const result = spawnSync(
      process.execPath,
      [verifier.pathname, "missing-browser-selections"],
      { env: { ...process.env, GATE_JOB_PLAN: JSON.stringify(plan) } },
    );
    assert.equal(result.status, status);
  }
});
