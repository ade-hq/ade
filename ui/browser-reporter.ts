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

// What a file costs in WebKit and in Chromium. A file without a cost counts one
// per test. Most WebKit costs are hosted screenshot spans in seconds, including
// gaps between shots. Those for local-models and new-project are medians of
// per-file totals of passing test durations from four prior hosted WebKit runs,
// rounded to the nearest second. The Chromium costs are per-file totals of test
// durations from one hosted full run, brought to one processor and divided by
// the average time of a test in the files without a cost.
const fileCosts = new Map<string, [number | undefined, number]>([
  ["agent-hook-status", [undefined, 63]],
  ["approvals", [74, 72]],
  ["ci-headline", [undefined, 58]],
  ["client-icons", [18, 9]],
  ["core-build", [14, 17]],
  ["design-refs", [0, 49]],
  ["dialogue", [34, 47]],
  ["global-roster", [22, 24]],
  ["handover", [100, 153]],
  ["import-plan", [undefined, 47]],
  ["install-client", [4, 3]],
  ["known-at-once", [76, 29]],
  ["local-models", [184, 85]],
  ["meetings", [36, 10]],
  ["model-outcomes", [6, 3]],
  ["navigation-focus", [12, 5]],
  ["new-project", [93, 91]],
  ["overview-summary", [undefined, 42]],
  ["pick-policy", [undefined, 81]],
  ["project-state", [4, 3]],
  ["projects", [106, 42]],
  ["qwen-accounts", [16, 6]],
  ["registries-i18n", [14, 10]],
  ["role-tab", [128, 132]],
  ["roles", [86, 32]],
  ["run-button", [undefined, 34]],
  ["s11-settings", [44, 17]],
  ["setup-checks", [undefined, 23]],
  ["shell", [96, 28]],
  ["task-board", [40, 36]],
  ["team", [160, 84]],
  ["team-tasks", [102, 33]],
  ["terminal", [4, 4]],
  ["usage", [138, 87]],
  ["waiting", [undefined, 59]],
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
    if (!config.shard) return;
    this.baseline = suite.allTests().map((test) => test.id);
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
