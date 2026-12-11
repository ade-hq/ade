#!/usr/bin/env node
// Starts the full gate of a branch of ade-hq/ade and prints the run's id.
//
//   node scripts/ci/full-gate.mjs <branch> [<sha>]
//
// A push to a branch runs only the quick lane (quick.yml, ADE-116), and main's
// ruleset counts the `gate` check of a push run only, not a manual run's. So the
// full gate of a branch is a push: this script points refs/heads/full/<branch>
// at the branch head, and gate.yml runs on pushes to full/**. The ref is made
// through the API (no clone needed): an old full/<branch> ref is deleted first,
// so the push is always new and always runs.
//
// With <sha> (a full commit SHA) it refuses unless the branch head is that
// commit, so the run is for the commit that was reviewed. The new ref names that
// commit itself, so a branch that moves afterwards does not change the run.
// The lead runs it when a worker reports Ready, and again before a merge if main
// moved. It needs `gh`, signed in with the right to push branches.
import { execFileSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";

const repository = "ade-hq/ade";
const workflow = "gate.yml";
// The run can take a while to appear in the listing: 90 looks, 2 seconds apart.
const looks = 90;
const pause = 2000;

function fail(message) {
  console.error(`full-gate: ${message}`);
  process.exit(1);
}

// The parsed answer, or the error text of a failed call.
function call(args) {
  try {
    const output = execFileSync("gh", ["api", ...args], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
    });
    return { value: output.trim() ? JSON.parse(output) : null };
  } catch (error) {
    return { error: String(error.stderr ?? error.message).trim() };
  }
}

function must(args) {
  const { value, error } = call(args);
  if (error !== undefined) fail(`gh api ${args[0]} failed: ${error}`);
  return value;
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
if (branch === "main" || branch.startsWith("full/")) {
  fail("name a work branch, not main or a full/ branch");
}
if (wanted !== undefined && !/^[0-9a-f]{40}$/.test(wanted)) {
  fail("the commit must be a full SHA");
}

const head = must([`repos/${repository}/git/ref/heads/${branch}`])?.object?.sha;
if (!/^[0-9a-f]{40}$/.test(head ?? "")) fail(`no branch ${branch} found`);
if (wanted !== undefined && head !== wanted) {
  fail(`the head of ${branch} is ${head}, not ${wanted}`);
}

const target = `full/${branch}`;
const listing = `repos/${repository}/actions/workflows/${workflow}/runs?event=push&branch=${encodeURIComponent(target)}&per_page=50`;
const before = new Set(must([listing]).workflow_runs.map((run) => run.id));

if (call([`repos/${repository}/git/ref/heads/${target}`]).error === undefined) {
  must(["--method", "DELETE", `repos/${repository}/git/refs/heads/${target}`]);
}
must([
  "--method",
  "POST",
  `repos/${repository}/git/refs`,
  "-f",
  `ref=refs/heads/${target}`,
  "-f",
  `sha=${head}`,
]);

for (let look = 0; look < looks; look++) {
  await sleep(pause);
  const run = must([listing]).workflow_runs.find(
    (candidate) =>
      !before.has(candidate.id) &&
      candidate.head_branch === target &&
      candidate.head_sha === head &&
      candidate.path === `.github/workflows/${workflow}`,
  );
  if (!run) continue;
  console.log(run.id);
  console.error(`full gate of ${branch} at ${head}: ${run.html_url}`);
  process.exit(0);
}
fail(
  `no new run of ${workflow} on ${target} appeared; look at the Actions page or run gh run list --workflow ${workflow} --branch ${target}`,
);
