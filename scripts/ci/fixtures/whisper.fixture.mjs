// Runs the two scripts of whisper.yml that decide something: whether the
// transcription runs, and what a red run says about its cause.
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
import { dirname, join } from "node:path";
import test from "node:test";
import { parse } from "yaml";

const { on, jobs } = parse(
  readFileSync(
    new URL("../../../.github/workflows/whisper.yml", import.meta.url),
    "utf8",
  ),
);
const script = (job, name) =>
  jobs[job].steps.find((step) => step.name === name).run;

function inFolder(work) {
  const folder = mkdtempSync(join(tmpdir(), "ade-whisper-"));
  try {
    return work(folder);
  } finally {
    rmSync(folder, { recursive: true });
  }
}

function bash(run, cwd, env) {
  const { status, stdout, stderr } = spawnSync(
    "bash",
    ["--noprofile", "--norc", "-eo", "pipefail", "-c", run],
    { cwd, encoding: "utf8", env: { PATH: process.env.PATH, ...env } },
  );
  assert.equal(status, 0, stderr);
  return stdout;
}

/** What the plan answers for a branch that changes one file after main. */
function selected(event, path) {
  return inFolder((folder) => {
    const git = (...args) =>
      execFileSync(
        "git",
        ["-c", "user.name=t", "-c", "user.email=t@localhost", ...args],
        { cwd: folder, stdio: "pipe" },
      );
    git("init", "--quiet");
    git("commit", "--quiet", "--allow-empty", "-m", "main");
    git("update-ref", "refs/remotes/origin/main", "HEAD");
    mkdirSync(join(folder, dirname(path)), { recursive: true });
    writeFileSync(join(folder, path), "changed");
    git("add", "--all");
    git("commit", "--quiet", "-m", "branch");
    const output = join(folder, "output");
    bash(script("plan", "Check the paths of the meetings"), folder, {
      GITHUB_EVENT_NAME: event,
      GITHUB_OUTPUT: output,
    });
    return readFileSync(output, "utf8").trim();
  });
}

test("the night runs the transcription whatever changed", () => {
  assert.deepEqual(on.schedule, [{ cron: "47 21 * * *" }]);
  assert.equal(selected("schedule", "docs/a.md"), "run=true");
  assert.equal(selected("workflow_dispatch", "docs/a.md"), "run=true");
});

test("a full run transcribes when the meetings, the pins or the test change", () => {
  assert.deepEqual(on.push, { branches: ["full/**"] });
  for (const path of [
    "crates/ade-core/src/meetings.rs",
    "crates/ade-core/src/meetings/engine.rs",
    "crates/ade-core/src/meetings/tests.rs",
    "crates/ade-core/runtime/whisper-pins.json",
    "crates/ade-core/tests/fixtures/meetings/jfk.wav",
    ".github/workflows/whisper.yml",
  ])
    assert.equal(selected("push", path), "run=true", path);
});

test("a full run of any other branch does not", () => {
  for (const path of [
    "crates/ade-core/src/lib.rs",
    "crates/ade-core/runtime/other.lock",
    "ui/src/main.tsx",
  ])
    assert.equal(selected("push", path), "run=false", path);
});

test("a red run names its cause", () => {
  const panic =
    "thread 'x' panicked at crates/ade-core/src/meetings/tests.rs:190:5:\n";
  for (const [log, cause] of [
    [
      `${panic}assertion \`left == right\` failed: Some(Download)`,
      "Download failed",
    ],
    [
      `${panic}the published Whisper engine missed the hosted smoke deadline`,
      "Deadline passed",
    ],
    [
      `${panic}assertion \`left == right\` failed: Some(Engine)`,
      "Import failed after the download: failed: Some(Engine)",
    ],
    [`${panic}assertion failed: view.segments`, "Wrong transcription"],
    ["error[E0425]: cannot find value", "The test did not run"],
  ])
    inFolder((folder) => {
      writeFileSync(join(folder, "whisper.log"), `${log}\n`);
      const said = bash(script("whisper", "Say what failed"), folder, {
        RUNNER_TEMP: folder,
        GITHUB_STEP_SUMMARY: join(folder, "summary"),
      });
      assert.ok(said.startsWith(`::error title=Whisper::${cause}`), said);
    });
});
