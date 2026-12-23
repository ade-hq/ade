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
// per test. The costs are per-file totals of test durations from one hosted full
// run of the engine, brought to one processor and divided by the average time of
// a test in the files without a cost.
const fileCosts = new Map<string, [number | undefined, number | undefined]>([
  ["account-skills", [33, undefined]],
  ["agent-hook-status", [71, 63]],
  ["agent-requests", [30, undefined]],
  ["approvals", [66, 72]],
  ["ci-headline", [55, 58]],
  ["client-icons", [10, 9]],
  ["core-build", [17, 17]],
  ["design-refs", [7, 49]],
  ["dialogue", [49, 47]],
  ["global-roster", [23, 24]],
  ["handover", [136, 153]],
  ["import-plan", [50, 47]],
  ["import-rules", [50, undefined]],
  ["install-client", [2, 3]],
  ["known-at-once", [29, 29]],
  ["local-models", [72, 85]],
  ["meetings", [14, 10]],
  ["model-outcomes", [3, 3]],
  ["navigation-focus", [5, 5]],
  ["new-project", [92, 91]],
  ["overview-summary", [40, 42]],
  ["pick-policy", [83, 81]],
  ["profile-recovery", [58, undefined]],
  ["project-state", [3, 3]],
  ["projects", [38, 42]],
  ["qwen-accounts", [7, 6]],
  ["registries-i18n", [10, 10]],
  ["role-recovery", [2, undefined]],
  ["role-tab", [159, 132]],
  ["roles", [31, 32]],
  ["router-import", [28, undefined]],
  ["run-button", [36, 34]],
  ["s11-settings", [17, 17]],
  ["setup-checks", [24, 23]],
  ["shell", [35, 28]],
  ["start-account", [66, undefined]],
  ["task-board", [22, 36]],
  ["team", [80, 84]],
  ["team-tasks", [38, 33]],
  ["terminal", [4, 4]],
  ["usage", [60, 87]],
  ["waiting", [60, 59]],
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
