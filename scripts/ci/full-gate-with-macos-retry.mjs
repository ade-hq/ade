#!/usr/bin/env node
// Lead entry point for a full gate with one retry for hosted macOS acquisition.
// The normal job-rerun API keeps the original commit and dependent gate check.
import { execFileSync } from "node:child_process";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { browserShards, shardNumbers } from "./browser-shards.mjs";
import { fullGateBranch } from "./full-gate-ref.mjs";

const repo = "repos/ade-hq/ade";
const workflow = ".github/workflows/gate.yml";
const acquisitionFailure =
  "The job was not acquired by Runner of type hosted even after multiple attempts";
const jobsThePlanMaySkip =
  /^(?:Check Windows and macOS targets|Build phone wasm and run phone e2e|Desktop smoke|Packaged macOS app|Desktop real-core e2e \((?:scenarios|display)\)|Unit tests(?: \((?:core library(?:(?: tasks)?, loopback)?|loopback and desktop)\))?)$/;
const engineNames = { webkit: "WebKit", chromium: "Chromium" };
const browserEngines = Object.keys(browserShards);
const browserShardNames = new Set(
  browserEngines.flatMap((engine) =>
    shardNumbers(engine).map(
      (shard) =>
        `Browser e2e (${engineNames[engine]}) shard ${shard}/${browserShards[engine]}`,
    ),
  ),
);
// GitHub uses the unexpanded job names when the job's if skips its matrix.
const skippedMatrixNames = new Set([
  "matrix.name",
  "Desktop real-core e2e (${{ matrix.suite }})",
  ...browserEngines.map(
    (engine) =>
      `Browser e2e (${engineNames[engine]})\${{ (((matrix.shard != 'all') && format(' shard {0}/${browserShards[engine]}', matrix.shard)) || '') }}`,
  ),
]);

function isUnassignedMacOS(job, run) {
  return (
    Number.isSafeInteger(job.id) &&
    job.id > 0 &&
    job.name === "macOS check and unit tests" &&
    job.labels?.length === 1 &&
    job.labels[0] === "macos-15" &&
    job.run_id === run.id &&
    job.run_attempt === run.run_attempt &&
    job.head_sha === run.head_sha &&
    job.status === "completed" &&
    job.conclusion === "cancelled" &&
    job.runner_id === 0 &&
    Array.isArray(job.steps) &&
    job.steps.length === 0
  );
}

export function isMacOSAcquisitionCancellation(job, annotations, run) {
  return (
    isUnassignedMacOS(job, run) &&
    annotations.some(
      ({ annotation_level, message }) =>
        annotation_level === "failure" && message === acquisitionFailure,
    )
  );
}

export function selectUnassignedMacOS(jobs, run) {
  const matches = jobs.filter((job) => isUnassignedMacOS(job, run));
  if (matches.length !== 1) return undefined;
  const [macOS] = matches;
  // The dependent gate has already failed on macOS and will run again.
  const gates = jobs.filter((job) => job.name === "gate");
  if (
    gates.length !== 1 ||
    gates[0].status !== "completed" ||
    gates[0].conclusion !== "failure"
  ) {
    return undefined;
  }
  return jobs.every(
    (job) =>
      job === macOS ||
      job === gates[0] ||
      (job.status === "completed" &&
        (job.conclusion === "success" ||
          // The dependent gate still checks whether each of these skips was planned.
          (job.conclusion === "skipped" &&
            (jobsThePlanMaySkip.test(job.name) ||
              browserShardNames.has(job.name) ||
              skippedMatrixNames.has(job.name))))),
  )
    ? macOS
    : undefined;
}

class GitHubRequestError extends Error {}
class GateStillWaiting extends Error {}

export function gateResultExitCode(conclusion) {
  if (conclusion === "success") return 0;
  if (conclusion === "cancelled") return 2;
  return 1;
}

function gh(path, args = []) {
  try {
    const output = execFileSync("gh", ["api", ...args, `${repo}/${path}`], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      timeout: 20_000,
    });
    return output.trim() ? JSON.parse(output) : undefined;
  } catch {
    throw new GitHubRequestError(`GitHub request failed for ${path}`);
  }
}

async function waitForAttempt(getRun, attempt) {
  const deadline = Date.now() + 2 * 60 * 60 * 1000;
  const toleratedErrors = 3;
  let consecutiveErrors = 0;
  do {
    try {
      const run = getRun();
      consecutiveErrors = 0;
      if (run.run_attempt >= attempt && run.status === "completed") return run;
    } catch (error) {
      if (!(error instanceof GitHubRequestError)) throw error;
      consecutiveErrors++;
      if (consecutiveErrors > toleratedErrors) throw error;
      console.warn(
        `${error.message} (${consecutiveErrors}/${toleratedErrors}, polling again)`,
      );
    }
    await sleep(60_000);
  } while (Date.now() < deadline);
  const run = getRun();
  if (run.run_attempt >= attempt && run.status === "completed") return run;
  throw new GateStillWaiting(
    `run ${run.id} has no result for attempt ${attempt} (status: ${run.status})`,
  );
}

function retryableJob(run) {
  if (run.run_attempt !== 1 || run.conclusion !== "failure") return undefined;
  const pages = gh(`actions/runs/${run.id}/attempts/1/jobs?per_page=100`, [
    "--paginate",
    "--slurp",
  ]);
  const jobs = pages.flatMap((page) => page.jobs);
  if (jobs.length !== pages[0]?.total_count) return undefined;
  const job = selectUnassignedMacOS(jobs, run);
  if (!job) return undefined;
  const annotations = gh(`check-runs/${job.id}/annotations?per_page=100`, [
    "--paginate",
    "--slurp",
  ]).flat();
  return isMacOSAcquisitionCancellation(job, annotations, run)
    ? job
    : undefined;
}

function sameHead(branch, fullBranch, sha, run) {
  const latest = gh(
    `actions/workflows/gate.yml/runs?event=push&branch=${encodeURIComponent(fullBranch)}&per_page=1`,
  ).workflow_runs[0];
  return (
    latest?.id === run.id &&
    gh(`git/ref/heads/${branch}`).object.sha === sha &&
    gh(`git/ref/heads/${fullBranch}`).object.sha === sha
  );
}

async function main() {
  const [branch, sha] = process.argv.slice(2);
  if (process.argv.length !== 4 || !/^[0-9a-f]{40}$/.test(sha ?? "")) {
    throw new Error(
      "usage: full-gate-with-macos-retry.mjs <branch> <full sha>",
    );
  }
  const launcher = fileURLToPath(new URL("./full-gate.mjs", import.meta.url));
  const runId = execFileSync(process.execPath, [launcher, branch, sha], {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "inherit"],
  }).trim();
  if (!/^[1-9]\d*$/.test(runId))
    throw new Error("launcher did not return a run ID");

  const fullBranches = [fullGateBranch(branch), `full/${branch}`];
  function getRun() {
    const run = gh(`actions/runs/${runId}`);
    if (
      String(run.id) !== runId ||
      run.head_sha !== sha ||
      !fullBranches.includes(run.head_branch) ||
      run.event !== "push" ||
      run.path !== workflow ||
      run.head_repository?.full_name !== "ade-hq/ade"
    ) {
      throw new Error(`unexpected run identity for ${runId}`);
    }
    return run;
  }

  let run = await waitForAttempt(getRun, 1);
  const job = retryableJob(run);
  if (job && !sameHead(branch, run.head_branch, sha, run)) {
    console.log(`Skipping macOS retry because run ${run.id} was superseded`);
  } else if (job) {
    const current = getRun();
    if (current.run_attempt === 1 && current.status === "completed") {
      console.log(`Retrying unassigned macOS job ${job.id} on ${sha}`);
      gh(`actions/jobs/${job.id}/rerun`, ["--method", "POST"]);
    }
    run = await waitForAttempt(getRun, 2);
  }

  console.log(
    `Full gate ${run.id}, attempt ${run.run_attempt}: ${run.conclusion}`,
  );
  process.exitCode = gateResultExitCode(run.conclusion);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  try {
    await main();
  } catch (error) {
    console.error(`full-gate-with-macos-retry: ${error.message}`);
    process.exitCode = error instanceof GateStillWaiting ? 2 : 1;
  }
}
