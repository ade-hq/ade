import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { browserShards } from "./ci/browser-shards.mjs";

test("merge guard accepts only this repository's gate on a hosted runner", async (t) => {
  const directory = mkdtempSync(join(tmpdir(), "ade-merge-guard-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));

  const repo = join(directory, "repo");
  execFileSync("git", ["init", "--quiet", "--object-format=sha1", repo]);
  const tree = execFileSync("git", ["mktree"], {
    cwd: repo,
    input: "",
    encoding: "utf8",
  }).trim();
  const sha = execFileSync(
    "git",
    [
      "-c",
      "user.name=ADE Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit-tree",
      tree,
      "-m",
      "Merge guard fixture",
    ],
    { cwd: repo, encoding: "utf8" },
  ).trim();

  const bin = join(directory, "bin");
  mkdirSync(bin);
  writeFileSync(
    join(bin, "gh"),
    `#!/usr/bin/env node
const endpoint = process.argv.at(-1);
if (endpoint === "repos/ade-hq/ade/commits/${sha}/check-runs?per_page=100") {
  const fixture = JSON.parse(process.env.ADE_FIXTURE);
  console.log(JSON.stringify([{ check_runs: fixture.checks.map((check) => ({
    id: check.id, name: check.name, head_sha: "${sha}", status: "completed",
    conclusion: check.conclusion ?? "success", app: { slug: "github-actions" },
    check_suite: { id: check.suite ?? 1 },
  })) }]));
} else if (endpoint === "repos/ade-hq/ade/actions/jobs/1") {
  const fixture = JSON.parse(process.env.ADE_FIXTURE);
  console.log(JSON.stringify({
    run_id: 5,
    labels: fixture.labels,
    runner_name: fixture.runner,
    runner_group_name: fixture.group,
  }));
} else if (endpoint === "repos/ade-hq/ade/actions/runs/5") {
  const fixture = JSON.parse(process.env.ADE_FIXTURE);
  console.log(JSON.stringify({
    head_sha: "${sha}",
    head_branch: fixture.branch,
    event: fixture.event,
    path: fixture.path,
    head_repository: { full_name: fixture.repository },
  }));
} else {
  process.exit(1);
}
`,
    { mode: 0o755 },
  );

  const guard = fileURLToPath(new URL("./merge-guard.mjs", import.meta.url));
  const libraryJobs = [
    "Unit tests (core library)",
    "Unit tests (core library, loopback)",
    "Unit tests (core library tasks, loopback)",
    "Unit tests (core library control)",
    "Unit tests (core library standing)",
    "Unit tests (core library standing, loopback)",
    "Unit tests (core library control, account plan)",
    "Unit tests (core library account plan, loopback)",
  ];
  const gateCheck = { id: 1, name: "gate" };
  const unitChecks = [
    { id: 2, name: "Unit tests" },
    { id: 3, name: libraryJobs[0] },
    { id: 4, name: libraryJobs[1] },
    { id: 5, name: libraryJobs[2] },
    { id: 6, name: "Unit tests (loopback and desktop)" },
    { id: 7, name: libraryJobs[3] },
    { id: 8, name: libraryJobs[4] },
    { id: 9, name: libraryJobs[5] },
    { id: 10, name: libraryJobs[6] },
    { id: 11, name: libraryJobs[7] },
  ];
  const shardChecks = (engine, total, id) =>
    Array.from({ length: total }, (_, index) => ({
      id: id + index,
      name: `Browser e2e (${engine}) shard ${index + 1}/${total}`,
    }));
  const webkitChecks = shardChecks("WebKit", browserShards.webkit, 30);
  const chromiumChecks = shardChecks("Chromium", browserShards.chromium, 40);
  const browserChecks = [...webkitChecks, ...chromiumChecks];
  const nativeChecks = [
    { id: 50, name: "Windows check and unit tests" },
    { id: 51, name: "macOS check and unit tests" },
    { id: 52, name: "macOS Clippy and loopback tests" },
    { id: 53, name: "Windows loopback and desktop unit tests" },
    { id: 54, name: "Windows loopback standing unit tests" },
    { id: 55, name: "Windows core library unit tests" },
    { id: 58, name: "Windows standing and paid sign-in unit tests" },
    { id: 56, name: "macOS control library tests" },
    { id: 57, name: "macOS remaining loopback tests" },
  ];
  const hosted = {
    labels: ["ubuntu-24.04"],
    runner: "GitHub Actions 7",
    group: "GitHub Actions",
    event: "push",
    branch: "full/DXVSI/task",
    path: ".github/workflows/gate.yml",
    repository: "ade-hq/ade",
    // The check runs of the head, as the API lists them.
    checks: [gateCheck, ...unitChecks, ...browserChecks, ...nativeChecks],
  };
  const cases = [
    { name: "a push run on a hosted runner", fixture: hosted, error: null },
    {
      name: "a push to main on a hosted runner",
      fixture: { ...hosted, branch: "main" },
      error: null,
    },
    {
      // The ruleset counts only the gate check of a push run.
      name: "a manual run: its check does not count for main's ruleset",
      fixture: { ...hosted, event: "workflow_dispatch" },
      error: "merge-guard: gate run is not this repository's own gate workflow",
    },
    {
      name: "a push to a branch that is neither main nor full/",
      fixture: { ...hosted, branch: "DXVSI/task" },
      error: "merge-guard: gate run is not a push to main or to a full/ branch",
    },
    {
      name: "a self-hosted runner",
      fixture: {
        ...hosted,
        labels: ["self-hosted", "linux"],
        runner: "own-runner-1",
        group: "Default",
      },
      error: "merge-guard: gate job is not on a GitHub-hosted runner",
    },
    {
      name: "a pull request's run, perhaps a fork's copy of the workflow",
      fixture: { ...hosted, event: "pull_request", repository: "someone/ade" },
      error: "merge-guard: no gate run of this repository on exact head",
    },
    {
      name: "another repository's run",
      fixture: { ...hosted, repository: "someone/ade" },
      error: "merge-guard: gate run is not this repository's own gate workflow",
    },
    {
      name: "another workflow",
      fixture: { ...hosted, path: ".github/workflows/other.yml" },
      error: "merge-guard: gate run is not this repository's own gate workflow",
    },
    {
      // A quick run (quick.yml) publishes the checks `quick`, `Check` and
      // `Unit tests`, and none named `gate`.
      name: "a quick run only: no check named gate",
      fixture: {
        ...hosted,
        checks: [
          { id: 1, name: "quick" },
          { id: 2, name: "Check" },
        ],
      },
      error: "merge-guard: no gate check run on exact head: run the full gate",
    },
  ];
  const lacks = (name) =>
    `merge-guard: gate run has no successful job "${name}"`;
  const quickUnits = unitChecks.map((check) => ({
    ...check,
    id: check.id + 10,
    suite: 2,
  }));
  const jobCases = [
    [
      "a gate that skipped the unit jobs: the quick run has them",
      [
        gateCheck,
        { id: 2, name: "matrix.name", conclusion: "skipped" },
        ...quickUnits,
      ],
      null,
    ],
    [
      "a gate run from before the core library had its own jobs",
      [
        gateCheck,
        ...unitChecks.filter(({ name }) => !libraryJobs.includes(name)),
      ],
      lacks(libraryJobs[0]),
    ],
    [
      "a gate run with only the core library's job",
      [gateCheck, unitChecks[1]],
      lacks("Unit tests"),
    ],
  ];
  for (const library of libraryJobs) {
    const own = unitChecks.find(({ name }) => name === library);
    const others = [gateCheck, ...unitChecks.filter((check) => check !== own)];
    jobCases.push(
      [`${library} is missing`, others, lacks(library)],
      [
        `${library} is missing and passed in another run only`,
        [...others, ...quickUnits],
        lacks(library),
      ],
      ...["failure", "cancelled", "skipped"].map((conclusion) => [
        `${library} ended as ${conclusion}`,
        [...others, { ...own, conclusion }],
        lacks(library),
      ]),
    );
  }
  const unexpanded = (engine, total) =>
    `Browser e2e (${engine})\${{ (((matrix.shard != 'all') && format(' shard {0}/${total}', matrix.shard)) || '') }}`;
  jobCases.push(
    [
      "a gate that skipped the browser jobs",
      [
        gateCheck,
        ...unitChecks,
        { id: 30, name: unexpanded("WebKit", 6), conclusion: "skipped" },
        { id: 40, name: unexpanded("Chromium", 5), conclusion: "skipped" },
      ],
      null,
    ],
    [
      "a gate run from before Chromium had five shards",
      [
        gateCheck,
        ...unitChecks,
        ...webkitChecks,
        ...shardChecks("Chromium", 4, 40),
      ],
      lacks(chromiumChecks[0].name),
    ],
    [
      // Jobs without a matrix keep their names when the plan skips them.
      "a gate that skipped the native jobs",
      [
        gateCheck,
        ...nativeChecks.map((check) => ({ ...check, conclusion: "skipped" })),
      ],
      null,
    ],
    [
      "a gate run from before macOS had two jobs",
      [gateCheck, ...unitChecks, ...browserChecks, ...nativeChecks.slice(0, 2)],
      lacks("macOS control library tests"),
    ],
    [
      "a gate run from before WebKit had six shards",
      [
        gateCheck,
        ...unitChecks,
        ...shardChecks("WebKit", 5, 30),
        ...chromiumChecks,
      ],
      lacks(`Browser e2e (WebKit) shard 1/${browserShards.webkit}`),
    ],
    [
      "a gate run with the previous WebKit shard count",
      [
        gateCheck,
        ...unitChecks,
        ...shardChecks("WebKit", browserShards.webkit - 1, 30),
        ...chromiumChecks,
      ],
      lacks(`Browser e2e (WebKit) shard 1/${browserShards.webkit}`),
    ],
  );
  for (const native of nativeChecks) {
    const others = [
      gateCheck,
      ...unitChecks,
      ...browserChecks,
      ...nativeChecks.filter((check) => check !== native),
    ];
    jobCases.push(
      [`${native.name} is missing`, others, lacks(native.name)],
      [
        `${native.name} is missing and passed in another run only`,
        [...others, { ...native, id: native.id + 10, suite: 2 }],
        lacks(native.name),
      ],
      ...["failure", "cancelled", "skipped", "timed_out"].map((conclusion) => [
        `${native.name} ended as ${conclusion}`,
        [...others, { ...native, conclusion }],
        lacks(native.name),
      ]),
    );
  }
  for (const shard of browserChecks) {
    const others = [
      gateCheck,
      ...unitChecks,
      ...browserChecks.filter((check) => check !== shard),
    ];
    jobCases.push(
      [`${shard.name} is missing`, others, lacks(shard.name)],
      [
        `${shard.name} is missing and passed in another run only`,
        [...others, { ...shard, id: shard.id + 20, suite: 2 }],
        lacks(shard.name),
      ],
      [
        `${shard.name} ended as cancelled`,
        [...others, { ...shard, conclusion: "cancelled" }],
        lacks(shard.name),
      ],
    );
  }
  for (const [name, checks, error] of jobCases)
    cases.push({ name, fixture: { ...hosted, checks }, error });
  for (const { name, fixture, error } of cases) {
    await t.test(name, () => {
      const result = spawnSync(
        process.execPath,
        [guard, "--dry-run", sha, sha],
        {
          cwd: repo,
          encoding: "utf8",
          env: {
            ...process.env,
            PATH: [bin, process.env.PATH].join(delimiter),
            ADE_FIXTURE: JSON.stringify(fixture),
          },
        },
      );
      if (error === null) {
        assert.equal(result.status, 0, result.stderr);
        assert.equal(result.stdout.trim(), `git merge --ff-only ${sha}`);
      } else {
        assert.equal(result.status, 1, result.stdout);
        assert.equal(result.stderr.trim(), error);
      }
    });
  }
});
