import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

test("merge guard verifies the gate runner name", async (t) => {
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
  console.log(JSON.stringify([{ check_runs: [{
    id: 1, name: "gate", head_sha: "${sha}", status: "completed",
    conclusion: "success", app: { slug: "github-actions" },
  }] }]));
} else if (endpoint === "repos/ade-hq/ade/actions/jobs/1") {
  console.log(JSON.stringify({
    labels: ["self-hosted", "linux", "ade-ci"],
    runner_name: process.env.ADE_FIXTURE_RUNNER,
    runner_group_name: "Default",
  }));
} else {
  process.exit(1);
}
`,
    { mode: 0o755 },
  );

  const guard = fileURLToPath(new URL("./merge-guard.mjs", import.meta.url));
  const cases = [
    { runner: "ade-ci-01", exitCode: 0 },
    { runner: "ade-ci-02", exitCode: 0 },
    { runner: "ade-ci-unknown", exitCode: 1 },
  ];
  for (const { runner, exitCode } of cases) {
    await t.test(runner, () => {
      const result = spawnSync(
        process.execPath,
        [guard, "--dry-run", sha, sha],
        {
          cwd: repo,
          encoding: "utf8",
          env: {
            ...process.env,
            PATH: [bin, process.env.PATH].join(delimiter),
            ADE_FIXTURE_RUNNER: runner,
          },
        },
      );
      assert.equal(result.status, exitCode, result.stderr);
      if (exitCode === 0) {
        assert.equal(result.stdout.trim(), `git merge --ff-only ${sha}`);
      } else {
        assert.equal(
          result.stderr.trim(),
          "merge-guard: gate job is not on the required self-hosted runner",
        );
      }
    });
  }
});
