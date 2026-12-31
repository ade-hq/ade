import { expect, test, type Page } from "@playwright/test";
import type {
  Common_Project,
  Common_TaskBoard,
  Common_TaskDetail,
} from "../src/ipc/wire.generated";
import { addCoreBridge, type FixtureBuild } from "./support/core-build";
import { epoch, roles, teamId, teamProject } from "./support/control-core";

import { preview } from "vite";
const at = "2026-12-15T10:00:00.000Z";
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

async function prepare(page: Page, count: number) {
  await recordStart(page);
  await addCoreBridge<Setup>(page, speedBridge, {
    epoch,
    at,
    projects: [teamProject],
    roles,
    tasks: Array.from({ length: count }, (_, n) => task(n + 1)),
  });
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

type Start = { ready: number; board: number; gap: number };

function quartiles(values: number[]) {
  const sorted = [...values].sort((a, b) => a - b);
  const at = (fraction: number) => {
    const index = (sorted.length - 1) * fraction;
    const start = sorted[Math.floor(index)]!;
    const end = sorted[Math.ceil(index)]!;
    return Number((start + (end - start) * (index % 1)).toFixed(2));
  };
  return { q1: at(0.25), median: at(0.5), q3: at(0.75) };
}

for (const count of [500, 2000]) {
  test(`ADE-77 alternating starts with ${count} tasks`, async ({ browser }) => {
    test.setTimeout(480_000);
    const builds = [
      { name: "main", port: 14720 },
      { name: "control", port: 14721 },
      { name: "join", port: 14722 },
    ];
    const servers = [];
    const pages: Page[] = [];
    const samples: Start[][] = [[], [], []];
    try {
      for (const build of builds.slice(1)) {
        servers.push(
          await preview({
            configFile: false,
            root: build.name === "join" ? "base/ui" : "ui",
            base: "./",
            preview: { host: "127.0.0.1", port: build.port, strictPort: true },
          }),
        );
      }
      for (const { port } of builds) {
        const page = await browser.newPage({
          baseURL: `http://127.0.0.1:${port}`,
          viewport: { width: 1440, height: 900 },
          colorScheme: "dark",
          locale: "ru-RU",
        });
        pages.push(page);
        await prepare(page, count);
      }
      for (let run = 0; run < 42; run++) {
        for (let offset = 0; offset < builds.length; offset++) {
          const index = (run + offset) % builds.length;
          const build = builds[index]!;
          const page = pages[index]!;
          await page.goto(`/?project=${teamId}&tab=tasks`);
          const { ready, board } = await startTimes(page);
          const sample = { ready, board, gap: board - ready };
          console.log(
            "ADE77_START " +
              JSON.stringify({
                count,
                build: build.name,
                run: run + 1,
                warmup: run < 2,
                ...sample,
              }),
          );
          if (run >= 2) samples[index]!.push(sample);
        }
      }
      for (const [index, build] of builds.entries()) {
        const warm = samples[index]!;
        expect(warm).toHaveLength(40);
        console.log(
          "ADE77_SUMMARY " +
            JSON.stringify({
              count,
              build: build.name,
              measured: warm.length,
              ready: quartiles(warm.map((sample) => sample.ready)),
              board: quartiles(warm.map((sample) => sample.board)),
              gap: quartiles(warm.map((sample) => sample.gap)),
            }),
        );
      }
    } finally {
      await Promise.all(pages.map((page) => page.close()));
      for (const server of servers) server.httpServer.close();
    }
  });
}
