#!/usr/bin/env node
// Which jobs of the gate (.github/workflows/gate.yml) a run needs. Prints
// `lane=<full|quick|docs|green>` and `green-run=<id>` for $GITHUB_OUTPUT.
//
// - full: every job. Schedules, manual runs, pull requests and a push to
//   full/** are always full, and so is a push to main this script cannot judge.
//   A push to full/<branch> is how the full gate of a branch runs
//   (scripts/ci/full-gate.mjs): the ruleset counts only the `gate` check of a
//   push run.
// - quick: a push to any other branch (quick.yml, which has no job named
//   `gate`: a skipped required check counts as passing, so a quick run must
//   publish none). The quick checks, the check and the unit tests run on
//   Linux (ADE-116).
// - docs: only documents changed since the base (a pull request's base; for a
//   branch, where it left main; for main, the previous push), so the quick
//   checks run and the builds and tests do not (gate.yml adds the history
//   scan).
// - green: a push to main of a commit whose gate already passed in a push run
//   on a full/** branch of this repository. The jobs are not run again; the
//   gate names that run.
import { execFileSync } from "node:child_process";

// Documents no build or test reads. The quick checks, the private-content
// check among them, still run on them. LICENSE is not one: Cargo and the
// licence checks read it.
const docsOnly = (path) =>
  /^(?:docs\/.+\.md|[^/]+\.md|\.github\/ISSUE_TEMPLATE\/[^/]+)$/.test(path);

function git(...args) {
  return execFileSync("git", args, { encoding: "utf8" }).trim();
}

function changedSince(base) {
  if (!/^[0-9a-f]{40}$/.test(base ?? "") || /^0+$/.test(base)) return null;
  try {
    git("cat-file", "-e", `${base}^{commit}`);
  } catch {
    return null;
  }
  return git("diff", "--name-only", "-z", base, "HEAD")
    .split("\0")
    .filter(Boolean);
}

// `otherwise` is the lane for anything but a change of documents alone.
function laneFor(paths, otherwise) {
  if (!paths || !paths.length) return otherwise;
  return paths.every(docsOnly) ? "docs" : otherwise;
}

function gh(endpoint) {
  return JSON.parse(
    execFileSync("gh", ["api", endpoint], {
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    }),
  );
}

// The run's `gate` job succeeded, not only the run.
function gatePassed(repository, runId) {
  const { jobs } = gh(
    `repos/${repository}/actions/runs/${runId}/jobs?per_page=100`,
  );
  return (
    Array.isArray(jobs) &&
    jobs.some((job) => job.name === "gate" && job.conclusion === "success")
  );
}

// A push to a full/** branch of this repository, on this commit, whose `gate`
// job succeeded. A run there is always full; a push to another branch, a pull
// request, a manual run and a docs run never count.
function greenElsewhere() {
  const repository = process.env.GITHUB_REPOSITORY;
  const sha = process.env.GITHUB_SHA;
  try {
    const { workflow_runs: runs } = gh(
      `repos/${repository}/actions/workflows/gate.yml/runs?head_sha=${sha}&event=push&status=success&per_page=100`,
    );
    const run = runs.find(
      (candidate) =>
        candidate.head_sha === sha &&
        candidate.conclusion === "success" &&
        candidate.event === "push" &&
        candidate.head_branch?.startsWith("full/") &&
        candidate.head_repository?.full_name === repository &&
        candidate.path === ".github/workflows/gate.yml" &&
        String(candidate.id) !== process.env.GITHUB_RUN_ID &&
        gatePassed(repository, candidate.id),
    );
    if (run) return String(run.id);
  } catch (error) {
    // Without the answer the run is full, never skipped.
    console.error(`could not read earlier runs: ${error.message}`);
  }
  return "";
}

function main() {
  const event = process.env.EVENT;
  let lane = "full";
  let green = "";
  if (event === "pull_request") {
    lane = laneFor(changedSince(process.env.BASE_SHA), "full");
  } else if (event === "push") {
    if (process.env.GITHUB_REF?.startsWith("refs/heads/full/")) {
      lane = "full";
    } else if (process.env.GITHUB_REF === "refs/heads/main") {
      green = greenElsewhere();
      lane = green
        ? "green"
        : laneFor(changedSince(process.env.BEFORE), "full");
    } else {
      let base = null;
      try {
        base = git("merge-base", "origin/main", "HEAD");
      } catch {
        base = null;
      }
      lane = laneFor(changedSince(base), "quick");
    }
  }
  console.log(`lane=${lane}`);
  console.log(`green-run=${green}`);
  console.error(
    `lane ${lane}${green ? ` (gate already passed in run ${green})` : ""}`,
  );
}

main();
