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

// Chromium keeps its measured weights in units of the average test.
const chromiumCosts = new Map<string, number>([
  ["agent-hook-status", 63],
  ["approvals", 72],
  ["ci-headline", 58],
  ["client-icons", 9],
  ["core-build", 17],
  ["design-refs", 49],
  ["dialogue", 47],
  ["global-roster", 24],
  ["handover", 153],
  ["import-plan", 47],
  ["install-client", 3],
  ["known-at-once", 29],
  ["local-models", 85],
  ["meetings", 10],
  ["model-outcomes", 3],
  ["navigation-focus", 5],
  ["new-project", 91],
  ["overview-summary", 42],
  ["pick-policy", 81],
  ["project-state", 3],
  ["projects", 42],
  ["qwen-accounts", 6],
  ["registries-i18n", 10],
  ["role-tab", 132],
  ["roles", 32],
  ["run-button", 34],
  ["s11-settings", 17],
  ["setup-checks", 23],
  ["shell", 28],
  ["start-account", 225],
  ["task-board", 36],
  ["team", 84],
  ["team-tasks", 33],
  ["terminal", 4],
  ["usage", 87],
  ["waiting", 59],
]);

// WebKit ordinary test-seconds on an EPYC 7763, averaged per file from
// hosted runs 52964872490 and 52941279377.
const webkitCosts = new Map<string, number>([
  ["a-ci-stall", 27],
  ["account-choice", 48],
  ["account-holds", 63],
  ["account-hooks", 250],
  ["account-plan", 158],
  ["account-plan-retry", 11],
  ["account-skills", 126],
  ["accounts-search", 41],
  ["add-pm-draft", 20],
  ["add-role", 642],
  ["agent-hook-status", 287],
  ["agent-letters", 14],
  ["agent-limits", 34],
  ["agent-markdown", 230],
  ["agent-requests", 116],
  ["agent-waits", 77],
  ["agents-tree", 70],
  ["answer-language", 162],
  ["approval-deletion", 5],
  ["approval-strictness", 18],
  ["approvals", 292],
  ["background-window", 8],
  ["bar-labels", 60],
  ["chosen-account", 78],
  ["ci-headline", 224],
  ["cleanup-settings", 190],
  ["client-icons", 65],
  ["client-prompts", 165],
  ["codex-task-starts", 29],
  ["comes-back", 124],
  ["core-build", 82],
  ["created-worktree", 14],
  ["daily-backups", 111],
  ["deaf-mark", 12],
  ["design-refs", 27],
  ["dialogue", 269],
  ["dialogue-roles", 380],
  ["engines", 61],
  ["first-message", 43],
  ["folder-changes", 45],
  ["folder-commits", 49],
  ["full-limit", 93],
  ["global-roster", 113],
  ["handed-in", 8],
  ["handover", 586],
  ["held-store", 24],
  ["import-plan", 210],
  ["import-rules", 203],
  ["install-client", 3],
  ["kept-reserve", 55],
  ["known-at-once", 115],
  ["limit-move", 17],
  ["limit-reset", 259],
  ["local-models", 253],
  ["local-server", 25],
  ["low-window", 23],
  ["managed-dialogue", 264],
  ["meetings", 81],
  ["menu-language", 10],
  ["model-outcomes", 11],
  ["moved-press", 24],
  ["navigation-focus", 20],
  ["new-project", 399],
  ["new-project-account", 8],
  ["new-roles-permission", 113],
  ["no-connection", 106],
  ["notice-press", 124],
  ["open-ide", 51],
  ["open-wait", 104],
  ["opencode-accounts", 64],
  ["opencode-start", 103],
  ["option-keys", 29],
  ["overview-summary", 154],
  ["owner-pages-empty", 4],
  ["palette", 591],
  ["past-sessions", 83],
  ["paused-project", 26],
  ["person-stop", 29],
  ["phone-layout", 16],
  ["pick-policy", 472],
  ["placeholder-controls", 16],
  ["plain-words", 25],
  ["profile-recovery", 271],
  ["project-branches", 48],
  ["project-card-state", 112],
  ["project-rail-updates", 4],
  ["project-state", 12],
  ["projects", 140],
  ["projects-terminal-opening", 141],
  ["proposal-questions", 36],
  ["qwen-accounts", 24],
  ["raised", 198],
  ["read-waiting-mail", 62],
  ["recovery-start", 24],
  ["refusal-in-view", 35],
  ["refused-starts", 83],
  ["registries-i18n", 41],
  ["replaced-folder", 9],
  ["request-room", 25],
  ["reread-notice", 17],
  ["research-account-plan", 3],
  ["research-terminal-render", 42],
  ["role-form-layout", 26],
  ["role-menu-permission-space", 3],
  ["role-menu-transitions", 17],
  ["role-name", 19],
  ["role-permission", 170],
  ["role-recovery", 9],
  ["role-tab", 1002],
  ["role-view-header", 119],
  ["roles", 103],
  ["roster-start", 108],
  ["roster-states", 54],
  ["router-import", 218],
  ["run-button", 167],
  ["s11-settings", 73],
  ["self-restart", 97],
  ["setup-checks", 101],
  ["shell", 158],
  ["sign-in-check", 109],
  ["start-account", 1289],
  ["start-reason", 78],
  ["stop-reasons", 235],
  ["store-diagnostics", 53],
  ["strictness", 38],
  ["strictness-overview", 6],
  ["task-actions", 95],
  ["task-board", 67],
  ["task-changes", 63],
  ["task-folders", 243],
  ["team", 220],
  ["team-role", 5],
  ["team-tasks", 151],
  ["terminal", 19],
  ["terminal-attachments", 33],
  ["terminal-blank-after-resize", 6],
  ["terminal-focus", 96],
  ["terminal-keys", 194],
  ["terminal-look", 1],
  ["terminal-repair", 11],
  ["terminal-return", 1],
  ["themes", 57],
  ["undated-limit", 29],
  ["unknown-limit", 22],
  ["unread-audience", 4],
  ["unread-wait", 21],
  ["unrecorded-exit", 14],
  ["usage", 331],
  ["waiting", 172],
  ["who-chose", 42],
  ["window-theme", 14],
  ["worktree-cleanup", 187],
]);

// Restored cases in run 53048106676, as [case count, test-seconds]. The
// runner CPU was unrecorded, so use the largest observed CPU factor (1.521).
const webkitRestoredNightCosts = new Map<string, [number, number]>([
  ["account-choice", [6, 24]],
  ["account-plan-retry", [18, 70]],
  ["add-role", [2, 10]],
  ["adopted-codex-recovery", [1, 2]],
  ["agent-letters", [5, 12]],
  ["approvals", [7, 12]],
  ["comes-back", [1, 2]],
  ["full-limit", [1, 1]],
  ["handed-in", [4, 5]],
  ["launch-notice", [3, 13]],
  ["new-project", [3, 14]],
  ["new-project-account", [7, 10]],
  ["payer-unknown", [1, 3]],
  ["project-branches", [11, 20]],
  ["role-menu-transitions", [3, 8]],
  ["role-permission", [1, 1]],
  ["roster-start", [15, 30]],
  ["router-import", [1, 1]],
  ["sign-in-check", [1, 1]],
  ["start-account", [31, 80]],
  ["unknown-limit", [1, 1]],
  ["unread-audience", [14, 29]],
  ["usage", [25, 38]],
]);

// Mean observed WebKit test duration on the reference CPU, for cases
// without a timing sample.
const webkitSecondsPerCase = 4.5;

function webkitCost(spec: string, file: Suite, night: boolean) {
  const tests = file.allTests();
  const nightCases = tests.filter((test) =>
    test.tags.includes(nightTag),
  ).length;
  const ordinary =
    webkitCosts.get(spec) ?? (tests.length - nightCases) * webkitSecondsPerCase;
  if (!night) return ordinary;
  const [measuredCases, measuredSeconds] = webkitRestoredNightCosts.get(
    spec,
  ) ?? [0, 0];
  return (
    ordinary +
    measuredSeconds +
    Math.max(0, nightCases - measuredCases) * webkitSecondsPerCase
  );
}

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
    const night = process.env.ADE_BROWSER_NIGHT === "true";
    if (!night) for (const test of nightOnly) testRun.exclude(test);
    if (!config.shard) return;
    this.baseline = baseline;
    this.nightOnly = nightOnly.map((test) => test.id);
    const webkit = suite.suites[0]?.title === "webkit";
    const weighted = suite.suites
      .flatMap((project) => project.suites)
      .map((fileSuite) => {
        const file = relative(this.options.root, fileSuite.location!.file);
        const spec = /^ui\/e2e\/(.+)\.spec\.ts$/.exec(file)?.[1] ?? "";
        const seconds = webkit
          ? webkitCost(spec, fileSuite, night)
          : (chromiumCosts.get(spec) ?? fileSuite.allTests().length);
        return { fileSuite, seconds };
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
