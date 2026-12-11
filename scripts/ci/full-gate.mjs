#!/usr/bin/env node
// Starts the full gate (.github/workflows/gate.yml, a manual run: always the
// full lane) on a branch of ade-hq/ade and prints the run's id and address.
//
//   node scripts/ci/full-gate.mjs <branch> [<sha>]
//
// A push to a branch runs only the quick lane (ADE-116), so the lead starts
// this when a worker reports Ready, and again before a merge if main moved.
// With <sha> (a full commit SHA) it refuses unless the branch head is that
// commit, so the run is for the commit that was reviewed. It needs `gh`,
// signed in with the right to run workflows.
import { execFileSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";

const repository = "ade-hq/ade";
const workflow = "gate.yml";
// The run appears a moment after the dispatch: 30 looks, 2 seconds apart.
const looks = 30;
const pause = 2000;

function fail(message) {
  console.error(`full-gate: ${message}`);
  process.exit(1);
}

function gh(args) {
  try {
    const output = execFileSync("gh", args, {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
    return output.trim() ? JSON.parse(output) : null;
  } catch (error) {
    const detail = String(error.stderr ?? "").trim();
    return fail(`gh ${args.slice(0, 3).join(" ")} failed: ${detail}`);
  }
}

const args = process.argv.slice(2);
if (
  args.length < 1 ||
  args.length > 2 ||
  args.some((arg) => arg.startsWith("-"))
) {
  fail("usage: full-gate.mjs <branch> [<sha>]");
}
const [branch, wanted] = args;
if (!/^[\w][\w./-]*$/.test(branch) || branch.includes("..")) {
  fail("the branch name is not one this script will pass on");
}
if (branch === "main") fail("main runs its own gate; name a branch");
if (wanted !== undefined && !/^[0-9a-f]{40}$/.test(wanted)) {
  fail("the commit must be a full SHA");
}

const ref = gh(["api", `repos/${repository}/git/ref/heads/${branch}`]);
const head = ref?.object?.sha;
if (!/^[0-9a-f]{40}$/.test(head ?? "")) fail(`no branch ${branch} found`);
if (wanted !== undefined && head !== wanted) {
  fail(`the head of ${branch} is ${head}, not ${wanted}`);
}

const listing = `repos/${repository}/actions/workflows/${workflow}/runs?event=workflow_dispatch&branch=${encodeURIComponent(branch)}&per_page=50`;
const before = new Set(gh(["api", listing]).workflow_runs.map((run) => run.id));

try {
  execFileSync(
    "gh",
    [
      "api",
      "--method",
      "POST",
      `repos/${repository}/actions/workflows/${workflow}/dispatches`,
      "-f",
      `ref=${branch}`,
    ],
    { stdio: ["ignore", "pipe", "pipe"] },
  );
} catch (error) {
  fail(`the dispatch failed: ${String(error.stderr ?? "").trim()}`);
}

for (let look = 0; look < looks; look++) {
  await sleep(pause);
  const run = gh(["api", listing]).workflow_runs.find(
    (candidate) =>
      !before.has(candidate.id) &&
      candidate.head_branch === branch &&
      candidate.path === `.github/workflows/${workflow}`,
  );
  if (!run) continue;
  if (run.head_sha !== head) {
    fail(
      `run ${run.id} started on ${run.head_sha}, not ${head}: the branch moved; run this again`,
    );
  }
  console.log(run.id);
  console.error(`full gate of ${branch} at ${head}: ${run.html_url}`);
  process.exit(0);
}
fail(
  `no new run of ${workflow} on ${branch} appeared; look at the Actions page`,
);
