#!/usr/bin/env node
import { execFileSync } from "node:child_process";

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
        `repos/ade-hq/ade/commits/${sha}/check-runs?per_page=100`,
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
if (
  gates[0].head_sha !== sha ||
  gates[0].status !== "completed" ||
  gates[0].conclusion !== "success"
)
  fail("latest gate check is not successful on exact head");
if (
  gates[0].app?.slug !== "github-actions" ||
  !Number.isSafeInteger(gates[0].id) ||
  gates[0].id <= 0
)
  fail("gate check is not a GitHub Actions job");
let job;
try {
  job = JSON.parse(
    execFileSync(
      "gh",
      ["api", `repos/ade-hq/ade/actions/jobs/${gates[0].id}`],
      {
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
      },
    ),
  );
} catch {
  fail("could not read gate job");
}
if (
  !Array.isArray(job?.labels) ||
  !job.labels.includes("self-hosted") ||
  !job.labels.includes("ade-ci") ||
  !["ade-ci-01", "ade-ci-02"].includes(job.runner_name) ||
  typeof job.runner_group_name !== "string" ||
  !job.runner_group_name ||
  job.runner_group_name === "GitHub Actions"
)
  fail("gate job is not on the required self-hosted runner");
if (git("status", "--porcelain", "--untracked-files=all"))
  fail("working tree is not clean");
if (dry) console.log(`git merge --ff-only ${sha}`);
else console.log(`merge-guard: approved ${sha}`);
