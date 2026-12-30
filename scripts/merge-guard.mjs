#!/usr/bin/env node
// Approves a merge into main of ade-hq/ade only for the reviewed commit whose
// latest gate check passed on that exact commit, in a GitHub-hosted runner,
// in a push run of this repository's own gate workflow, on main or on a
// full/<branch> ref (scripts/ci/full-gate.mjs pushes the head there). Main's
// ruleset counts the gate check of a push run only, so a manual or scheduled
// run does not count here either. A pull request's run does not count: a
// fork's pull request runs its own copy of the workflow. A quick run (a push to
// another branch, quick.yml, ADE-116) publishes no gate check at all, so a
// head with only quick runs has none: it needs the full gate.
import { execFileSync } from "node:child_process";
import {
  browserJobNames,
  browserShards,
  engineNames,
} from "./ci/browser-shards.mjs";
import { nativeJobNames } from "./ci/native-jobs.mjs";
import { unitJobNames } from "./ci/quick-evidence.mjs";

const repository = "ade-hq/ade";

function fail(message) {
  console.error(`merge-guard: ${message}`);
  process.exit(1);
}
function git(...args) {
  try {
    return execFileSync("git", args, {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    }).trim();
  } catch {
    fail("git command failed");
  }
}
const args = process.argv.slice(2);
const dry = args.includes("--dry-run");
const positional = args.filter((arg) => arg !== "--dry-run");
if (positional.length !== 2 || positional.some((arg) => arg.startsWith("-"))) {
  fail("usage: merge-guard.mjs [--dry-run] <head> <reviewed-sha>");
}
const [head, reviewed] = positional;
const sha = git("rev-parse", "--verify", `${head}^{commit}`);
if (
  !/^[0-9a-f]{40}$/.test(reviewed) ||
  git("rev-parse", "--verify", `${reviewed}^{commit}`) !== reviewed
) {
  fail("reviewed SHA must be a full commit SHA");
}
if (sha !== reviewed) fail("head does not match reviewed SHA");
let response;
try {
  response = JSON.parse(
    execFileSync(
      "gh",
      [
        "api",
        "--paginate",
        "--slurp",
        `repos/${repository}/commits/${sha}/check-runs?per_page=100`,
      ],
      { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
    ),
  );
} catch {
  fail("could not read check runs");
}
if (
  !Array.isArray(response) ||
  response.some((page) => !Array.isArray(page.check_runs))
)
  fail("invalid check-runs response");
const gates = response
  .flatMap((page) => page.check_runs)
  .filter((run) => run.name === "gate");
gates.sort((a, b) => Number(b.id) - Number(a.id));
if (!gates.length) fail("no gate check run on exact head: run the full gate");
function api(endpoint, what) {
  try {
    return JSON.parse(
      execFileSync("gh", ["api", endpoint], {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
      }),
    );
  } catch {
    fail(`could not read ${what}`);
  }
}
// The newest gate check whose run is not a pull request's decides.
let gate;
let job;
let run;
for (const candidate of gates) {
  if (
    candidate.app?.slug !== "github-actions" ||
    !Number.isSafeInteger(candidate.id) ||
    candidate.id <= 0
  )
    fail("gate check is not a GitHub Actions job");
  job = api(`repos/${repository}/actions/jobs/${candidate.id}`, "gate job");
  if (!Number.isSafeInteger(job?.run_id) || job.run_id <= 0)
    fail("gate job has no run");
  run = api(`repos/${repository}/actions/runs/${job.run_id}`, "gate run");
  if (run?.event === "pull_request") continue;
  gate = candidate;
  break;
}
if (!gate) fail("no gate run of this repository on exact head");
if (
  gate.head_sha !== sha ||
  gate.status !== "completed" ||
  gate.conclusion !== "success"
)
  fail("latest gate check is not successful on exact head");
if (
  !Array.isArray(job.labels) ||
  job.labels.length !== 1 ||
  job.labels[0] !== "ubuntu-24.04" ||
  job.runner_group_name !== "GitHub Actions" ||
  typeof job.runner_name !== "string" ||
  !/^GitHub Actions \d+$/.test(job.runner_name)
)
  fail("gate job is not on a GitHub-hosted runner");
if (
  run.head_sha !== sha ||
  run.path !== ".github/workflows/gate.yml" ||
  run.head_repository?.full_name !== repository ||
  run.event !== "push"
)
  fail("gate run is not this repository's own gate workflow");
if (run.head_branch !== "main" && !run.head_branch?.startsWith("full/"))
  fail("gate run is not a push to main or to a full/ branch");
// The gate job judges a matrix as one job, so it cannot tell that one of its jobs is gone. A lane
// that skips a matrix on purpose lists none of its names, and the gate has judged that skip.
const gateRunChecks = response
  .flatMap((page) => page.check_runs)
  .filter((check) => check.check_suite?.id === gate.check_suite?.id);
function requireJobs(names) {
  for (const name of names) {
    const matches = gateRunChecks.filter((check) => check.name === name);
    if (matches.length !== 1 || matches[0].conclusion !== "success")
      fail(`gate run has no successful job "${name}"`);
  }
}
function requireMatrix(names, isOfMatrix) {
  if (gateRunChecks.some(({ name }) => isOfMatrix(name))) requireJobs(names);
}
requireMatrix(unitJobNames, (name) => unitJobNames.includes(name));
// These have no matrix, so a lane that skips them lists every one of them as skipped.
if (
  gateRunChecks.some(
    ({ name, conclusion }) =>
      nativeJobNames.includes(name) && conclusion !== "skipped",
  )
)
  requireJobs(nativeJobNames);
// By the start of the name: a run that split the tests into fewer shards is refused too.
for (const engine of Object.keys(browserShards))
  requireMatrix(browserJobNames(engine), (name) =>
    name.startsWith(`Browser e2e (${engineNames[engine]}) shard `),
  );

// The full push starts a separate workflow. A real/ probe, even on the same
// commit, cannot answer for the decision on the gate's branch.
if (run.head_branch.startsWith("full/")) {
  const actions = `repos/${repository}/actions`;
  const branch = encodeURIComponent(run.head_branch);
  const { workflow_runs: runs } = api(
    `${actions}/workflows/claude-real.yml/runs?branch=${branch}&event=push&head_sha=${sha}&per_page=100`,
    "Claude Code runs",
  );
  const latest = runs
    .filter(
      (entry) =>
        entry.head_sha === sha &&
        entry.head_branch === run.head_branch &&
        entry.path === ".github/workflows/claude-real.yml" &&
        entry.event === "push" &&
        entry.head_repository?.full_name === repository,
    )
    .sort((a, b) => b.id - a.id)[0];
  if (
    !Number.isSafeInteger(latest?.id) ||
    latest.status !== "completed" ||
    latest.conclusion !== "success"
  )
    fail("no successful Claude Code workflow for this full push");
  const { jobs } = api(
    `${actions}/runs/${latest.id}/jobs?filter=latest&per_page=100`,
    "Claude Code jobs",
  );
  function passed(name) {
    const found = jobs.filter((entry) => entry.name === name);
    if (
      found.length !== 1 ||
      found[0].head_sha !== sha ||
      found[0].status !== "completed" ||
      found[0].conclusion !== "success"
    )
      fail(`no successful Claude Code job "${name}" on exact head`);
    return found[0];
  }
  const plan = passed("Claude Code paths");
  const skipped = plan.steps?.some(
    (step) =>
      step.name === "Claude Code not needed" && step.conclusion === "success",
  );
  if (!skipped) {
    for (const version of ["2.1.357", "2.1.358", "2.1.345"])
      passed(`Claude Code ${version}`);
  }
}
if (git("status", "--porcelain", "--untracked-files=all"))
  fail("working tree is not clean");
if (dry) console.log(`git merge --ff-only ${sha}`);
else console.log(`merge-guard: approved ${sha}`);
