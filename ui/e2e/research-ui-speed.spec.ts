// ADE-77 (UI-4): the speed baseline of the window's interface. A fake core
// serves the team project with 500 and 2000 tasks, and each case measures in
// the page itself, so the numbers come from the engine and not from the test
// driver:
// - start: from the page's navigation start to `[data-ui-ready]` and to the
//   board's first card, the web part of a window start;
// - a section change: from the press on a project tab to the frame in which
//   that tab's content is on screen («Обзор» to «Задачи» and back, «Обзор» to
//   «Агенты»);
// - typing in the board's search: per typed character, the time the input
//   event takes and the time to the next frame, and from the last character
//   to the last change of the board, so a debounced search counts as well.
// Each case runs every measurement several times, writes metrics.json beside
// its output and prints it to the log. It fails only when a screen does not
// come; it judges no number.
import { writeFile } from "node:fs/promises";
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type {
  Common_Project,
  Common_TaskBoard,
  Common_TaskDetail,
} from "../src/ipc/wire.generated";
import { addCoreBridge, type FixtureBuild } from "./support/core-build";
import { epoch, roles, teamId, teamProject } from "./support/control-core";

/** How many times each measurement repeats; the log keeps every sample. */
const repeats = 5;
/**
 * What is typed into the board's search, one character at a time. Its last
 * character narrows the board ("part 1…" of the receipt tasks), so the board
 * has a change to wait for after it.
 */
const query = "receipt screen, part 1";
const at = "2026-12-15T10:00:00.000Z";
/** The first content of each tab that a section change waits for. */
const boardContent = ".built-in-board .board-card";
const overviewContent = ".ov-grid .ov-cell";
const agentsContent = ".agent-row";
const statuses: Common_TaskBoard["status"][] = [
  "backlog",
  "todo",
  "in_progress",
  "done",
];
const words = [
  "receipt",
  "refund",
  "payment",
  "invoice",
  "timeline",
  "label",
  "transfer",
  "history",
];

function task(n: number): Common_TaskDetail {
  const status = statuses[n % statuses.length] ?? "backlog";
  const word = words[n % words.length] ?? "task";
  return {
    id: `01a254bc-f780-7008-8008-${String(n).padStart(12, "0")}`,
    project_id: teamId,
    key: `PAY-${n}`,
    title: `Update the ${word} screen, part ${n}`,
    kind: "implementation",
    state: "open",
    step: "pm",
    status: "waiting",
    board: {
      status,
      position: n * 1024,
      assignees: [],
      labels: n % 3 === 0 ? ["Payments"] : [],
      sprint_id: null,
      archived_at: null,
    },
    comment_count: 0,
    holder: null,
    parent_id: null,
    worktree_id: null,
    branch: null,
    head: null,
    report_id: null,
    stacked_on: null,
    review: null,
    ci: "none",
    outcome: null,
    created_at: at,
    updated_at: at,
    body: "",
    words: [],
    max_review_rounds: 2,
    created_by: { kind: "owner" },
    assignments: [],
    reviews: [],
    verifications: [],
    findings: [],
    same_maker: [],
    checks: [],
    merge: null,
    close: null,
    earlier_closes: [],
  };
}

type Setup = FixtureBuild & {
  epoch: string;
  at: string;
  projects: Common_Project[];
  roles: typeof roles;
  tasks: Common_TaskDetail[];
};

// The smallest core the project page needs: the snapshot, the roles and the
// tasks; every other operation is refused, as a core without that feature
// would.
function speedBridge(setup: Setup) {
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.at,
    build: setup.build,
  };
  const limits = {
    max_frame_bytes: 4_194_304,
    max_inflight: 64,
    max_input_bytes: 65_536,
    input_queue_bytes: 1_048_576,
    max_snapshot_bytes: 2_097_152,
    journal_events: 10_000,
    journal_ms: 600_000,
    max_sub_pending: 2_000,
    max_outbound_bytes: 16_777_216,
    hello_timeout_ms: 5_000,
  };
  const status = {
    core,
    store: {
      state: "ok",
      schema_version: 16,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: setup.at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let sub = 0;
  let index = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev: 1, ok: true, result });
  const refuse = (id: number, code: string) =>
    send({
      t: "res",
      id,
      ev: 1,
      ok: false,
      error: {
        code,
        message: "Fixture refusal",
        retryable: false,
        admitted: false,
        details: {},
      },
    });
  function answer(id: number, op: string, args: Record<string, unknown>) {
    switch (op) {
      case "core.status":
        return reply(id, { ...status, limits });
      case "events.subscribe":
        return reply(id, {
          sub: ++sub,
          cursor: { epoch: setup.epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: setup.projects,
            roles: setup.roles,
            terminals: [],
            operations: [],
            worktrees: [],
            accounts: [],
          },
        });
      case "events.unsubscribe":
        return reply(id, {});
      case "terminal.list":
        return reply(id, { terminals: [] });
      case "worktree.list":
        return reply(id, { worktrees: [] });
      case "account.list":
        return reply(id, { accounts: [] });
      case "role.list":
        return reply(id, {
          roles: setup.roles.filter(
            (role) => role.project_id === args.project_id,
          ),
        });
      case "task.list":
        return reply(id, {
          tasks: setup.tasks.filter(
            (task) => task.project_id === args.project_id,
          ),
          next: null,
        });
      case "task.events":
        return reply(id, { events: [], next: null });
      case "mail.list":
        return reply(id, { messages: [], next: null });
      default:
        return refuse(id, "unknown_op");
    }
  }
  Object.assign(window, {
    isTauri: true,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "desktop_build":
            return setup.desktop;
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "list_repositories":
            return [];
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as {
              t: string;
              id: number;
              op: string;
              args: Record<string, unknown>;
            };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts", "tasks"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t === "req") answer(frame.id, frame.op, frame.args);
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

type Summary = { median: number; max: number; samples: number[] };

function summary(samples: number[]): Summary {
  const sorted = [...samples].sort((a, b) => a - b);
  const round = (value: number) => Math.round(value * 10) / 10;
  return {
    median: round(sorted[Math.floor(sorted.length / 2)] ?? 0),
    max: round(sorted[sorted.length - 1] ?? 0),
    samples: samples.map(round),
  };
}

/** Pages that already record the start (see `recordStart`). */
const recording = new WeakSet<Page>();

/**
 * Records, from the document's own start, when the ready mark and the first
 * board card come into the page: an init script runs before any of the
 * page's scripts, so neither can appear before it watches.
 */
async function recordStart(page: Page) {
  if (recording.has(page)) return;
  recording.add(page);
  await page.addInitScript(() => {
    const seen: { ready?: number; board?: number } = {};
    Reflect.set(window, "ADE_SPEED_START", seen);
    const look = () => {
      if (seen.ready === undefined && document.querySelector("[data-ui-ready]"))
        seen.ready = performance.now();
      if (
        seen.board === undefined &&
        document.querySelector(".built-in-board .board-card")
      )
        seen.board = performance.now();
      if (seen.ready !== undefined && seen.board !== undefined)
        watch.disconnect();
    };
    const watch = new MutationObserver(look);
    watch.observe(document, {
      childList: true,
      subtree: true,
      attributes: true,
      attributeFilter: ["data-ui-ready"],
    });
  });
}

async function open(page: Page, count: number, tab = "tasks") {
  await recordStart(page);
  await addCoreBridge<Setup>(page, speedBridge, {
    epoch,
    at,
    projects: [teamProject],
    roles,
    tasks: Array.from({ length: count }, (_, n) => task(n + 1)),
  });
  await page.goto(`/?project=${teamId}&tab=${tab}`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

/**
 * Milliseconds from the navigation start to the ready mark and to the first
 * board card, as `recordStart` saw them come in.
 */
async function startTimes(page: Page) {
  const seen = await page.waitForFunction(() => {
    const start = Reflect.get(window, "ADE_SPEED_START") as
      { ready?: number; board?: number } | undefined;
    return start?.ready !== undefined && start.board !== undefined
      ? { ready: start.ready, board: start.board }
      : null;
  });
  return (await seen.jsonValue()) as { ready: number; board: number };
}

/**
 * Presses a project tab and waits, frame by frame, for its content; returns
 * the milliseconds from the press to the frame that shows it.
 */
async function switchTab(page: Page, label: string, content: string) {
  return page.evaluate(
    ({ label, content }) =>
      new Promise<number>((done, fail) => {
        const tab = document.querySelector<HTMLElement>(
          `[role="tab"][aria-label="${label}"]`,
        );
        if (!tab) return fail(new Error(`No tab ${label}`));
        const began = performance.now();
        tab.click();
        const look = () => {
          const panel = document.querySelector(
            `[role="tabpanel"][aria-labelledby="${tab.id}"]`,
          );
          // Only content of this tab that is on screen: a hidden panel or a
          // loading line does not count.
          const shown = [
            ...(panel?.querySelectorAll<HTMLElement>(content) ?? []),
          ].some(
            (element) =>
              element.getClientRects().length > 0 &&
              element.checkVisibility() &&
              !element.closest('[aria-busy="true"], [role="status"]'),
          );
          if (shown && !panel?.querySelector('[aria-busy="true"]'))
            return requestAnimationFrame(() => done(performance.now() - began));
          if (performance.now() - began > 10_000)
            return fail(new Error(`No content in ${label}`));
          requestAnimationFrame(look);
        };
        look();
      }),
    { label, content },
  );
}

/**
 * Types the query into the board's search one character per frame, then
 * clears it. Per character: the input event's own time, the time to the next
 * task (the event with the board's update) and the time to the next frame;
 * for the whole query: from the last character to the last change of the
 * board, watched from before that character until it stays still for 400 ms,
 * after which the board must show the query's tasks and only them.
 */
async function typeSearch(page: Page, matching: readonly string[]) {
  return page.evaluate(
    ({ query, matching }) =>
      new Promise<{
        event: number[];
        work: number[];
        frame: number[];
        settled: number;
      }>((done, fail) => {
        const input = document.querySelector<HTMLInputElement>(
          '.built-in-board input[type="search"]',
        );
        const board = document.querySelector(".built-in-board");
        if (!input || !board) return fail(new Error("No board search"));
        const event: number[] = [];
        const work: number[] = [];
        const frame: number[] = [];
        // The next task after the event's own: by then the event and the
        // microtasks it queued (the board's update) have run. A message
        // port is not throttled like a timer, and a headless engine may
        // pace its frames by a timer, so this is the number to compare.
        const nextTask = () =>
          new Promise<number>((next) => {
            const port = new MessageChannel();
            port.port1.onmessage = () => next(performance.now());
            port.port2.postMessage(null);
          });
        const frameAfter = () =>
          new Promise<number>((next) =>
            requestAnimationFrame(() => next(performance.now())),
          );
        const write = (value: string) => {
          input.value = value;
          input.dispatchEvent(
            new InputEvent("input", {
              bubbles: true,
              inputType: "insertText",
            }),
          );
        };
        // The clock and the watch on the board start before the last
        // character, so a board that changes at once counts as well.
        let last = 0;
        let changed = 0;
        const watch = new MutationObserver(() => {
          if (last) changed = performance.now();
        });
        void (async () => {
          input.focus();
          for (let length = 1; length <= query.length; length++) {
            if (length === query.length)
              watch.observe(board, {
                childList: true,
                subtree: true,
                characterData: true,
              });
            const began = performance.now();
            if (length === query.length) last = began;
            write(query.slice(0, length));
            event.push(performance.now() - began);
            work.push((await nextTask()) - began);
            frame.push((await frameAfter()) - began);
          }
          while (performance.now() - (changed || last) < 400)
            await frameAfter();
          watch.disconnect();
          if (!changed)
            return fail(new Error("The board did not change after the query"));
          // The board shows the query's tasks and only them.
          const expected = new Set(matching);
          const shown = [
            ...board.querySelectorAll<HTMLElement>("[data-board-card]"),
          ].map((card) => card.dataset.boardCard ?? "");
          if (!shown.length || shown.some((key) => !expected.has(key)))
            return fail(
              new Error(
                `The board shows ${String(shown.length)} cards, not the query's`,
              ),
            );
          const settled = changed - last;
          write("");
          await frameAfter();
          await new Promise((later) => setTimeout(later, 400));
          done({ event, work, frame, settled });
        })();
      }),
    { query, matching },
  );
}

async function report(info: TestInfo, metrics: object) {
  await writeFile(
    info.outputPath("metrics.json"),
    JSON.stringify(metrics, null, 2),
  );
  // The log keeps the medians and maxima; the samples stay in the file.
  const short = JSON.stringify(metrics, (key, value: unknown) =>
    key === "samples" ? undefined : value,
  );
  console.log(`${info.project.name} ${info.title}\n${short}`);
}

for (const count of [500, 2000]) {
  test(
    `measures start, section changes and search with ${count} tasks`,
    { tag: "@nightly-webkit" },
    async ({ page }, info) => {
      test.setTimeout(240_000);
      await page.setViewportSize({ width: 1440, height: 900 });
      const start = { ready: [] as number[], board: [] as number[] };
      for (let run = 0; run < repeats; run++) {
        await open(page, count);
        const times = await startTimes(page);
        start.ready.push(times.ready);
        start.board.push(times.board);
      }
      await expect(
        page.locator(".built-in-board .board-card").first(),
      ).toBeVisible();

      const sections = {
        overviewToTasks: [] as number[],
        tasksToOverview: [] as number[],
        overviewToAgents: [] as number[],
      };
      await page.getByRole("tab", { name: "Обзор", exact: true }).click();
      await expect(
        page.getByRole("tab", { name: "Обзор", exact: true }),
      ).toHaveAttribute("aria-selected", "true");
      for (let run = 0; run < repeats; run++) {
        sections.overviewToTasks.push(
          await switchTab(page, "Задачи", boardContent),
        );
        sections.tasksToOverview.push(
          await switchTab(page, "Обзор", overviewContent),
        );
        sections.overviewToAgents.push(
          await switchTab(page, "Агенты", agentsContent),
        );
        await switchTab(page, "Обзор", overviewContent);
      }

      await switchTab(page, "Задачи", boardContent);
      const search = {
        event: [] as number[],
        work: [] as number[],
        frame: [] as number[],
      };
      const settled: number[] = [];
      // The board's own rule (TaskBoard.tsx): the key and the title, lower case.
      const matching = Array.from({ length: count }, (_, n) => task(n + 1))
        .filter((item) =>
          `${item.key} ${item.title}`.toLocaleLowerCase("ru").includes(query),
        )
        .map((item) => item.key);
      expect(matching.length).toBeGreaterThan(0);
      for (let run = 0; run < repeats; run++) {
        const typed = await typeSearch(page, matching);
        search.event.push(...typed.event);
        search.work.push(...typed.work);
        search.frame.push(...typed.frame);
        settled.push(typed.settled);
      }

      await report(info, {
        tasks: count,
        engine: info.project.name,
        userAgent: await page.evaluate(() => navigator.userAgent),
        start: { ready: summary(start.ready), board: summary(start.board) },
        sections: {
          overviewToTasks: summary(sections.overviewToTasks),
          tasksToOverview: summary(sections.tasksToOverview),
          overviewToAgents: summary(sections.overviewToAgents),
        },
        search: {
          query,
          eventPerCharacter: summary(search.event),
          workPerCharacter: summary(search.work),
          framePerCharacter: summary(search.frame),
          lastCharacterToSettled: summary(settled),
        },
      });
    },
  );
}
