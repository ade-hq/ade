import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

// Use the existing hosted Vitest suite. The CLI is plain Node ESM.
const script = new URL("../../scripts/ci/queue-report.mjs", import.meta.url)
  .href;
const { report }: { report: (records: unknown[]) => string } = await import(
  script
);
const fixture = new URL(
  "../../scripts/ci/fixtures/queue-report/jobs.json",
  import.meta.url,
);
const { jobs, partialRerun } = JSON.parse(readFileSync(fixture, "utf8"));
const run = {
  id: 50680234930,
  run_attempt: 1,
  created_at: "2026-12-20T21:09:03Z",
  updated_at: "2026-12-20T21:47:37Z",
  event: "push",
  status: "completed",
  conclusion: "success",
};

test("measures hosted jobs separately from push wall time", () => {
  const table = report([{ run, jobs }]);
  expect(table).toContain(
    "| macOS check and unit tests | 1 | 4.0 | 2118.0 | 0.0% (0/1) |",
  );
  expect(table).toContain("| 50680234930 | push | success | 4 | 2314 |");
  expect(table).not.toContain("matrix.name");
});

test("keeps running jobs out of final results and unallocated cancellations out of timings", () => {
  const plan = jobs[0];
  const table = report([
    {
      run: { ...run, status: "in_progress", conclusion: null },
      jobs: [
        plan,
        { ...plan, conclusion: "failure" },
        { ...plan, conclusion: "cancelled", runner_id: null },
        {
          ...plan,
          status: "in_progress",
          completed_at: null,
          conclusion: null,
          started_at: "2026-12-20T21:09:10Z",
        },
      ],
    },
  ]);
  expect(table).toContain(
    "| Plan and quick checks | 4 | 4.0 | 175.0 | 66.7% (2/3) | 3 | 2 |",
  );
  expect(table).toContain("| 50680234930 | push | in_progress | 4 | — |");
});

test("uses the first runner across full retries but samples only the final attempt", () => {
  const plan = jobs[0];
  const table = report([
    {
      run: { ...run, run_attempt: 2 },
      jobs: [
        { ...plan, run_attempt: 2, started_at: "2026-12-20T21:10:04Z" },
        { ...plan, conclusion: "failure" },
        { ...plan, runner_id: null, started_at: run.created_at },
      ],
    },
  ]);
  expect(table).toContain("| 50680234930 | push | success | 4 | 2314 |");
  expect(table).toContain(
    "| Plan and quick checks | 1 | 60.0 | 118.0 | 0.0% (0/1) | 1 | 1 |",
  );
});

test("counts carried jobs once and excludes their negative waits", () => {
  const table = report([
    {
      run: {
        ...run,
        id: 50663841990,
        run_attempt: 2,
        conclusion: "failure",
        created_at: "2026-12-20T18:33:46Z",
        updated_at: "2026-12-20T19:27:47Z",
      },
      jobs: partialRerun,
    },
  ]);
  expect(table).toContain("| 50663841990 | push | failure | 3 | 3241 |");
  expect(table).toContain("Jobs: 2. Valid waits: 1. Valid runtimes: 2.");
  expect(table).toContain(
    "| Plan and quick checks | 1 | — | 249.0 | 0.0% (0/1) | 0 | 1 |",
  );
  expect(table).toContain(
    "| Browser e2e (WebKit) shard 3/3 | 1 | 3.0 | 389.0 | 0.0% (0/1) | 1 | 1 |",
  );
});
