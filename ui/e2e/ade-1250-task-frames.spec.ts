import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_account_plan_result,
  Common_TaskDetail,
  Common_TaskSummary,
} from "../src/ipc/wire.generated";
import {
  epoch,
  leadRole,
  roles,
  teamId,
  teamProject,
  workerRole,
} from "./support/control-core";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

const at = "2026-12-15T10:00:00.000Z";
const taskId = "01a254bc-f780-7008-8008-000000000001";
const leadAssignment = "01a254bc-f780-7008-8008-000000000005";
const lead = { kind: "role", role_id: leadRole } as const;
// The lead still holds the task. Its queued dispatch has no work assignment.
const summary: Common_TaskSummary = {
  id: taskId,
  project_id: teamId,
  key: "PAY-1",
  title: "Показать возвраты в истории платежей",
  kind: "implementation",
  state: "open",
  step: "lead",
  status: "waiting",
  board: {
    status: "todo",
    position: 1024,
    assignees: [],
    labels: [],
    sprint_id: null,
    archived_at: null,
  },
  comment_count: 0,
  holder: { holder: lead, purpose: "lead", assignment_id: leadAssignment },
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
};
const task: Common_TaskDetail = {
  ...summary,
  body: "",
  words: [],
  max_review_rounds: 2,
  created_by: lead,
  assignments: [
    {
      id: leadAssignment,
      task_id: taskId,
      parent_id: null,
      holder: lead,
      purpose: "lead",
      attempt: 1,
      by: lead,
      note: null,
      subject: null,
      continues: null,
      same_maker_id: null,
      state: "open",
      end: null,
      worker_ended: null,
      generations: [],
      started_at: at,
    },
  ],
  reviews: [],
  verifications: [],
  findings: [],
  same_maker: [],
  checks: [],
  merge: null,
  close: null,
  earlier_closes: [],
  queued_dispatches: [
    {
      op_id: "01a254bc-f780-7008-8008-000000000002",
      task_id: taskId,
      target_role_id: workerRole,
      dispatcher: lead,
      purpose: "work",
      attempt: 1,
      created_at: at,
      superseded_at: null,
      state: "queued",
      error: {
        code: "account_unusable",
        message: "",
        retryable: false,
        admitted: false,
        details: {
          reason: "outside_plan",
          account_id: "01a254bc-f780-7008-8008-000000000003",
        },
      },
    },
  ],
};

type Setup = FixtureBuild & {
  epoch: string;
  at: string;
  summary: Common_TaskSummary;
  task: Common_TaskDetail;
  project: typeof teamProject;
  roles: typeof roles;
  plan: Common_account_plan_result;
  hold: boolean;
};

// The board and task detail read the same queued dispatch. Hold just the
// project's plan reply so the pending frame shows the actual loading state.
function boardBridge(setup: Setup) {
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
  const projects = [setup.project];
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let sub = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const planRead = { asked: false, release: () => undefined as void };
  const delay = new Promise<void>((resolve) => {
    planRead.release = () => resolve();
  });

  let taskRead = false;
  function answer(id: number, op: string, args: Record<string, unknown>) {
    const reply = (result: object) =>
      send({ t: "res", id, ev: 1, ok: true, result });
    switch (op) {
      case "core.status":
        return reply({ ...status, limits });
      case "events.subscribe":
        return reply({
          sub: ++sub,
          cursor: { epoch: setup.epoch, ev: 1 },
          snapshot: {
            core: status,
            projects,
            roles: setup.roles,
            terminals: [],
            operations: [],
            worktrees: [],
            accounts: [],
          },
        });
      case "events.unsubscribe":
        return reply({});
      case "project.list":
        return reply({ root: "/projects", projects });
      case "terminal.list":
        return reply({ terminals: [] });
      case "worktree.list":
        return reply({ worktrees: [] });
      case "account.list":
        return reply({ accounts: [] });
      case "role.list":
        return reply({ roles: setup.roles });
      case "task.list":
        return reply({ tasks: [setup.summary], next: null });
      case "task.get":
        taskRead = true;
        return reply({ task: setup.task });
      case "task.events":
        return reply({ events: [], next: null });
      case "mail.list":
        return reply({ messages: [], next: null });
      case "sprint.list":
        return reply({ sprints: [], next: null });
      case "account.plan.get":
        if (args.project_id === setup.project.id) {
          // A pending reply must leave the desktop's serialized sends free.
          if (setup.hold && taskRead) {
            planRead.asked = true;
            void delay.then(() => reply(setup.plan));
            return;
          }
          return reply(setup.plan);
        }
        break;
    }
    send({
      t: "res",
      id,
      ev: 1,
      ok: false,
      error: {
        code: "unsupported",
        message: "",
        retryable: false,
        admitted: false,
        details: {},
      },
    });
  }

  Object.assign(window, {
    planRead,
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
                features: ["agents", "accounts", "account_plan", "tasks"],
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

async function capture(
  page: Page,
  info: TestInfo,
  notice: Locator,
  name: string,
) {
  await notice.evaluate((element) =>
    element.scrollIntoView({ block: "center" }),
  );
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  await expect(notice).toBeInViewport({ ratio: 1 });
  const problems = await page.evaluate(() => {
    const found: string[] = [];
    if (document.documentElement.scrollWidth > window.innerWidth)
      found.push("document");
    for (const element of document.querySelectorAll<HTMLElement>(
      '.task-detail, .task-detail .task-part, .task-journal-action, .task-detail [role="status"]',
    )) {
      if (element.clientWidth && element.scrollWidth > element.clientWidth + 1)
        found.push(element.className || element.tagName);
    }
    return found;
  });
  expect(problems).toEqual([]);
  await shot(page, {
    path: info.outputPath(
      `a565bbf50-ru-${page.viewportSize()?.width}-${name}.png`,
    ),
    animations: "disabled",
  });
}

const lines = {
  moves:
    "Назначение ждёт свободного аккаунта из плана. adehq сам запустит агента, когда появится место.",
  waits: "Назначение ждёт запуска агента или возвращения аккаунта в план.",
};

for (const width of [390, 1440]) {
  test.describe(`Task at ${width}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });
    for (const setting of ["moves", "waits"] as const) {
      test(setting, async ({ page }, info) => {
        const hold = width === 390 && setting === "moves";
        await addCoreBridge<Setup>(page, boardBridge, {
          epoch,
          at,
          summary,
          task,
          project: teamProject,
          roles: roles.filter((role) => role.project_id === teamId),
          hold,
          plan: {
            mode: "managed",
            revision: 1,
            roles: roles
              .filter((role) => role.project_id === teamId)
              .map(({ id, title }) => ({ id, title })),
            limits: [],
            plan: {
              auto_move: setting === "moves",
              allowed: [
                {
                  account_id: "01a254bc-f780-7008-8008-000000000004",
                  client: "claude_code",
                  spend_cap: null,
                  limit_share_percent: 30,
                  five_hour_share_percent: null,
                },
              ],
              overflow: [],
            },
          },
        });
        await page.addInitScript(() =>
          localStorage.setItem("ade.ui.language.v1", "ru"),
        );
        await page.goto(`/?project=${teamId}&tab=tasks`);
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        await expect(page.locator(".built-in-board")).toBeVisible();
        const card = page.locator('[data-board-card="PAY-1"]');
        await card.getByRole("button", { name: /^PAY-1 / }).click();
        const detail = page.locator(".task-detail");
        const notice = detail.locator(
          '.task-path .role-tab-notice[role="status"]',
        );
        if (width === 390) {
          const toggle = detail.locator(".task-path .task-part-toggle");
          await expect(toggle).toBeVisible();
          if ((await toggle.getAttribute("aria-expanded")) === "false")
            await toggle.click();
        }
        if (hold) {
          await page.waitForFunction(
            () =>
              (window as Window & { planRead?: { asked: boolean } }).planRead
                ?.asked,
          );
          await expect(notice).toHaveText("Передача в очереди");
          await capture(page, info, notice, "plan-pending");
          await page.evaluate(() =>
            (
              window as Window & { planRead?: { release(): void } }
            ).planRead?.release(),
          );
        }
        await expect(notice).toHaveText(lines[setting]);
        await capture(page, info, notice, `${setting}-detail`);
        const dispatch = detail.locator("details.task-journal-action");
        await dispatch
          .getByText("Передать задачу агенту", { exact: true })
          .click();
        const status = dispatch
          .getByRole("status")
          .filter({ hasText: lines[setting] });
        await expect(
          status.getByText(lines[setting], { exact: true }),
        ).toBeVisible();
        await capture(page, info, status, `${setting}-dispatch`);
      });
    }
  });
}
