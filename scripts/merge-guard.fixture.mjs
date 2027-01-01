import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { parse } from "yaml";
import { browserShards } from "./ci/browser-shards.mjs";

test("the Claude Code selector compares the whole branch and runs without a base", (t) => {
  const workflow = parse(
    readFileSync(
      new URL("../.github/workflows/claude-real.yml", import.meta.url),
      "utf8",
    ),
  );
  const script = workflow.jobs.plan.steps.find(
    (step) => step.id === "paths",
  ).run;
  const repo = mkdtempSync(join(tmpdir(), "ade-claude-paths-"));
  t.after(() => rmSync(repo, { recursive: true, force: true }));
  const git = (...args) => execFileSync("git", args, { cwd: repo });
  git("init", "--quiet");
  function commit(file) {
    writeFileSync(join(repo, file), "changed\n");
    git("add", "--", file);
    git(
      "-c",
      "user.name=ADE Fixture",
      "-c",
      "user.email=fixture@example.invalid",
      "commit",
      "--quiet",
      "-m",
      file,
    );
  }
  const output = join(repo, "result");
  function decision() {
    writeFileSync(output, "");
    execFileSync("bash", ["-e", "-c", script], {
      cwd: repo,
      env: { ...process.env, GITHUB_OUTPUT: output },
      stdio: "pipe",
    });
    return readFileSync(output, "utf8").trim();
  }
  commit("first.md");
  assert.equal(decision(), "needed=true");
  git("update-ref", "refs/remotes/origin/main", "HEAD");
  commit("docs.md");
  assert.equal(decision(), "needed=false");
  mkdirSync(join(repo, "crates/ade-core/src/accounts/extra_usage"), {
    recursive: true,
  });
  commit("crates/ade-core/src/accounts/extra_usage/read.rs");
  commit("last.md");
  assert.equal(decision(), "needed=true");
  for (const [directory, name] of [
    ["src/pty/lifecycle", "handovers.rs"],
    ["src/pty/lifecycle/moves", "relaunch.rs"],
    ["runtime", "claude-managed-version.txt"],
  ]) {
    git("update-ref", "refs/remotes/origin/main", "HEAD");
    const path = `crates/ade-core/${directory}`;
    mkdirSync(join(repo, path), { recursive: true });
    commit(`${path}/${name}`);
    assert.equal(decision(), "needed=true");
  }
});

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
const fixture = JSON.parse(process.env.ADE_FIXTURE);
if (endpoint === "repos/ade-hq/ade/commits/${sha}/check-runs?per_page=100") {
  console.log(JSON.stringify([{ check_runs: fixture.checks.map((check) => ({
    id: check.id, name: check.name, head_sha: "${sha}", status: "completed",
    conclusion: check.conclusion ?? "success", app: { slug: "github-actions" },
    check_suite: { id: check.suite ?? 1 },
  })) }]));
} else if (endpoint === "repos/ade-hq/ade/actions/jobs/1") {
  console.log(JSON.stringify({
    run_id: 5,
    labels: fixture.labels,
    runner_name: fixture.runner,
    runner_group_name: fixture.group,
  }));
} else if (endpoint === "repos/ade-hq/ade/actions/runs/5") {
  console.log(JSON.stringify({
    head_sha: "${sha}",
    head_branch: fixture.branch,
    event: fixture.event,
    path: fixture.path,
    head_repository: { full_name: fixture.repository },
  }));
} else if (endpoint === "repos/ade-hq/ade/actions/workflows/claude-real.yml/runs?branch=full%2FDXVSI%2Ftask&event=push&head_sha=${sha}&per_page=100") {
  console.log(JSON.stringify({workflow_runs: fixture.claudeRuns}));
} else if (endpoint === "repos/ade-hq/ade/actions/runs/6/jobs?filter=latest&per_page=100") {
  console.log(JSON.stringify({jobs: fixture.claudeJobs}));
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
    "Unit tests (core library control, rest)",
    "Unit tests (core library standing)",
    "Unit tests (core library standing, loopback)",
    "Unit tests (core library control, account plan)",
    "Unit tests (core library account plan, loopback)",
    "Unit tests (core library standing, stopped work)",
    "Unit tests (core library open wait, loopback)",
    "Unit tests (core library control, open wait)",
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
    { id: 12, name: libraryJobs[8] },
    { id: 13, name: libraryJobs[9] },
    { id: 14, name: libraryJobs[10] },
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
    { id: 59, name: "Windows loopback binaries and doctests" },
    { id: 60, name: "macOS loopback binaries, integrations and doctests" },
  ];
  const claudeRun = {
    id: 6,
    head_sha: sha,
    head_branch: "full/DXVSI/task",
    head_repository: { full_name: "ade-hq/ade" },
    event: "push",
    path: ".github/workflows/claude-real.yml",
    status: "completed",
    conclusion: "success",
  };
  const passed = { head_sha: sha, status: "completed", conclusion: "success" };
  const plan = {
    ...passed,
    name: "Claude Code paths",
    steps: [{ name: "Claude Code not needed", conclusion: "skipped" }],
  };
  const builds = ["2.1.357", "2.1.358", "2.1.345"].map((version) => ({
    ...passed,
    name: "Claude Code " + version,
  }));
  const hosted = {
    claudeRuns: [claudeRun],
    claudeJobs: [plan, ...builds],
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
    {
      name: "an explicit decision to skip the builds",
      fixture: {
        ...hosted,
        claudeJobs: [
          {
            ...plan,
            steps: [{ name: "Claude Code not needed", conclusion: "success" }],
          },
        ],
      },
      error: null,
    },
    ...[
      ["no Claude Code run", []],
      ["only a probe", [{ ...claudeRun, head_branch: "real/task" }]],
      [
        "an unfinished successor",
        [
          claudeRun,
          { ...claudeRun, id: 7, status: "in_progress", conclusion: null },
        ],
      ],
      ["a failed Claude Code run", [{ ...claudeRun, conclusion: "failure" }]],
    ].map(([name, claudeRuns]) => ({
      name,
      fixture: { ...hosted, claudeRuns },
      error:
        "merge-guard: no successful Claude Code workflow for this full push",
    })),
    {
      name: "no decision",
      fixture: { ...hosted, claudeJobs: builds },
      error:
        'merge-guard: no successful Claude Code job "Claude Code paths" on exact head',
    },
    ...builds.map((build, i) => {
      const replacement = [
        [],
        [{ ...build, conclusion: "failure" }],
        [{ ...build, status: "in_progress", conclusion: null }],
      ][i];
      return {
        name: [
          "missing Claude Code version",
          "failed Claude Code version",
          "unfinished Claude Code version",
        ][i],
        fixture: {
          ...hosted,
          claudeJobs: [
            plan,
            ...builds.filter((b) => b !== build),
            ...replacement,
          ],
        },
        error: `merge-guard: no successful Claude Code job "${build.name}" on exact head`,
      };
    }),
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
