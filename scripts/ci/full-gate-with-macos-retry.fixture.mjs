import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  gateResultExitCode,
  isMacOSAcquisitionCancellation,
  selectUnassignedMacOS,
} from "./full-gate-with-macos-retry.mjs";

const read = (file) =>
  JSON.parse(
    readFileSync(
      new URL(`./fixtures/ade-255/${file}.json`, import.meta.url),
      "utf8",
    ),
  );

function attemptOf(job) {
  return {
    id: job.run_id,
    run_attempt: job.run_attempt,
    head_sha: job.head_sha,
  };
}

for (const [runId, macOSId] of [
  [49751328179, 153267091251],
  [49771466999, 153332999690],
]) {
  const { jobs, annotations } = read(`run-${runId}`);
  const macOS = jobs.find((job) => job.id === macOSId);
  const attempt = attemptOf(macOS);

  test(`run ${runId}: retry the macOS acquisition cancellation`, () => {
    assert.equal(selectUnassignedMacOS(jobs, attempt), macOS);
    assert.equal(
      isMacOSAcquisitionCancellation(macOS, annotations, attempt),
      true,
    );
  });

  test(`run ${runId}: reject jobs without exact cancellation evidence`, () => {
    for (const change of [
      { runner_id: 1 },
      { runner_id: null },
      { steps: [{ number: 1 }] },
      { steps: null },
      { labels: ["windows-2025"] },
      { name: "macOS retry" },
      { head_sha: "0".repeat(40) },
      { conclusion: "failure" },
      { conclusion: "timed_out" },
      { run_attempt: 2 },
      { run_id: 1 },
      { status: "queued" },
    ]) {
      assert.equal(
        isMacOSAcquisitionCancellation(
          { ...macOS, ...change },
          annotations,
          attempt,
        ),
        false,
        JSON.stringify(change),
      );
    }
    assert.equal(
      isMacOSAcquisitionCancellation(
        macOS,
        annotations.filter(
          (annotation) => annotation.annotation_level === "notice",
        ),
        attempt,
      ),
      false,
    );
  });

  test(`run ${runId}: require success in every independent job`, () => {
    const windows = jobs.find(
      (job) => job.name === "Windows check and unit tests",
    );
    assert.equal(windows?.conclusion, "success");
    for (const conclusion of ["failure", "cancelled", "skipped", null]) {
      const changed = jobs.map((job) =>
        job === windows ? { ...job, conclusion } : job,
      );
      assert.equal(
        selectUnassignedMacOS(changed, attempt),
        undefined,
        String(conclusion),
      );
    }
  });

  test(`run ${runId}: recheck the aggregate when a skippable job was omitted`, () => {
    const cross = jobs.find(
      (job) => job.name === "Check Windows and macOS targets",
    );
    assert.ok(cross);
    assert.equal(
      selectUnassignedMacOS(
        jobs.map((job) =>
          job === cross ? { ...job, conclusion: "skipped" } : job,
        ),
        attempt,
      ),
      macOS,
    );
  });

  test(`run ${runId}: no retry when a unit job failed or was cancelled`, () => {
    // The recorded runs predate the core library's own jobs.
    const unit = jobs.find((job) => job.name === "Unit tests");
    for (const name of [
      "Unit tests (core library)",
      "Unit tests (core library, loopback)",
    ]) {
      const library = { ...unit, id: 1, name };
      assert.equal(selectUnassignedMacOS([...jobs, library], attempt), macOS);
      for (const conclusion of ["failure", "cancelled", "timed_out", null])
        assert.equal(
          selectUnassignedMacOS([...jobs, { ...library, conclusion }], attempt),
          undefined,
          `${name}: ${conclusion}`,
        );
    }
  });

  test(`run ${runId}: retry with GitHub's unexpanded matrix names`, () => {
    const matches = [
      ["Unit tests", "matrix.name"],
      ["Desktop real-core e2e", "Desktop real-core e2e (${{ matrix.suite }})"],
      [
        "Browser e2e (WebKit)",
        "Browser e2e (WebKit)${{ (((matrix.shard != 'all') && format(' shard {0}/3', matrix.shard)) || '') }}",
      ],
      [
        "Browser e2e (Chromium)",
        "Browser e2e (Chromium)${{ (((matrix.shard != 'all') && format(' shard {0}/3', matrix.shard)) || '') }}",
      ],
    ];
    let planned = jobs.filter(
      (job) => job.name !== "Unit tests (loopback and desktop)",
    );
    for (const [name, skippedName] of matches) {
      assert.ok(
        planned.some((job) => job.name.startsWith(name)),
        name,
      );
      planned = planned.map((job) =>
        job.name.startsWith(name)
          ? { ...job, name: skippedName, conclusion: "skipped" }
          : job,
      );
      assert.equal(selectUnassignedMacOS(planned, attempt), macOS, skippedName);
    }
  });
}

test("cancelled runs have no pass or test-failure result", () => {
  assert.equal(gateResultExitCode("success"), 0);
  assert.equal(gateResultExitCode("failure"), 1);
  assert.equal(gateResultExitCode("cancelled"), 2);
});

test("an assigned macOS job is ineligible even with an acquisition annotation", () => {
  const job = read("job-153281992432");
  const { annotations } = read("run-49751328179");
  assert.equal(
    isMacOSAcquisitionCancellation(job, annotations, attemptOf(job)),
    false,
  );
});
