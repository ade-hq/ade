#!/usr/bin/env node
// Which jobs of the gate (.github/workflows/gate.yml) a run needs. Prints
// `lane=<full|docs|green>` and `green-run=<id>` for $GITHUB_OUTPUT.
//
// - full: every job. Schedules and manual runs are always full, and so is
//   anything this script cannot judge.
// - docs: only documents changed since the base (a pull request's base; for a
//   branch, where it left main; for main, the previous push), so the quick
//   checks and the history scan run and the builds and tests do not.
// - green: a push to main of a commit whose gate already passed on a push to
//   another branch of this repository. The jobs are not run again; the gate
//   names that run.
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

function laneFor(paths) {
  if (!paths || !paths.length) return "full";
  return paths.every(docsOnly) ? "docs" : "full";
}

function greenElsewhere() {
  const repository = process.env.GITHUB_REPOSITORY;
  const sha = process.env.GITHUB_SHA;
  let runs;
  try {
    runs = JSON.parse(
      execFileSync(
        "gh",
        [
          "api",
          `repos/${repository}/actions/workflows/gate.yml/runs?head_sha=${sha}&event=push&status=success&per_page=100`,
        ],
        { encoding: "utf8" },
      ),
    ).workflow_runs;
  } catch (error) {
    // Without the answer the run is full, never skipped.
    console.error(`could not read earlier runs: ${error.message}`);
    return "";
  }
  const run = runs.find(
    (candidate) =>
      candidate.head_sha === sha &&
      candidate.conclusion === "success" &&
      candidate.event === "push" &&
      candidate.head_branch !== "main" &&
      candidate.head_repository?.full_name === repository &&
      candidate.path === ".github/workflows/gate.yml" &&
      String(candidate.id) !== process.env.GITHUB_RUN_ID,
  );
  return run ? String(run.id) : "";
}

function main() {
  const event = process.env.EVENT;
  let lane = "full";
  let green = "";
  if (event === "pull_request") {
    lane = laneFor(changedSince(process.env.BASE_SHA));
  } else if (event === "push") {
    if (process.env.GITHUB_REF === "refs/heads/main") {
      green = greenElsewhere();
      lane = green ? "green" : laneFor(changedSince(process.env.BEFORE));
    } else {
      let base = null;
      try {
        base = git("merge-base", "origin/main", "HEAD");
      } catch {
        base = null;
      }
      lane = laneFor(changedSince(base));
    }
  }
  console.log(`lane=${lane}`);
  console.log(`green-run=${green}`);
  console.error(
    `lane ${lane}${green ? ` (gate already passed in run ${green})` : ""}`,
  );
}

main();
