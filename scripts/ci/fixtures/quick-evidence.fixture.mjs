import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { parse } from "yaml";
import { findReusableQuickRun } from "../quick-evidence.mjs";

const repository = "ade-hq/ade";
const sha = "a".repeat(40);
const branch = "contributor/work";
const run = {
  id: 80,
  run_attempt: 1,
  head_sha: sha,
  head_branch: branch,
  head_repository: { full_name: repository },
  path: ".github/workflows/quick.yml",
  event: "push",
  status: "completed",
  conclusion: "success",
};
const jobs = Object.entries({
  "Plan and quick checks": ["Format, lint, types and the policy checks"],
  Check: [
    "Run the source checks, the web build and Clippy",
    "Check the built UI as a stand publication would",
  ],
  "Unit tests": [
    "Run Vitest",
    "Build web assets",
    "Run Rust workspace tests",
    "Prove the local-test guard",
  ],
  "Unit tests (loopback and desktop)": [
    "Build web assets",
    "Run Rust loopback and desktop tests",
  ],
  quick: ["Require the quick lane to pass"],
}).map(([name, steps]) => ({
  name,
  run_id: run.id,
  run_attempt: 1,
  head_sha: sha,
  status: "completed",
  conclusion: "success",
  steps: steps.map((name) => ({ name, conclusion: "success" })),
}));

function evidence(
  candidate = run,
  attemptJobs = jobs,
  total = attemptJobs.length,
) {
  return findReusableQuickRun(
    (path) => {
      if (path.includes("/workflows/quick.yml/runs?")) {
        assert.ok(path.includes(`head_sha=${sha}`));
        return { workflow_runs: [candidate] };
      }
      assert.match(path, /\/runs\/80\/attempts\/1\/jobs\?/);
      return { jobs: attemptJobs, total_count: total };
    },
    { repository, branch, sha },
  );
}

test("reuse the exact commit's successful quick checks", () => {
  assert.equal(evidence(), "80");
});

test("reused quick checks and full checks have the same commands and step limits", () => {
  function jobsOf(name) {
    return parse(
      readFileSync(
        new URL(`../../../.github/workflows/${name}.yml`, import.meta.url),
        "utf8",
      ),
    ).jobs;
  }
  const quick = jobsOf("quick");
  const gate = jobsOf("gate");
  for (const [job, names] of [
    [
      "unit",
      [
        "Run Vitest",
        "Build web assets",
        "Run Rust workspace tests",
        "Run Rust loopback and desktop tests",
        "Prove the local-test guard",
      ],
    ],
    [
      "check",
      [
        "Run the source checks, the web build and Clippy",
        "Check the built UI as a stand publication would",
      ],
    ],
  ]) {
    for (const name of names) {
      const quickStep = quick[job].steps.find((step) => step.name === name);
      const gateStep = gate[job].steps.find((step) => step.name === name);
      assert.ok(quickStep?.run && gateStep?.run, name);
      assert.equal(quickStep.run, gateStep.run, name);
      assert.equal(
        quickStep["timeout-minutes"],
        gateStep["timeout-minutes"],
        name,
      );
    }
  }
});

test("require a successful push from the exact branch, commit and workflow", () => {
  for (const change of [
    { head_sha: "b".repeat(40) },
    { head_branch: "another/branch" },
    { head_repository: { full_name: "someone/ade" } },
    { path: ".github/workflows/gate.yml" },
    { event: "pull_request" },
    { status: "queued", conclusion: null },
    { conclusion: "cancelled" },
    { conclusion: "failure" },
  ])
    assert.equal(evidence({ ...run, ...change }), "");
});

test("a docs-only result, missing job, skipped step or partial listing cannot replace checks", () => {
  const unit = jobs.find(({ name }) => name === "Unit tests");
  assert.equal(
    evidence(
      run,
      jobs.filter((job) => job !== unit),
    ),
    "",
  );
  assert.equal(evidence(run, [...jobs, unit]), "");
  assert.equal(evidence(run, jobs, jobs.length + 1), "");
  for (const change of [
    { conclusion: "skipped" },
    { run_attempt: 2 },
    { steps: unit.steps.map((step) => ({ ...step, conclusion: "skipped" })) },
  ])
    assert.equal(
      evidence(
        run,
        jobs.map((job) => (job === unit ? { ...job, ...change } : job)),
      ),
      "",
    );
});
