import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { browserShards, shardNumbers } from "./browser-shards.mjs";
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

  test(`run ${runId}: retry either macOS job, only when the other passed`, () => {
    // The recorded runs predate the second job.
    const passed = jobs.find(
      (job) => job.name === "Windows check and unit tests",
    );
    const second = {
      ...passed,
      id: 1,
      name: "macOS Clippy and loopback tests",
    };
    assert.equal(selectUnassignedMacOS([...jobs, second], attempt), macOS);
    for (const conclusion of [
      "failure",
      "cancelled",
      "timed_out",
      "skipped",
      null,
    ])
      assert.equal(
        selectUnassignedMacOS([...jobs, { ...second, conclusion }], attempt),
        undefined,
        String(conclusion),
      );

    const unassigned = { ...macOS, id: 1, name: second.name };
    assert.equal(
      isMacOSAcquisitionCancellation(unassigned, annotations, attempt),
      true,
    );
    const others = jobs.filter((job) => job !== macOS);
    const first = { ...passed, id: macOS.id, name: macOS.name };
    assert.equal(
      selectUnassignedMacOS([...others, first, unassigned], attempt),
      unassigned,
    );
    // Both without a machine: no retry, and the gate stays red.
    assert.equal(
      selectUnassignedMacOS([...jobs, unassigned], attempt),
      undefined,
    );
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
      "Unit tests (core library control, rest)",
      "Unit tests (core library control, open wait)",
      "Unit tests (core library control, account plan)",
      "Unit tests (core library standing)",
      "Unit tests (core library standing, stopped work)",
      "Unit tests (core library, loopback)",
      "Unit tests (core library tasks, loopback)",
      "Unit tests (core library account plan, loopback)",
      "Unit tests (core library standing, loopback)",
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
        `Browser e2e (WebKit)\${{ (((matrix.shard != 'all') && format(' shard {0}/${browserShards.webkit}', matrix.shard)) || '') }}`,
      ],
      [
        "Browser e2e (Chromium)",
        `Browser e2e (Chromium)\${{ (((matrix.shard != 'all') && format(' shard {0}/${browserShards.chromium}', matrix.shard)) || '') }}`,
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

  const skippedBrowser = (name) =>
    selectUnassignedMacOS(
      [
        ...jobs,
        {
          ...jobs.find((job) => job.name === "Windows check and unit tests"),
          id: 1,
          name,
          conclusion: "skipped",
        },
      ],
      attempt,
    );

  test(`run ${runId}: retry when the plan skipped the phone jobs`, () => {
    for (const engine of [
      "Chromium",
      "WebKit",
      "Chromium 1/2",
      "Chromium 2/2",
      "WebKit 1/2",
      "WebKit 2/2",
      "${{ matrix.name }}",
    ]) {
      const name = `Build phone wasm and run phone e2e (${engine})`;
      assert.equal(skippedBrowser(name), macOS, name);
    }
    const unknown = "Build phone wasm and run phone e2e (Firefox)";
    assert.equal(skippedBrowser(unknown), undefined, unknown);
  });

  test(`run ${runId}: retry when the plan skipped any browser shard`, () => {
    for (const [engine, shards] of [
      [
        "WebKit",
        shardNumbers("webkit").map(
          (shard) => `${shard}/${browserShards.webkit}`,
        ),
      ],
      [
        "Chromium",
        shardNumbers("chromium").map(
          (shard) => `${shard}/${browserShards.chromium}`,
        ),
      ],
    ])
      for (const shard of shards) {
        const name = `Browser e2e (${engine}) shard ${shard}`;
        assert.equal(skippedBrowser(name), macOS, name);
      }
  });

  test(`run ${runId}: reject a skipped browser shard with a wrong number or total`, () => {
    const unexpanded = (engine, total) =>
      `Browser e2e (${engine})\${{ (((matrix.shard != 'all') && format(' shard {0}/${total}', matrix.shard)) || '') }}`;
    for (const name of [
      "Browser e2e (WebKit) shard 6/5",
      "Browser e2e (WebKit) shard 5/5",
      "Browser e2e (WebKit) shard 7/6",
      "Browser e2e (WebKit) shard 0/6",
      `Browser e2e (WebKit) shard ${browserShards.webkit + 1}/${browserShards.webkit}`,
      `Browser e2e (WebKit) shard 0/${browserShards.webkit}`,
      "Browser e2e (Chromium) shard 5/4",
      "Browser e2e (Chromium) shard 4/4",
      `Browser e2e (Chromium) shard ${browserShards.chromium + 1}/${browserShards.chromium}`,
      `Browser e2e (Chromium) shard 0/${browserShards.chromium}`,
      unexpanded("WebKit", 5),
      unexpanded("Chromium", 4),
    ])
      assert.equal(skippedBrowser(name), undefined, name);
  });

  // The recorded runs predate the packaged job, so the sibling is added in memory.
  const packaged = (change) => ({
    ...jobs.find((job) => job.name === "Windows check and unit tests"),
    id: 1,
    name: "Packaged macOS app",
    ...change,
  });
  // GitHub gives a job the plan skipped no runner and no steps.
  const unassigned = { runner_id: null, runner_name: null, steps: [] };

  test(`run ${runId}: retry when the plan skipped the packaged macOS app`, () => {
    assert.equal(
      selectUnassignedMacOS(
        [...jobs, packaged({ conclusion: "skipped", ...unassigned })],
        attempt,
      ),
      macOS,
    );
  });

  test(`run ${runId}: keep the retry when the packaged macOS app succeeded`, () => {
    assert.equal(
      selectUnassignedMacOS(
        [...jobs, packaged({ conclusion: "success" })],
        attempt,
      ),
      macOS,
    );
  });

  test(`run ${runId}: reject a skipped job with an unknown name`, () => {
    for (const name of [
      "Packaged macOS app 2",
      "Packaged macOS app (arm64)",
      "packaged macOS app",
      "Packaged Windows app",
      "Packaged app",
    ]) {
      assert.equal(
        selectUnassignedMacOS(
          [...jobs, packaged({ name, conclusion: "skipped", ...unassigned })],
          attempt,
        ),
        undefined,
        name,
      );
    }
  });

  test(`run ${runId}: reject a packaged macOS app that did not pass or skip`, () => {
    for (const change of [
      { conclusion: "failure" },
      { conclusion: "cancelled" },
      { conclusion: "timed_out" },
      { conclusion: null },
      { status: "in_progress", conclusion: null },
      { status: "queued", conclusion: "skipped", ...unassigned },
    ]) {
      assert.equal(
        selectUnassignedMacOS([...jobs, packaged(change)], attempt),
        undefined,
        JSON.stringify(change),
      );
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
