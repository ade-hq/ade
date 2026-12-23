import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import test from "node:test";
import { parse } from "yaml";
import { paths, plan, systems, tests, verdict } from "../real-engines.mjs";

const root = new URL("../../../", import.meta.url);
const read = (path) => readFileSync(new URL(path, root), "utf8");
const { on, jobs } = parse(read(".github/workflows/real-engines.yml"));

test("a full run of a branch that changes the local models starts the engines", () => {
  const changed = ["crates/ade-core/src/local_models/managed.rs"];
  assert.deepEqual(plan("push", changed), {
    linux: true,
    macos: false,
    windows: false,
  });
  assert.equal(plan("workflow_dispatch", []).linux, true);
  assert.ok(paths.includes("crates/ade-core/src/local_models"));
  assert.deepEqual(on.push, { branches: ["full/**"] });
});

test("any other branch starts none", () => {
  assert.deepEqual(plan("push", []), {
    linux: false,
    macos: false,
    windows: false,
  });
});

test("each system has its own job, which waits for the plan's word", () => {
  for (const system of Object.keys(systems)) {
    const job = jobs[system];
    assert.ok(
      job.if.includes(`needs.plan.outputs.${system} == 'true'`),
      system,
    );
    assert.equal(
      jobs.plan.outputs[system],
      `\${{ steps.choose.outputs.${system} }}`,
    );
    assert.ok(
      job.steps.some(
        ({ run }) => run === `node scripts/ci/real-engines.mjs run ${system}`,
      ),
      system,
    );
  }
});

test("every real test of the local models has a line, and every line a test", () => {
  const folder = "crates/ade-core/src/local_models/";
  const found = readdirSync(new URL(folder, root), { recursive: true })
    .filter((file) => file.endsWith(".rs"))
    .flatMap((file) =>
      [
        ...read(folder + file.replaceAll("\\", "/")).matchAll(
          /#\[ignore[^\n]*\]\s*(?:async )?fn (real_\w+)/g,
        ),
      ].map(
        ([, name]) =>
          `local_models::${file
            .replaceAll("\\", "/")
            .replace(/\.rs$/, "")
            .replaceAll("/", "::")}::${name}`,
      ),
    );
  assert.deepEqual(tests.map(({ name }) => name).sort(), found.sort());
});

test("a red names the download, the start or the answer", () => {
  const panic = (message) =>
    `running 1 test\n\nthread 'x' (7) panicked at crates/ade-core/src/local_models/managed/tests.rs:324:13:\n${message}\nnote: run with\ntest result: FAILED. 0 passed; 1 failed`;
  for (const [message, start] of [
    ["Some(Download)", "Download failed"],
    ["Some(DigestMismatch)", "Download failed"],
    ["real pinned install finished: Elapsed(())", "Download failed"],
    ["Some(Readiness)", "The engine did not start"],
    ["Some(Process)", "The engine did not start"],
    ["real Ollama started: Elapsed(())", "The engine did not start"],
    [
      "Some(DiskShortage { required: 2, available: 1 })",
      "The package could not be installed",
    ],
    ["assertion `left == right` failed", "Wrong answer"],
  ])
    assert.ok(verdict(panic(message)).startsWith(start), message);
});

test("only a counted test passes", () => {
  assert.equal(verdict("test result: ok. 1 passed; 0 failed"), "");
  for (const output of [
    "running 0 tests\n\ntest result: ok. 0 passed; 0 failed",
    "error[E0425]: cannot find value",
    "",
  ])
    assert.match(verdict(output), /did not run/);
});
