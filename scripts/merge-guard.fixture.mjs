import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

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
    id: check.id, name: "gate", head_sha: "${sha}", status: "completed",
    conclusion: check.conclusion, app: { slug: "github-actions" },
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
  const hosted = {
    labels: ["ubuntu-24.04"],
    runner: "GitHub Actions 7",
    group: "GitHub Actions",
    event: "push",
    path: ".github/workflows/gate.yml",
    repository: "ade-hq/ade",
    // Gate checks of the head, as the API lists them; the higher id is newer.
    // The skipped one is a quick run's: its `gate` job is skipped.
    checks: [{ id: 1, conclusion: "success" }],
  };
  const cases = [
    { name: "a push run on a hosted runner", fixture: hosted, error: null },
    {
      name: "a manual run on a hosted runner",
      fixture: { ...hosted, event: "workflow_dispatch" },
      error: null,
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
      name: "a quick run only: its gate is skipped",
      fixture: { ...hosted, checks: [{ id: 1, conclusion: "skipped" }] },
      error: "merge-guard: only quick runs on exact head: run the full gate",
    },
    {
      name: "a full run, then a quick push of the same commit",
      fixture: {
        ...hosted,
        checks: [
          { id: 1, conclusion: "success" },
          { id: 2, conclusion: "skipped" },
        ],
      },
      error: null,
    },
    {
      name: "a failed full run, then a quick push of the same commit",
      fixture: {
        ...hosted,
        checks: [
          { id: 1, conclusion: "failure" },
          { id: 2, conclusion: "skipped" },
        ],
      },
      error: "merge-guard: latest gate check is not successful on exact head",
    },
  ];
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
