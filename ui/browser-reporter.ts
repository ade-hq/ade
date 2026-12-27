import {
  appendFileSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { cpus } from "node:os";
import { join, relative } from "node:path";
import type {
  FullConfig,
  Reporter,
  Suite,
  TestCase,
  TestResult,
  TestRun,
} from "@playwright/test/reporter";
import { nightTag } from "../scripts/ci/browser-shards.mjs";

// What a file costs in WebKit and in Chromium. A file without a cost counts one
// per test. The costs are per-file totals of test durations from hosted full runs
// of the engine, brought to one processor and divided by the average time of a
// test in the files without a cost.
const fileCosts = new Map<string, [number | undefined, number | undefined]>([
  ["account-skills", [32, undefined]],
  ["add-role", [196, undefined]],
  ["agent-hook-status", [58, 63]],
  ["agent-requests", [29, undefined]],
  ["approvals", [68, 72]],
  ["ci-headline", [51, 58]],
  ["client-icons", [16, 9]],
  ["core-build", [17, 17]],
  ["design-refs", [6, 49]],
  ["dialogue", [42, 47]],
  ["dialogue-roles", [72, undefined]],
  ["global-roster", [22, 24]],
  ["handover", [123, 153]],
  ["import-plan", [46, 47]],
  ["import-rules", [48, undefined]],
  ["install-client", [2, 3]],
  ["known-at-once", [30, 29]],
  ["local-models", [67, 85]],
  ["meetings", [19, 10]],
  ["model-outcomes", [3, 3]],
  ["navigation-focus", [5, 5]],
  ["new-project", [94, 91]],
  ["overview-summary", [39, 42]],
  ["palette", [88, undefined]],
  ["pick-policy", [85, 81]],
  ["profile-recovery", [60, undefined]],
  ["project-state", [3, 3]],
  ["projects", [42, 42]],
  ["qwen-accounts", [6, 6]],
  ["registries-i18n", [9, 10]],
  ["role-recovery", [2, undefined]],
  ["role-tab", [258, 132]],
  ["roles", [29, 32]],
  ["router-import", [51, undefined]],
  ["run-button", [37, 34]],
  ["s11-settings", [18, 17]],
  ["setup-checks", [22, 23]],
  ["shell", [36, 28]],
  ["start-account", [238, 225]],
  ["stop-reasons", [107, undefined]],
  ["task-board", [21, 36]],
  ["task-folders", [75, undefined]],
  ["team", [50, 84]],
  ["team-tasks", [29, 33]],
  ["terminal", [4, 4]],
  ["usage", [59, 87]],
  ["waiting", [57, 59]],
]);

function readOptional(path: string): string | undefined {
  try {
    return readFileSync(path, "utf8").trim();
  } catch {
    return undefined;
  }
}

function cpuQuota() {
  const v2 = readOptional("/sys/fs/cgroup/cpu.max");
  if (v2) return { cpuMax: v2 };
  const quota = readOptional("/sys/fs/cgroup/cpu/cpu.cfs_quota_us");
  const period = readOptional("/sys/fs/cgroup/cpu/cpu.cfs_period_us");
  if (quota && period) return { quotaUs: quota, periodUs: period };
}

export default class BrowserReporter implements Reporter {
  private readonly artifacts: string;
  private readonly files = new Map<string, string>();
  private baseline?: string[];
  private nightOnly: string[] = [];

  constructor(private readonly options: { root: string }) {
    this.artifacts = join(options.root, "artifacts");
  }

  printsToStdio() {
    return false;
  }

  async preprocess({
    config,
    suite,
    testRun,
  }: {
    config: FullConfig;
    suite: Suite;
    testRun: TestRun;
  }) {
    const baseline = suite.allTests().map((test) => test.id);
    // The tests that WebKit runs only in the night run of main, which
    // scripts/ci/lane.mjs recognises. Chromium runs them in every run.
    const nightOnly = suite.suites
      .filter((project) => project.title === "webkit")
      .flatMap((project) => project.allTests())
      .filter((test) => test.tags.includes(nightTag));
    if (process.env.ADE_BROWSER_NIGHT !== "true")
      for (const test of nightOnly) testRun.exclude(test);
    if (!config.shard) return;
    this.baseline = baseline;
    this.nightOnly = nightOnly.map((test) => test.id);
    const webkit = suite.suites[0]?.title === "webkit";
    const weighted = suite.suites
      .flatMap((project) => project.suites)
      .map((fileSuite) => {
        const file = relative(this.options.root, fileSuite.location!.file);
        const spec = /^ui\/e2e\/([^/]+)\.spec\.ts$/.exec(file)?.[1];
        const span = spec ? fileCosts.get(spec)?.[webkit ? 0 : 1] : undefined;
        return { fileSuite, seconds: span ?? fileSuite.allTests().length };
      });
    const bins = Array.from({ length: config.shard.total }, () => ({
      seconds: 0,
      files: [] as Suite[],
    }));
    for (const { fileSuite, seconds } of weighted.sort(
      (a, b) => b.seconds - a.seconds,
    )) {
      const next = bins.reduce((lightest, bin) =>
        bin.seconds < lightest.seconds ? bin : lightest,
      );
      next.files.push(fileSuite);
      next.seconds += seconds;
    }
    testRun.skipSharding();
    // Excluding whole file suites preserves discovery order and skip annotations.
    for (const [index, bin] of bins.entries())
      if (index !== config.shard.current - 1)
        for (const fileSuite of bin.files) testRun.exclude(fileSuite);
  }

  onBegin(config: FullConfig, suite: Suite) {
    mkdirSync(this.artifacts, { recursive: true });
    const fileSuites = suite.suites.flatMap((project) => project.suites);
    for (const fileSuite of fileSuites) {
      const file = relative(this.options.root, fileSuite.location!.file);
      for (const test of fileSuite.allTests()) this.files.set(test.id, file);
    }
    writeFileSync(
      join(this.artifacts, "browser-timings.jsonl"),
      `${JSON.stringify({
        cpuModel: cpus()[0]?.model,
        cpuQuota: cpuQuota(),
        workers: config.workers,
      })}\n`,
    );
    if (this.baseline) {
      writeFileSync(
        join(this.artifacts, "browser-selection.json"),
        JSON.stringify({
          baseline: this.baseline,
          selected: suite.allTests().map((test) => test.id),
          nightOnly: this.nightOnly,
        }),
      );
    }
  }

  onTestEnd(test: TestCase, result: TestResult) {
    appendFileSync(
      join(this.artifacts, "browser-timings.jsonl"),
      `${JSON.stringify({
        file: this.files.get(test.id),
        id: test.id,
        status: result.status,
        durationMs: result.duration,
        worker: result.workerIndex,
        retry: result.retry,
      })}\n`,
    );
  }
}
