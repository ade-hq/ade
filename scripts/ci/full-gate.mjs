#!/usr/bin/env node
// Starts the full gate of a branch of ade-hq/ade and prints the run's id.
//
//   node scripts/ci/full-gate.mjs <branch> [<sha>]
//
// A push to a branch runs only the quick lane (quick.yml, ADE-116), and main's
// ruleset counts the `gate` check of a push run only, not a manual run's. So the
// full gate of a branch is a push to its stable full/queue-N/<branch> ref.
// The API updates that ref, recreating it only for an explicit same-head rerun.
//
// With <sha> (a full commit SHA) it refuses unless the branch head is that
// commit, so the run is for the commit that was reviewed. The new ref names that
// commit itself, so a branch that moves afterwards does not change the run.
// The lead runs it when a worker reports Ready, and again before a merge if main
// moved. It needs `gh`, signed in with the right to push branches.
import { execFileSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import {
  canReplaceFullRun,
  fullGateBranch,
  isFullRunForRef,
  isLiveFullRun,
} from "./full-gate-ref.mjs";

const repository = "ade-hq/ade";
const workflow = "gate.yml";
const repo = `repos/${repository}`;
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
      timeout: 20_000,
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
if (/^queue-[0-3]\//.test(branch))
  fail("the queue-N/ prefix is reserved for full gate refs");
if (wanted !== undefined && !/^[0-9a-f]{40}$/.test(wanted)) {
  fail("the commit must be a full SHA");
}

const workRef = `${repo}/git/ref/heads/${branch}`;
const head = must([workRef])?.object?.sha;
if (!/^[0-9a-f]{40}$/.test(head ?? "")) fail(`no branch ${branch} found`);
if (wanted !== undefined && head !== wanted) {
  fail(`the head of ${branch} is ${head}, not ${wanted}`);
}

const target = fullGateBranch(branch);
const legacy = `full/${branch}`;
const targetRef = `${repo}/git/ref/heads/${target}`;

function listingFor(ref) {
  return `${repo}/actions/workflows/${workflow}/runs?event=push&branch=${encodeURIComponent(ref)}&per_page=100`;
}

function previousRuns(ref) {
  return must(["--paginate", "--slurp", listingFor(ref)])
    .flatMap(({ workflow_runs }) => workflow_runs)
    .filter((run) => isFullRunForRef(run, repository, ref));
}

const previous = previousRuns(target);
const before = new Set(previous.map((run) => run.id));
const older = [...previous, ...previousRuns(legacy)];

function finish(run) {
  // A different head may have been pushed while this run became visible.
  // Cancel only the already-listed runs after verifying the replacement.
  if (
    (isLiveFullRun(run) || run.conclusion === "success") &&
    must([workRef])?.object?.sha === head &&
    must([`${repo}/git/ref/heads/${run.head_branch}`])?.object?.sha === head
  ) {
    for (const candidate of older) {
      if (!canReplaceFullRun(candidate, run, repository, branch)) continue;
      const endpoint = `${repo}/actions/runs/${candidate.id}`;
      if (must([workRef])?.object?.sha !== head) break;
      const current = must([endpoint]);
      if (
        current.id !== candidate.id ||
        !canReplaceFullRun(current, run, repository, branch)
      )
        continue;
      const result = call(["--method", "POST", `${endpoint}/cancel`]);
      if (!result.error) {
        console.error(
          `Requested cancellation of superseded full gate ${candidate.id} on ${candidate.head_sha}`,
        );
      } else if (isLiveFullRun(must([endpoint]))) {
        console.error(
          `Full gate ${candidate.id} remains active after its cancellation request`,
        );
      }
    }
  }
  console.log(run.id);
  console.error(`full gate of ${branch} at ${head}: ${run.html_url}`);
  process.exit(0);
}

const existing = call([targetRef]);
if (existing.error && !existing.error.includes("(HTTP 404)"))
  fail(`could not read full gate ref: ${existing.error}`);
if (must([workRef])?.object?.sha !== head)
  fail("work branch moved before submitting the full gate");

const active = older.find((run) => run.head_sha === head && isLiveFullRun(run));
if (
  active &&
  must([`${repo}/git/ref/heads/${active.head_branch}`])?.object?.sha === head
)
  finish(active);

if (existing.value?.object?.sha === head) {
  must(["--method", "DELETE", `${repo}/git/refs/heads/${target}`]);
}
if (!existing.value || existing.value.object?.sha === head) {
  must([
    "--method",
    "POST",
    `${repo}/git/refs`,
    "-f",
    `ref=refs/heads/${target}`,
    "-f",
    `sha=${head}`,
  ]);
} else {
  must([
    "--method",
    "PATCH",
    `${repo}/git/refs/heads/${target}`,
    "-f",
    `sha=${head}`,
    "-F",
    "force=true",
  ]);
}

for (let look = 0; look < looks; look++) {
  await sleep(pause);
  const run = must([listingFor(target)]).workflow_runs.find(
    (candidate) =>
      !before.has(candidate.id) &&
      candidate.head_sha === head &&
      isFullRunForRef(candidate, repository, target),
  );
  if (!run) continue;
  finish(run);
}
fail(
  `no new run of ${workflow} on ${target} appeared; look at the Actions page or run gh run list --workflow ${workflow} --branch ${target}`,
);
