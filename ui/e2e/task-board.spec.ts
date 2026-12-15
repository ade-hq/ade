import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type {
  Common_Project,
  Common_TaskBoard,
  Common_TaskDetail,
  Common_TaskEvent,
  Common_task_create_args,
  Common_task_update_args,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  epoch,
  roles,
  singleProject,
  teamId,
  teamProject,
  workerRole,
} from "./support/control-core";

const at = "2026-12-15T10:00:00.000Z";
const uuid = (n: number) =>
  `01a254bc-f780-7008-8008-${String(n).padStart(12, "0")}`;

function task(
  n: number,
  title: string,
  status: Common_TaskBoard["status"],
): Common_TaskDetail {
  return {
    id: uuid(n),
    project_id: teamId,
    key: `PAY-${n}`,
    title,
    kind: "implementation",
    state: "open",
    step: "pm",
    status: "waiting",
    board: {
      status,
      position: n * 1024,
      assignees: [],
      labels: [],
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

const main = task(1, "Show refunds in the payment history", "backlog");
if (!main.board) throw new Error("The board fixture needs board data");
main.board.assignees = [
  { kind: "person", id: uuid(21), name: "Maya Chen" },
  { kind: "role", id: workerRole },
  { kind: "person", id: uuid(22), name: "Noah Rivera" },
  { kind: "person", id: uuid(23), name: "Amira Khan" },
  { kind: "person", id: uuid(24), name: "Leo Park" },
];
main.board.labels = ["Payments", "Customer support"];
main.board.pull_request_url = "https://example.com/payments/pull/18";
main.holder = {
  holder: { kind: "role", role_id: workerRole },
  purpose: "work",
  assignment_id: uuid(31),
};
main.step = "worker";
main.status = "working";
main.branch = "refund-history";
main.ci = "passed";
main.body =
  "List partial refunds beside each payment and show when the refund reached the customer.";
main.comment_count = 1;
const child = task(2, "Write refund receipt copy", "done");
child.parent_id = main.id;
const tasks = [
  main,
  child,
  task(3, "Add a receipt search field", "todo"),
  task(4, "Update the payment timeline", "in_progress"),
  task(5, "Review bank transfer labels", "backlog"),
];
const events: Common_TaskEvent[] = [
  {
    n: 1,
    task_id: main.id,
    project_id: teamId,
    kind: "created",
    by: { kind: "owner" },
    at,
    data: {},
  },
  {
    n: 2,
    task_id: main.id,
    project_id: teamId,
    kind: "updated",
    by: { kind: "owner" },
    at,
    data: { comment: "Support asked to show the refund date." },
  },
];

type Setup = FixtureBuild & {
  epoch: string;
  at: string;
  projects: Common_Project[];
  roles: typeof roles;
  tasks: Common_TaskDetail[];
  events: Common_TaskEvent[];
};

// The app uses its production task source and serialization. This fixture
// supplies a complete project snapshot, task events, and one refused create.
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
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let sub = 0;
  let index = 0;
  let ev = 1;
  let seq = setup.events.length;
  let refused = false;
  const subscriptions = new Map<string, number>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const refuse = (id: number, code: string) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code,
        message: "Fixture refusal",
        retryable: false,
        admitted: false,
        details: {},
      },
    });
  const change = (
    task: Common_TaskDetail,
    kind: Common_TaskEvent["kind"],
    data: Common_TaskEvent["data"],
  ) => {
    const event = {
      n: ++seq,
      task_id: task.id,
      project_id: task.project_id,
      kind,
      by: { kind: "owner" } as const,
      at: setup.at,
      data,
    };
    setup.events.unshift(event);
    const sub = subscriptions.get(task.project_id);
    if (sub)
      send({
        t: "evt",
        sub,
        ev: ++ev,
        name: "task.updated",
        data: { task, event },
      });
  };
  function answer(id: number, op: string, args: Record<string, unknown>) {
    const found = setup.tasks.find((task) => task.id === args.task_id);
    switch (op) {
      case "core.status":
        return reply(id, { ...status, limits });
      case "events.subscribe": {
        sub++;
        if (
          Array.isArray(args.topics) &&
          args.topics.includes("tasks") &&
          typeof args.project_id === "string"
        )
          subscriptions.set(args.project_id, sub);
        return reply(id, {
          sub,
          cursor: { epoch: setup.epoch, ev },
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
      }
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
      case "task.get": {
        const ref = args.task as { task_id: string };
        const task = setup.tasks.find((task) => task.id === ref.task_id);
        return task ? reply(id, { task }) : refuse(id, "not_found");
      }
      case "task.events":
        return reply(id, {
          events: setup.events
            .filter((event) => event.task_id === args.task_id)
            .sort((a, b) => b.n - a.n),
          next: null,
        });
      case "mail.list":
        return reply(id, { messages: [], next: null });
      case "task.create": {
        if (!refused) {
          refused = true;
          return refuse(id, "permission_denied");
        }
        const draft = args as Common_task_create_args;
        const template = setup.tasks[0];
        if (!template) return refuse(id, "not_found");
        const created: Common_TaskDetail = {
          ...template,
          id: "01a254bc-f780-7008-8008-000000000007",
          project_id: draft.project_id,
          key: "SITE-1",
          title: draft.title,
          body: draft.body ?? "",
          parent_id: draft.parent_id ?? null,
          state: "open",
          status: "waiting",
          step: "pm",
          holder: null,
          branch: null,
          ci: "none",
          board: {
            status: draft.board?.status ?? "backlog",
            position: 0,
            assignees: draft.board?.assignees ?? [],
            labels: draft.board?.labels ?? [],
            sprint_id: null,
            archived_at: null,
          },
          comment_count: 0,
        };
        setup.tasks.push(created);
        change(created, "created", {});
        return reply(id, { task: created });
      }
      case "task.update": {
        if (!found?.board) return refuse(id, "not_found");
        const update = args as Common_task_update_args;
        if (update.title !== undefined) found.title = update.title;
        if (update.body !== undefined) found.body = update.body;
        if (update.board?.status) found.board.status = update.board.status;
        if (update.board?.labels) found.board.labels = update.board.labels;
        if (update.board_before_id !== undefined) {
          const lane = setup.tasks
            .filter(
              (task) =>
                task.id !== found.id &&
                task.project_id === found.project_id &&
                task.board?.status === found.board?.status,
            )
            .sort(
              (a, b) => (a.board?.position ?? 0) - (b.board?.position ?? 0),
            );
          const before = lane.findIndex(
            (task) => task.id === update.board_before_id,
          );
          lane.splice(before < 0 ? lane.length : before, 0, found);
          for (const [i, task] of lane.entries())
            if (task.board && task.board.position !== i * 1024) {
              task.board.position = i * 1024;
              if (task !== found)
                change(task, "updated", { board: task.board });
            }
        }
        change(found, "updated", { board: found.board });
        return reply(id, { task: found });
      }
      case "task.comment":
        if (!found || typeof args.body !== "string")
          return refuse(id, "not_found");
        found.comment_count = (found.comment_count ?? 0) + 1;
        change(found, "updated", { comment: args.body });
        return reply(id, { task: found });
      case "task.archive":
        if (!found?.board) return refuse(id, "not_found");
        found.board.archived_at = setup.at;
        change(found, "updated", { fields: ["board.archived_at"] });
        return reply(id, { task: found });
      default:
        return refuse(id, "unsupported");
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
          case "core_open": {
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          }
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

async function open(
  page: Page,
  project: Common_Project,
  locale = "en",
  boardTasks = tasks,
) {
  await addCoreBridge<Setup>(page, boardBridge, {
    epoch,
    at,
    projects: [teamProject, singleProject],
    roles,
    tasks: boardTasks,
    events,
  });
  await page.addInitScript(
    (locale) => localStorage.setItem("ade.ui.language.v1", locale),
    locale,
  );
  await page.goto(`/?project=${project.id}&tab=tasks`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(page.locator(".built-in-board")).toBeVisible();
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(() => {
    window.scrollTo({ left: 0, top: 0, behavior: "instant" });
    document
      .querySelector(".project-body")
      ?.scrollTo({ left: 0, top: 0, behavior: "instant" });
  });
  expect(
    await page.evaluate(() => {
      const problems: string[] = [];
      if (document.documentElement.scrollWidth > innerWidth)
        problems.push("Document scrolls sideways");
      const nodes = document.querySelectorAll<HTMLElement>(
        ".board-card-name, .board-column h4, .board-form label, .board-comment, .board-description p",
      );
      for (const element of nodes) {
        if (!element.getClientRects().length) continue;
        const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
          const node = walker.currentNode;
          for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
            const range = new Range();
            range.setStart(node, word.index ?? 0);
            range.setEnd(node, (word.index ?? 0) + word[0].length);
            if (range.getClientRects().length > 1) problems.push(word[0]);
          }
        }
      }
      return problems;
    }),
  ).toEqual([]);
  await shot(page, {
    path: info.outputPath(`board-${name}-${page.viewportSize()?.width}.png`),
    animations: "disabled",
    fullPage: page.viewportSize()?.width === 390,
  });
}

for (const width of [390, 1024, 1200, 1440]) {
  test.describe(`Built-in board at ${width}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });

    test("shows assignment overflow, evidence and task history", async ({
      page,
    }, info) => {
      await open(page, teamProject);
      if (width >= 1024)
        await expect(page.locator("nav.rail .project-list")).toBeVisible();
      if (width >= 1200)
        await expect(page.locator(".workspace > .sections")).toBeVisible();
      const card = page.locator('[data-board-card="PAY-1"]');
      await expect(
        card.getByRole("img", {
          name: /Maya Chen.*Noah Rivera.*Amira Khan.*Leo Park/,
        }),
      ).toBeVisible();
      await expect(card.getByText("+2", { exact: true })).toBeVisible();
      await expect(card).toContainText("1/1 subtasks");
      await expect(card).toContainText("Checks passed");
      await expect(card).toContainText("refund-history");
      await expect(
        card.getByRole("link", { name: "Pull request" }),
      ).toHaveAttribute("href", "https://example.com/payments/pull/18");
      await capture(page, info, "columns-and-avatars");
      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        await expect(page.locator("dialog.drawer[open]")).toBeVisible();
        await capture(page, info, "sections-drawer");
        await page.keyboard.press("Escape");
      }
      await card.getByRole("button", { name: /^PAY-1 / }).click();
      await expect(
        page.getByText("Support asked to show the refund date."),
      ).toBeVisible();
      await expect(
        page.getByRole("button", { name: /PAY-2 Write refund receipt copy/ }),
      ).toBeVisible();
      await expect(
        page.getByRole("heading", { name: "Activity", exact: true }),
      ).toBeVisible();
      await capture(page, info, "detail");
    });

    test("creates a solo task after a refused save preserves the draft", async ({
      page,
    }, info) => {
      await open(page, singleProject, "ru");
      await expect(page.locator(".board-empty")).toHaveText(
        /Здесь можно планировать и отслеживать задачи проекта/,
      );
      await expect(
        page.locator(".built-in-board").getByRole("button"),
      ).toHaveCount(1);
      await capture(page, info, "empty");
      await page.getByRole("button", { name: "Новая задача" }).click();
      await page
        .getByRole("textbox", { name: "Название" })
        .fill("Проверить текст квитанции");
      await page
        .getByRole("textbox", { name: "Описание" })
        .fill("Уточнить дату возврата.");
      await capture(page, info, "create");
      const save = page.getByRole("button", { name: "Сохранить", exact: true });
      await save.click();
      await expect(page.getByRole("alert")).toContainText(
        "У вас нет прав на это изменение.",
      );
      await expect(page.getByRole("textbox", { name: "Название" })).toHaveValue(
        "Проверить текст квитанции",
      );
      await expect(page.getByRole("textbox", { name: "Описание" })).toHaveValue(
        "Уточнить дату возврата.",
      );
      await capture(page, info, "refused");
      await save.click();
      await expect(
        page.getByRole("heading", { name: "Проверить текст квитанции" }),
      ).toBeVisible();
      await expect(page.getByText("Уточнить дату возврата.")).toBeVisible();
    });
  });
}

test("moves with the keyboard and keeps the execution state on the card", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, teamProject);
  const card = page.locator('[data-board-card="PAY-1"]');
  const move = card.getByRole("button", { name: "Move PAY-1", exact: true });
  await card.getByRole("button", { name: /^PAY-1 / }).focus();
  await page.keyboard.press("Tab");
  await expect(move).toBeFocused();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Tab");
  await expect(
    card.getByRole("button", { name: "To do", exact: true }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  const toDo = page.locator('[data-column="todo"]');
  await expect(toDo.locator("[data-board-card]")).toHaveCount(2);
  await expect(toDo.locator("[data-board-card]").last()).toHaveAttribute(
    "data-board-card",
    "PAY-1",
  );
  await expect(card).toContainText("agent working");
  await expect(move).toBeFocused();

  await card.dragTo(toDo.locator('[data-board-card="PAY-3"]'));
  await expect(toDo.locator("[data-board-card]").first()).toHaveAttribute(
    "data-board-card",
    "PAY-1",
  );
  await page.getByRole("combobox", { name: "Labels", exact: true }).click();
  await page
    .getByRole("listbox", { name: "Labels", exact: true })
    .getByRole("option", { name: "Payments", exact: true })
    .click();
  await expect(page.locator("[data-board-card]")).toHaveCount(1);
  await page.getByRole("button", { name: "Work by assignee" }).click();
  await expect(page.getByRole("list", { name: "Maya Chen" })).toContainText(
    "PAY-1",
  );
  await page.getByRole("button", { name: "Board", exact: true }).click();
  await card.getByRole("button", { name: /^PAY-1 / }).click();
  await page.getByRole("button", { name: "Edit task" }).click();
  await page
    .getByRole("textbox", { name: "Title", exact: true })
    .fill("Show partial refunds");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Show partial refunds" }),
  ).toBeVisible();
  await page
    .getByRole("textbox", { name: "Comment", exact: true })
    .fill("Reviewed with support.");
  await page.getByRole("button", { name: "Post comment" }).click();
  await expect(page.getByText("Reviewed with support.")).toBeVisible();
  await page.getByRole("button", { name: "Archive task" }).click();
  await page.getByRole("button", { name: "Archive", exact: true }).click();
  await expect(page.getByText("Archived task", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "All tasks", exact: true }).click();
  await expect(page.locator('[data-board-card="PAY-1"]')).toHaveCount(0);
  await page.getByRole("button", { name: "Archived", exact: true }).click();
  await expect(card).toContainText("Show partial refunds");
});

test("a keyboard move reveals the card past the column cut and keeps its opener", async ({
  page,
}) => {
  const backlog = page.locator('[data-column="backlog"]');
  const toDo = page.locator('[data-column="todo"]');
  const extra = Array.from({ length: 50 }, (_, index) =>
    task(index + 100, `Receipt follow-up ${index + 1}`, "todo"),
  );
  await open(page, teamProject, "en", [...tasks, ...extra]);

  await expect(toDo.locator("[data-board-card]")).toHaveCount(50);
  const source = backlog.locator('[data-board-card="PAY-1"]');
  await source.getByRole("button", { name: /^PAY-1 / }).focus();
  await page.keyboard.press("Tab");
  await expect(
    source.getByRole("button", { name: "Move PAY-1" }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Tab");
  await expect(
    source.getByRole("button", { name: "To do", exact: true }),
  ).toBeFocused();
  await page.keyboard.press("Enter");

  const moved = toDo.locator('[data-board-card="PAY-1"]');
  const opener = moved.getByRole("button", { name: /^PAY-1 / });
  await expect(toDo.locator("[data-board-card]")).toHaveCount(52);
  await expect(toDo.locator("[data-board-card]").last()).toHaveAttribute(
    "data-board-card",
    "PAY-1",
  );
  await expect(moved.getByRole("button", { name: "Move PAY-1" })).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(opener).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(
    page.getByRole("heading", { level: 3, name: main.title }),
  ).toBeFocused();
  await page.getByRole("button", { name: "All tasks", exact: true }).click();
  await expect(opener).toBeFocused();
});

test("Back leaves focus on a tab chosen before the board restores its opener", async ({
  page,
}) => {
  await open(page, teamProject);
  const card = page.getByRole("button", { name: /^PAY-1 / });
  await card.click();
  const tasksTab = page.getByRole("tab", { name: "Tasks", exact: true });
  const back = page.getByRole("button", { name: "All tasks", exact: true });
  await back.evaluate(
    (button, tabId) => {
      const tab = tabId && document.getElementById(tabId);
      if (!(button instanceof HTMLButtonElement) || !tab)
        throw new Error("Expected the Back button and the Tasks tab");
      button.focus();
      button.click();
      tab.focus();
    },
    await tasksTab.getAttribute("id"),
  );
  await expect(card).toBeVisible();
  // Let the queued focus restoration run before checking where focus stayed.
  await page.evaluate(
    () =>
      new Promise<void>((done) =>
        requestAnimationFrame(() => requestAnimationFrame(() => done())),
      ),
  );
  await expect(tasksTab).toBeFocused();
  await page.keyboard.press("ArrowRight");
  await expect(
    page.getByRole("tab", { name: "Agents", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
});
