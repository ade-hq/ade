#!/usr/bin/env node
// Selects the jobs for gate.yml and quick.yml and writes to GITHUB_OUTPUT.
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { browserShards, shardNumbers } from "./browser-shards.mjs";
import { workBranchFromFull } from "./full-gate-ref.mjs";
import { nativeJobs } from "./native-jobs.mjs";
import { findReusableQuickRun } from "./quick-evidence.mjs";

// LICENSE is read by Cargo and the licence checks.
// The Rust grant-matrix tests embed the control and tasks contracts.
const testInputDocs = new Set([
  "docs/contracts/control.md",
  "docs/contracts/tasks.md",
]);
const docsOnly = (path) =>
  !testInputDocs.has(path) &&
  /^(?:docs\/.+\.md|[^/]+\.md|\.github\/ISSUE_TEMPLATE\/[^/]+)$/.test(path);
const captureSpec = /^ui\/e2e\/(?:concept|research)-[^/]+\.spec\.ts$/;
const conceptBranch = /-(?:design-concept|research)(-webkit)?$/;
const integrationBranch = /(?:^|\/)int-ade-/;

export const diagnosticJobs = [
  "browser-webkit",
  "browser-chromium",
  "phone",
  "unit",
  "check",
  "cross",
  "desktop-smoke",
  "desktop-core",
  "desktop-macos",
  "history-and-dependencies",
  ...Object.keys(nativeJobs),
  "windows-unit-tests",
];

const browserJobs = ["browser-webkit", "browser-chromium"];
const engineOf = (job) => job.replace(/^browser-/, "");
const desktopJobs = ["desktop-smoke", "desktop-core", "desktop-macos"];
const commonJobs = [
  "unit",
  "check",
  ...Object.keys(nativeJobs),
  "history-and-dependencies",
];

// The standalone browser server serves the Vite build without a Rust core.
// The phone suite and desktop real-core suite start native code. Rust builds
// embed ui/dist, so changes to the UI itself remain reachable from Rust jobs.
const pathMap = [
  {
    matches: docsOnly,
    jobs: ["history-and-dependencies"],
  },
  {
    matches: (path) => /^ui\/e2e\/[^/]+\.spec\.ts$/.test(path),
    jobs: [...commonJobs, ...browserJobs],
  },
  {
    // The standalone browser fixtures also read JSON under ade-core.
    matches: (path) => /^crates\/ade-core\/src\/.+\.rs$/.test(path),
    jobs: [...commonJobs, "phone", ...desktopJobs],
  },
];

export const pathMapVersion = 1;

export function gateJobPlan(
  { event, ref },
  { lane, paths, quickRun = "", night = false },
) {
  const refBranch = ref.replace(/^refs\/heads\//, "");
  const branch = workBranchFromFull(refBranch) ?? refBranch;
  const skipped = {};
  if (lane === "green") {
    for (const job of diagnosticJobs)
      skipped[job] = "exact-head gate already passed";
  } else if (lane === "docs") {
    for (const job of diagnosticJobs)
      if (job !== "history-and-dependencies") skipped[job] = "docs-only change";
  } else if (lane === "full") {
    skipped.cross = "cross-target checks run in the Check job";
    if (quickRun)
      skipped.unit = `Linux unit checks passed in quick run ${quickRun}`;
    if (
      event === "push" &&
      branch !== "main" &&
      !integrationBranch.test(branch)
    ) {
      const matches = paths?.map((path) =>
        pathMap.find((rule) => rule.matches(path)),
      );
      if (matches?.length && matches.every(Boolean)) {
        const reachable = new Set(matches.flatMap(({ jobs }) => jobs));
        for (const job of [...browserJobs, ...desktopJobs, "phone"])
          if (!reachable.has(job))
            skipped[job] = `unreachable in path map v${pathMapVersion}`;
      }
    }
  }
  return { version: pathMapVersion, skipped, quickRun, night };
}

function git(...args) {
  return execFileSync("git", args, { encoding: "utf8" });
}

function changedSince(base) {
  if (!/^[0-9a-f]{40}$/.test(base ?? "") || /^0+$/.test(base)) return [];
  try {
    git("cat-file", "-e", `${base}^{commit}`);
    // A move into docs or a capture spec must still expose the old path.
    return git("diff", "--name-only", "--no-renames", "-z", base, "HEAD")
      .split("\0")
      .filter(Boolean);
  } catch {
    return [];
  }
}

function branchChanges() {
  try {
    return changedSince(git("merge-base", "origin/main", "HEAD").trim());
  } catch {
    return [];
  }
}

const requestLimit = 10_000;

function gh(endpoint) {
  return JSON.parse(
    execFileSync("gh", ["api", endpoint], {
      encoding: "utf8",
      stdio: ["ignore", "pipe", "pipe"],
      timeout: requestLimit,
    }),
  );
}

// One request that got no answer once started every job of main again. Such a
// request, or one answered with a 5xx, is asked again up to twice, as long as
// the repeat ends before the deadline. A 4xx is an answer.
const repeatPause = 2;
function ghWithRepeats(endpoint, deadline) {
  for (let repeats = 0; ; repeats++) {
    try {
      return gh(endpoint);
    } catch (error) {
      const repeatEnds = Date.now() + repeatPause * 1000 + requestLimit;
      if (
        repeats === 2 ||
        repeatEnds > deadline ||
        /\bHTTP 4\d\d\b/.test(error.stderr)
      )
        throw error;
      console.error(`Asking GitHub again: ${error.message}`);
      execFileSync("sleep", [String(repeatPause)]);
    }
  }
}

export function isFullPush(run, repository, sha, currentRunId) {
  return (
    run.head_sha === sha &&
    run.conclusion === "success" &&
    run.event === "push" &&
    run.head_branch?.startsWith("full/") &&
    run.head_repository?.full_name === repository &&
    run.path === ".github/workflows/gate.yml" &&
    String(run.id) !== currentRunId
  );
}

export function passedGate(jobs) {
  return jobs.some(
    (job) => job.name === "gate" && job.conclusion === "success",
  );
}

// Reuse a successful counted gate on the exact head. A screenshot run has no
// successful job named gate, including when it runs on full/**.
function greenElsewhere() {
  const {
    GITHUB_REPOSITORY: repository,
    GITHUB_SHA: sha,
    GITHUB_RUN_ID: currentRunId,
  } = process.env;
  const deadline = Date.now() + 60_000;
  try {
    const { workflow_runs: runs } = ghWithRepeats(
      `repos/${repository}/actions/workflows/gate.yml/runs?head_sha=${sha}&event=push&status=success&per_page=100`,
      deadline,
    );
    for (const run of runs) {
      if (!isFullPush(run, repository, sha, currentRunId)) continue;
      const { jobs } = ghWithRepeats(
        `repos/${repository}/actions/runs/${run.id}/jobs?per_page=100`,
        deadline,
      );
      if (passedGate(jobs)) return String(run.id);
    }
  } catch {
    console.error("Could not confirm an earlier full gate");
  }
  return "";
}

function taskLabels(branch) {
  const { GITHUB_REPOSITORY: repository, GITHUB_SHA: sha } = process.env;
  const owner = repository.split("/")[0];
  const head = encodeURIComponent(`${owner}:${branch}`);
  const labels = [];
  // TEAM-JOIN.md names GitHub task branches <member>/<issue>-<short-name>.
  const issue = branch.match(/^[^/]+\/([1-9]\d*)-/)?.[1];
  if (issue) {
    try {
      const task = gh(
        `repos/${repository}/issues/${issue}/labels?per_page=100`,
      );
      labels.push(...task.map(({ name }) => name));
    } catch {
      console.error("Could not read labels from the GitHub task");
    }
  }
  try {
    const pulls = gh(
      `repos/${repository}/pulls?state=open&head=${head}&base=main`,
    );
    const matching = pulls
      .filter(
        (pr) =>
          pr.head.sha === sha &&
          pr.head.ref === branch &&
          pr.head.repo?.full_name === repository,
      )
      .flatMap((pr) => pr.labels.map(({ name }) => name));
    labels.push(...matching);
  } catch {
    console.error("Could not read task labels from the pull request");
  }
  return labels;
}

// A manual run takes a whole job or one shard of a browser job.
function requireShardOfJob(job, shard) {
  if (shard === "all") return;
  if (!browserJobs.includes(job))
    throw new Error(
      `Shard ${shard} does not fit job ${job}: only ${browserJobs.join(" and ")} have shards`,
    );
  if (!shardNumbers(engineOf(job)).includes(shard))
    throw new Error(
      `Shard ${shard} does not fit job ${job}: it has shards 1 to ${browserShards[engineOf(job)]}`,
    );
}

// The night run of main: GitHub starts it by schedule, and when GitHub drops
// one, a manual run with the input `night` stands in for it. Only here is it
// decided whether a run is the night's; the browser runner and the check of its
// receipts both get this answer.
function isNight({ event, ref, shard, night }) {
  if (event === "schedule") return true;
  if (event !== "workflow_dispatch" || night !== "true") return false;
  if (ref !== "refs/heads/main")
    throw new Error(`The night run takes main only, not ${ref}`);
  if (shard !== "all")
    throw new Error(`The night run takes every shard, not shard ${shard}`);
  return true;
}

export function chooseLane(
  { event, ref, job, shard = "all", night },
  { greenRun, mainChanges, workChanges, labels },
) {
  if (isNight({ event, ref, shard, night }))
    return { lane: "full", night: true };
  switch (event) {
    case "pull_request":
      return { lane: "pr" };
    case "workflow_dispatch":
      if (!diagnosticJobs.includes(job))
        throw new Error("Select one diagnostic job from gate.yml");
      requireShardOfJob(job, shard);
      return { lane: "dispatch", job, shard };
    case "push":
      break;
    default:
      return { lane: "full" };
  }

  const branch = ref.replace(/^refs\/heads\//, "");
  const fullRef = branch.startsWith("full/");
  const workBranch = workBranchFromFull(branch) ?? branch;
  if (!fullRef) {
    const green = greenRun();
    if (green) return { lane: "green", green };
  }

  const main = branch === "main";
  const paths = main ? mainChanges() : workChanges();
  if (
    !main &&
    paths.length &&
    paths.every((p) => docsOnly(p) || captureSpec.test(p))
  ) {
    const suffix = workBranch.match(conceptBranch);
    const task = suffix?.[1] ? [] : labels(workBranch);
    if (suffix || task.includes("concept")) {
      return {
        lane:
          suffix?.[1] || task.includes("concept-webkit")
            ? "shots-webkit"
            : "shots",
      };
    }
  }

  if (
    paths.length &&
    paths.every(docsOnly) &&
    !(fullRef && integrationBranch.test(workBranch))
  )
    return { lane: "docs", paths };
  return { lane: fullRef || main ? "full" : "quick", paths };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const options = {
    event: process.env.EVENT,
    ref: process.env.GITHUB_REF || "",
    job: process.env.DIAGNOSTIC_JOB,
    shard: process.env.DIAGNOSTIC_SHARD,
    night: process.env.NIGHT,
  };
  const result = chooseLane(options, {
    greenRun: greenElsewhere,
    mainChanges: () => changedSince(process.env.BEFORE),
    workChanges: branchChanges,
    labels: taskLabels,
  });
  const { lane, green = "", job = "", shard = "all" } = result;
  const workBranch = workBranchFromFull(
    options.ref.replace(/^refs\/heads\//, ""),
  );
  let quickRun = "";
  if (lane === "full" && options.event === "push" && workBranch) {
    try {
      quickRun = findReusableQuickRun(gh, {
        repository: process.env.GITHUB_REPOSITORY,
        branch: workBranch,
        sha: process.env.GITHUB_SHA,
      });
    } catch {
      console.error(
        "Could not confirm an exact-head quick run; running all planned Linux checks",
      );
    }
  }
  const plan = gateJobPlan(options, { ...result, quickRun });
  const { skipped } = plan;
  console.log(`lane=${lane}\ngreen-run=${green}\njob=${job}`);
  // The browser matrix outside the full lane. gate.yml runs every shard in the
  // full lane, and also when a manual run leaves the shard at `all`.
  console.log(`shards=${JSON.stringify([shard])}`);
  console.log(`job-plan=${JSON.stringify(plan)}`);
  console.log(`night=${plan.night}`);
  console.log(`skip-browser=${Boolean(skipped["browser-webkit"])}`);
  console.log(`skip-phone=${Boolean(skipped.phone)}`);
  console.log(`skip-desktop=${Boolean(skipped["desktop-core"])}`);
  console.log(`combined-cross=${lane === "full"}`);
  console.log(`reuse-quick=${Boolean(quickRun)}`);
  console.error(`lane ${lane}${green ? ` (gate passed in run ${green})` : ""}`);
  console.error(`Job plan ${JSON.stringify(plan)}`);
}
