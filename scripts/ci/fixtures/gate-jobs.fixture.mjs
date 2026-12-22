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
const fullRef = "refs/heads/full/queue-1/worker/task";
const browser = ["browser-webkit", "browser-chromium"];
const desktop = ["desktop-smoke", "desktop-core", "desktop-macos"];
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
  ["control contract used by Rust tests", ["docs/contracts/control.md"], full],
  ["tasks contract used by Rust tests", ["docs/contracts/tasks.md"], full],
  ["workflow-only", [".github/workflows/gate.yml"], full],
  ["unknown path", ["new-area/unknown.txt", ...ui], full],
  ["unavailable or empty diff", [], full],
  ["UI and core combined", [...ui, ...core], full],
  ["main product push", core, full, "refs/heads/main"],
  ["integration ref", core, full, "refs/heads/full/queue-2/worker/int-ade-b16"],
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

// The real aggregate on a full plan in which every job passed: only the result
// of desktop-macos changes. It is set by name here, not read from
// diagnosticJobs, so the aggregate must know the job for these to pass.
const macosPlan = {
  ...planFor(["ui/src/main.tsx"]),
  combinedCross: "success",
};
const otherResults = resultsFor(macosPlan);
delete otherResults["desktop-macos"];

for (const [description, changed, got] of [
  ["failed", { "desktop-macos": "failure" }, "failure"],
  ["was skipped", { "desktop-macos": "skipped" }, "skipped"],
  ["was cancelled", { "desktop-macos": "cancelled" }, "cancelled"],
  ["has no result", {}, "missing"],
]) {
  test(`a planned desktop-macos that ${description} fails the gate`, () => {
    assert.throws(
      () => requireGateResults(macosPlan, { ...otherResults, ...changed }),
      { message: `desktop-macos: expected success, got ${got}` },
    );
  });
}

test("a planned desktop-macos that passed leaves the gate green", () => {
  requireGateResults(macosPlan, {
    ...otherResults,
    "desktop-macos": "success",
  });
});

test("a desktop-macos skipped with the desktop jobs leaves the gate green", () => {
  const plan = { ...planFor(ui), combinedCross: "success" };
  for (const job of desktop) assert.ok(plan.plan.skipped[job]);
  requireGateResults(plan, {
    ...resultsFor(plan),
    "desktop-macos": "skipped",
  });
});

test("no prerequisites can be omitted from the aggregate", () => {
  assert.deepEqual(workflow.jobs.gate.needs, ["plan", ...diagnosticJobs]);
});

test("branch gates use four queues and main has a separate group", () => {
  assert.equal(workflow.concurrency.queue, "max");
  assert.equal(workflow.concurrency["cancel-in-progress"], undefined);
  for (const queue of [1, 2, 3]) {
    assert.ok(
      workflow.concurrency.group.includes(
        `startsWith(github.ref, 'refs/heads/full/queue-${queue}/') && 'ade-full-gates-${queue}'`,
      ),
    );
  }
  assert.match(
    workflow.concurrency.group,
    /github\.event_name == 'schedule'.*startsWith\(github\.ref, 'refs\/heads\/full\/'\)\)\) && 'ade-full-gates-0'/,
  );
  assert.ok(
    workflow.concurrency.group.includes(
      "format('ade-gate-{0}-{1}-{2}', github.event_name, github.ref",
    ),
  );
});

test("the aggregate requires the run ID when Linux unit checks were reused", () => {
  const selected = planFor(core);
  const plan = gateJobPlan(
    { event: "push", ref: fullRef },
    { ...selected, quickRun: "80" },
  );
  const results = resultsFor({ plan });
  requireGateResults({ ...selected, plan, combinedCross: "success" }, results);
  assert.throws(() =>
    requireGateResults(
      {
        ...selected,
        plan: { ...plan, quickRun: "" },
        combinedCross: "success",
      },
      results,
    ),
  );
});

test("a prior exact-head run is evidenced by its run ID", () => {
  const green = planFor(core, "refs/heads/main", "push", "123");
  const results = resultsFor(green);
  requireGateResults({ ...green, greenRun: green.green }, results);
  assert.throws(() => requireGateResults(green, results));
});

test("a grant contract is product input on work and main pushes", () => {
  const paths = ["docs/contracts/control.md", ...docs];
  assert.equal(planFor(paths, "refs/heads/worker/task").lane, "quick");
  assert.equal(planFor(paths, "refs/heads/main").lane, "full");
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
