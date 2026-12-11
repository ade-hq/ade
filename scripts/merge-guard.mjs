#!/usr/bin/env node
// Approves a merge into main of ade-hq/ade only for the reviewed commit whose
// latest gate check passed on that exact commit, in a GitHub-hosted runner,
// in a run of this repository's own gate workflow for a push or a manual or
// scheduled run. A pull request's run does not count: a fork's pull request
// runs its own copy of the workflow. A quick run (a push to a branch, ADE-116)
// skips its gate job, so it never counts either: the head needs a full run, which
// scripts/ci/full-gate.mjs starts.
import { execFileSync } from "node:child_process";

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
if (!gates.length) fail("no gate check run on exact head");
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
// The newest gate check whose run is not a pull request's decides. A skipped
// gate belongs to a quick run and decides nothing, so a later quick push of the
// same commit does not hide the full run.
let gate;
let job;
let run;
let skipped = 0;
for (const candidate of gates) {
  if (
    candidate.app?.slug !== "github-actions" ||
    !Number.isSafeInteger(candidate.id) ||
    candidate.id <= 0
  )
    fail("gate check is not a GitHub Actions job");
  if (candidate.status === "completed" && candidate.conclusion === "skipped") {
    skipped++;
    continue;
  }
  job = api(`repos/${repository}/actions/jobs/${candidate.id}`, "gate job");
  if (!Number.isSafeInteger(job?.run_id) || job.run_id <= 0)
    fail("gate job has no run");
  run = api(`repos/${repository}/actions/runs/${job.run_id}`, "gate run");
  if (run?.event === "pull_request") continue;
  gate = candidate;
  break;
}
if (!gate && skipped && skipped === gates.length)
  fail("only quick runs on exact head: run the full gate");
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
  !["push", "workflow_dispatch", "schedule"].includes(run.event)
)
  fail("gate run is not this repository's own gate workflow");
if (git("status", "--porcelain", "--untracked-files=all"))
  fail("working tree is not clean");
if (dry) console.log(`git merge --ff-only ${sha}`);
else console.log(`merge-guard: approved ${sha}`);
