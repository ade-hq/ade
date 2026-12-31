import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_Project,
  Common_Sprint,
  Common_SprintOutcomeTask,
  Common_sprint_create_args,
  Common_sprint_update_args,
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
  sprints?: Common_Sprint[];
  outsideTaskFeed?: string;
  archiveOnComplete?: string;
  refuseSprintCreate?: boolean;
  holdCompletion?: boolean;
  loseCompletionReply?: boolean;
};

type BoardFixture = {
  updateTaskTitle: (key: string, title: string) => void;
  renameSprintFromCli: (id: string, name: string) => void;
  completeElsewhere: (id: string) => void;
  releaseCompletion: () => void;
  completionRequests: string[];
  completions: number;
  listsAfterCompletion: number;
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
      schema_version: setup.sprints ? 17 : 16,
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
  const refuse = (
    id: number,
    code: string,
    details: Record<string, unknown> = {},
  ) =>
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
        details,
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
  const sprintRows = (sprint: Common_Sprint) =>
    setup.tasks.filter(
      (task) =>
        task.project_id === sprint.project_id &&
        task.board?.sprint_id === sprint.id,
    );
  const sprintTask = (task: Common_TaskDetail) => ({
    task_id: task.id,
    key: task.key,
    title: task.title,
    status: task.board?.status ?? "backlog",
  });
  const previewOf = (sprint: Common_Sprint, destination_id: string | null) => {
    const rows = sprintRows(sprint);
    const tasks = rows
      .filter(
        (task) => task.board?.status !== "done" && !task.board?.archived_at,
      )
      .map(sprintTask);
    const staying = rows
      .filter(
        (task) => task.board?.status === "done" || task.board?.archived_at,
      )
      .map((task) => ({
        ...sprintTask(task),
        reason: task.board?.status === "done" ? "done" : "archived",
      }));
    return {
      sprint_id: sprint.id,
      destination_id,
      tasks,
      staying,
      preview_token: JSON.stringify([
        sprint.id,
        destination_id,
        ...tasks.map((task) => task.task_id),
      ]),
    };
  };
  const completeSprint = (
    sprint: Common_Sprint,
    preview: ReturnType<typeof previewOf>,
  ) => {
    const destination = preview.destination_id;
    const tasks = sprintRows(sprint).map((task): Common_SprintOutcomeTask => ({
      ...sprintTask(task),
      outcome:
        task.board?.status === "done"
          ? { kind: "done" }
          : task.board?.archived_at
            ? { kind: "archived" }
            : { kind: "moved", destination_id: destination },
    }));
    sprint.state = "completed";
    sprint.outcome = { destination_id: destination, tasks };
    for (const task of sprintRows(sprint)) {
      if (
        task.board &&
        preview.tasks.some((item) => item.task_id === task.id)
      ) {
        task.board.sprint_id = destination;
        change(task, "updated", {
          board: task.board,
          fields: ["board.sprint_id"],
        });
      }
    }
  };
  const receipts = new Map<string, Common_Sprint>();
  const boardFixture: BoardFixture = {
    updateTaskTitle(key, title) {
      const task = setup.tasks.find((row) => row.key === key);
      if (!task) throw new Error(`Unknown fixture task ${key}`);
      task.title = title;
      change(task, "updated", { fields: ["title"] });
    },
    renameSprintFromCli(id, name) {
      const sprint = setup.sprints?.find((row) => row.id === id);
      if (!sprint) throw new Error(`Unknown fixture sprint ${id}`);
      sprint.name = name;
      const sub = subscriptions.get(sprint.project_id);
      if (!sub) throw new Error("The sprint board has no task subscription");
      send({
        t: "evt",
        sub,
        ev: ++ev,
        name: "sprint.changed",
        data: {
          project_id: sprint.project_id,
          sprint_id: id,
          action: "updated",
        },
      });
    },
    completeElsewhere(id) {
      const sprint = setup.sprints?.find((row) => row.id === id);
      if (!sprint) throw new Error(`Unknown fixture sprint ${id}`);
      completeSprint(sprint, previewOf(sprint, null));
    },
    releaseCompletion() {},
    completionRequests: [],
    completions: 0,
    listsAfterCompletion: 0,
  };
  const completionDelay = setup.holdCompletion
    ? new Promise<void>((resolve) => {
        boardFixture.releaseCompletion = () => resolve();
      })
    : undefined;
  function answer(
    id: number,
    op: string,
    args: Record<string, unknown>,
    opId?: string,
  ) {
    const found = setup.tasks.find((task) => task.id === args.task_id);
    const sprints = setup.sprints?.filter(
      (sprint) => sprint.project_id === args.project_id,
    );
    const sprint = sprints?.find((sprint) => sprint.id === args.sprint_id);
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
            (task) =>
              task.project_id === args.project_id &&
              task.key !== setup.outsideTaskFeed,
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
      case "sprint.list":
        if (boardFixture.completions) boardFixture.listsAfterCompletion++;
        return sprints
          ? reply(id, {
              sprints: sprints.map((row) => ({ ...row, outcome: undefined })),
              next_before: null,
            })
          : refuse(id, "unknown_op");
      case "sprint.get":
        return sprint
          ? reply(id, { sprint, events: [] })
          : refuse(id, "not_found");
      case "sprint.create": {
        if (setup.refuseSprintCreate) {
          setup.refuseSprintCreate = false;
          return refuse(id, "permission_denied");
        }
        const draft = args as Common_sprint_create_args;
        const sprint: Common_Sprint = {
          ...draft,
          id: "01a254bc-f780-7008-8008-000000000180",
          state: "planned",
        };
        setup.sprints?.push(sprint);
        return reply(id, { sprint });
      }
      case "sprint.update":
        if (!sprint || sprint.state === "completed")
          return refuse(id, "conflict", { reason: "sprint_completed" });
        Object.assign(sprint, (args as Common_sprint_update_args).patch);
        return reply(id, { sprint });
      case "sprint.start":
        if (!sprint || sprint.state !== "planned")
          return refuse(id, "conflict");
        if (sprints?.some((item) => item.state === "active"))
          return refuse(id, "conflict", { reason: "sprint_already_active" });
        sprint.state = "active";
        return reply(id, { sprint });
      case "sprint.preview":
      case "sprint.complete": {
        const receipt = opId ? receipts.get(opId) : undefined;
        if (op === "sprint.complete" && receipt)
          return reply(id, { sprint: receipt });
        if (sprint?.state !== "active")
          return refuse(id, "conflict", { reason: "sprint_not_active" });
        const destination =
          typeof args.destination_id === "string" ? args.destination_id : null;
        if (
          destination &&
          !sprints?.some(
            (sprint) => sprint.id === destination && sprint.state === "planned",
          )
        )
          return refuse(id, "invalid_argument");
        if (op === "sprint.preview")
          return reply(id, previewOf(sprint, destination));
        if (setup.archiveOnComplete) {
          const archived = sprintRows(sprint).find(
            (task) => task.key === setup.archiveOnComplete,
          );
          setup.archiveOnComplete = undefined;
          if (archived?.board) {
            archived.board.archived_at = setup.at;
            change(archived, "updated", { fields: ["board.archived_at"] });
          }
        }
        const preview = previewOf(sprint, destination);
        if (args.preview_token !== preview.preview_token)
          return refuse(id, "conflict", {
            reason: "sprint_preview_changed",
            preview,
          });
        if (!opId) throw new Error("Sprint completion needs an operation ID");
        completeSprint(sprint, preview);
        receipts.set(opId, structuredClone(sprint));
        boardFixture.completions++;
        if (setup.loseCompletionReply) {
          setup.loseCompletionReply = false;
          throw new Error("Fixture lost the completion reply");
        }
        return reply(id, { sprint });
      }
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
            sprint_id: draft.board?.sprint_id ?? null,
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
        if (update.board?.sprint_id !== undefined)
          found.board.sprint_id = update.board.sprint_id;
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
    boardFixture,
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
            subscriptions.clear();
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
              op_id?: string;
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
            if (frame.t === "req") {
              if (frame.op === "sprint.complete") {
                boardFixture.completionRequests.push(frame.op_id ?? "");
                if (completionDelay) await completionDelay;
              }
              answer(frame.id, frame.op, frame.args, frame.op_id);
            }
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
  sprintSetup?: Pick<
    Setup,
    | "sprints"
    | "outsideTaskFeed"
    | "archiveOnComplete"
    | "refuseSprintCreate"
    | "holdCompletion"
    | "loseCompletionReply"
  >,
) {
  await addCoreBridge<Setup>(page, boardBridge, {
    epoch,
    at,
    projects: [teamProject, singleProject],
    roles,
    tasks: boardTasks,
    events,
    ...sprintSetup,
  });
  await page.addInitScript(
    (locale) => localStorage.setItem("ade.ui.language.v1", locale),
    locale,
  );
  await page.goto(`/?project=${project.id}&tab=tasks`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(page.locator(".built-in-board")).toBeVisible();
}

async function capture(
  page: Page,
  info: TestInfo,
  name: string,
  extraText = "",
  clippedWord = "",
) {
  await page.evaluate(() => {
    window.scrollTo({ left: 0, top: 0, behavior: "instant" });
    document
      .querySelector(".project-body")
      ?.scrollTo({ left: 0, top: 0, behavior: "instant" });
  });
  const problems = await page.evaluate(
    ({ extraText, clippedWord }) => {
      const problems: string[] = [];
      if (document.documentElement.scrollWidth > innerWidth)
        problems.push("Document scrolls sideways");
      const projectBody = document.querySelector(".project-body");
      if (
        clippedWord &&
        projectBody &&
        projectBody.scrollWidth > projectBody.clientWidth
      )
        problems.push("Project body scrolls sideways");
      if (clippedWord) {
        for (const card of document.querySelectorAll<HTMLElement>(
          "[data-board-card]",
        )) {
          if (card.scrollWidth > card.clientWidth)
            problems.push(`Card ${card.dataset.boardCard} scrolls sideways`);
        }
      }
      const nodes = document.querySelectorAll<HTMLElement>(
        ".board-card-name, .board-column h4, .board-form label, .board-comment, .board-description p" +
          extraText,
      );
      for (const element of nodes) {
        if (!element.getClientRects().length) continue;
        const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
          const node = walker.currentNode;
          for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
            if (word[0] === clippedWord) continue;
            const range = new Range();
            range.setStart(node, word.index ?? 0);
            range.setEnd(node, (word.index ?? 0) + word[0].length);
            if (range.getClientRects().length > 1) problems.push(word[0]);
          }
        }
      }
      return problems;
    },
    { extraText, clippedWord },
  );
  expect.soft(problems).toEqual([]);
  await shot(page, {
    path: info.outputPath(`board-${name}-${page.viewportSize()?.width}.png`),
    animations: "disabled",
    fullPage: page.viewportSize()?.width === 390,
  });
}

function captureSprint(page: Page, info: TestInfo, name: string) {
  return capture(
    page,
    info,
    name,
    ", .sprint-title, .sprint-goal, .sprint-panel label, .sprint-facts li, .sprint-options .dropdown-option-label, .sprint-row-label",
    sprintStressTitle,
  );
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
      const title = page.getByRole("heading", { level: 3, name: main.title });
      await expect(title).toHaveAttribute("title", main.title);
      await expect(title).toHaveCSS("overflow-wrap", "anywhere");
      await expect(title).toHaveCSS("text-overflow", "clip");
      await expect(
        page.getByText("Board assignees", { exact: true }),
      ).toBeVisible();
      expect(
        await title.evaluate(
          (heading) =>
            heading.scrollWidth <= heading.clientWidth + 1 &&
            heading.scrollHeight <= heading.clientHeight + 1,
        ),
      ).toBe(true);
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

for (const width of [390, 1440]) {
  test(
    `ADE-77 search keeps ordered cards and counts across columns at ${width}px`,
    {
      annotation: [
        {
          type: "why-widths",
          description:
            "The stacked phone board and the desktop columns share the query.",
        },
        {
          type: "why-engines",
          description:
            "Check the same live search and clear sequence in the window and phone engines.",
        },
      ],
    },
    async ({ page }) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await open(page, teamProject, "en", [
        task(7, "Refund receipt", "todo"),
        task(6, "Payment history", "done"),
        task(5, "Refund receipt", "backlog"),
        task(4, "Refund review", "in_progress"),
        task(3, "Refund review", "todo"),
        task(2, "Bank transfer", "backlog"),
        task(1, "Refund receipt", "backlog"),
      ]);
      const board = page.locator(".board-columns");
      const search = page.getByRole("searchbox", {
        name: "Search by title or key",
        exact: true,
      });
      const expectBoard = async (keys: number[][]) => {
        const columns = board.locator("[data-column]");
        await expect(columns).toHaveCount(4);
        for (const [index, expected] of keys.entries()) {
          const column = columns.nth(index);
          const count = column.locator(".board-column-head .count");
          if (expected.length)
            await expect(count).toHaveText(String(expected.length));
          else await expect(count).toHaveCount(0);
          const cards = column.locator("[data-board-card]");
          await expect(cards).toHaveCount(expected.length);
          for (const [position, key] of expected.entries()) {
            await expect(cards.nth(position)).toHaveAttribute(
              "data-board-card",
              `PAY-${key}`,
            );
          }
        }
      };

      const whole = [[1, 2, 5], [3, 7], [4], [6]];
      await expectBoard(whole);
      await search.fill("refund");
      await expectBoard([[1, 5], [3, 7], [4], []]);
      await search.pressSequentially(" receipt");
      await expectBoard([[1, 5], [7], [], []]);
      await search.pressSequentially(" missing");
      await expect(
        page.getByText("No tasks match these filters."),
      ).toBeVisible();
      await expectBoard([[], [], [], []]);
      await search.clear();
      await expectBoard(whole);
    },
  );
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

  // A throttled frame must not delay the reveal after the core accepts the move.
  const resumeFrames = await page.evaluateHandle(() => {
    const requestFrame = window.requestAnimationFrame;
    window.requestAnimationFrame = () => 0;
    return () => {
      window.requestAnimationFrame = requestFrame;
    };
  });
  await page.keyboard.press("Enter");
  await expect(
    page.locator(".built-in-board").getByText("Task moved.", { exact: true }),
  ).toHaveCount(1);

  const moved = toDo.locator('[data-board-card="PAY-1"]');
  const opener = moved.getByRole("button", { name: /^PAY-1 / });
  await expect(toDo.locator("[data-board-card]")).toHaveCount(52);
  await expect(toDo.locator("[data-board-card]").last()).toHaveAttribute(
    "data-board-card",
    "PAY-1",
  );
  await expect(moved.getByRole("button", { name: "Move PAY-1" })).toBeFocused();
  await resumeFrames.evaluate((resume) => resume());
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

const sprintStressTitle =
  "UninterruptedPaymentHistoryReconciliationIdentifier".repeat(2);

const sprintCopy = {
  en: {
    picker: "Sprint",
    allTasks: "All tasks",
    newSprint: "New sprint",
    newTask: "New task",
    progress: "1 of 3 done",
    savedProgress: "1 of 2 done",
    search: "Search tasks",
    searchName: "Search by title or key",
    complete: "Complete sprint",
    destination: "Move unfinished tasks to",
    changed: "The list changed. Check it before completing the sprint.",
    start: "Start sprint",
    active: "Active",
    unassigned: "Not in a sprint",
    outcome: "Sprint outcome",
    archived: "Archived",
    done: "Done",
    activeAlready: (name: string) =>
      `You can start this after “${name}” is completed`,
    inProgress: "Payment history improvements",
    planned: "Billing and support follow-up",
    goal: "Make it easier to find refunds and explain payment changes.",
  },
  ru: {
    picker: "Спринт",
    allTasks: "Все задачи",
    newSprint: "Новый спринт",
    newTask: "Новая задача",
    progress: "Выполнено 1 из 3",
    savedProgress: "Выполнено 1 из 2",
    search: "Поиск задач",
    searchName: "Поиск по названию или номеру",
    complete: "Завершить спринт",
    destination: "Куда перенести незавершённые задачи",
    changed: "Список изменился. Проверьте его перед завершением.",
    start: "Начать спринт",
    active: "Активный",
    unassigned: "Без спринта",
    outcome: "Итоги спринта",
    archived: "Архив",
    done: "Готово",
    activeAlready: (name: string) =>
      `Начать можно после завершения спринта «${name}»`,
    inProgress: "Улучшения истории платежей",
    planned: "Доработки платежей и поддержки",
    goal: "Упростить поиск возвратов и объяснить изменения платежей.",
  },
};

function sprintFixtures(copy: typeof sprintCopy.en) {
  const active: Common_Sprint = {
    id: uuid(81),
    project_id: teamId,
    state: "active",
    name: copy.inProgress,
    start_date: "2026-12-14",
    end_date: "2026-12-23",
    goal: copy.goal,
  };
  const planned: Common_Sprint = {
    ...active,
    id: uuid(82),
    state: "planned",
    name: copy.planned,
    start_date: "2026-12-24",
    end_date: "2027-01-05",
  };
  const old: Common_Sprint = {
    ...active,
    id: uuid(80),
    state: "completed",
    name: copy.inProgress + " 1",
    start_date: "2026-12-02",
    end_date: "2026-12-11",
    outcome: {
      destination_id: null,
      tasks: [
        {
          task_id: uuid(71),
          key: "PAY-71",
          title: "Keep archived receipts searchable",
          status: "todo",
          outcome: { kind: "archived" },
        },
      ],
    },
  };
  const plannedCard = task(72, "Check the monthly billing report", "todo");
  const backlog = task(73, sprintStressTitle, "backlog");
  const done = task(74, "Show the currency in the payment history", "done");
  const moving = task(75, "Add the refund date to receipts", "todo");
  const archive = task(
    76,
    "Keep the earlier receipt wording for reference",
    "backlog",
  );
  const cards = [
    structuredClone(main),
    done,
    moving,
    archive,
    plannedCard,
    backlog,
  ];
  for (const card of cards) {
    if (!card.board) throw new Error("Sprint fixtures need board data");
    card.board.sprint_id =
      card === backlog ? null : card === plannedCard ? planned.id : active.id;
    if (card === archive) card.board.archived_at = at;
  }
  return { sprints: [planned, active, old], cards };
}

async function chooseByKeyboard(page: Page, label: string, steps: number) {
  const picker = page.getByRole("combobox", { name: label, exact: true });
  await picker.focus();
  await page.keyboard.press("Enter");
  for (let i = 0; i < Math.abs(steps); i++)
    await page.keyboard.press(steps < 0 ? "ArrowUp" : "ArrowDown");
  await page.keyboard.press("Enter");
}

async function expectCenteredSprintActions(region: Locator) {
  const buttons = region.getByRole("button");
  await expect(buttons).toHaveCount(2);
  for (const button of await buttons.all()) {
    await expect(button).toHaveCSS("justify-content", "center");
    await expect(button).toHaveCSS("text-align", "center");
  }
}

for (const width of [390, 1024, 1200, 1440]) {
  for (const locale of ["en", "ru"] as const) {
    test.describe(`Sprint screen at ${width}px in ${locale}`, () => {
      test.use({
        viewport: { width, height: width === 390 ? 844 : 900 },
        isMobile: width === 390,
        hasTouch: width === 390,
      });

      test("captures planning, completion, changed tasks and saved outcome", async ({
        page,
        browserName,
      }, info) => {
        test.skip(
          browserName !== "chromium" && (width !== 390 || locale !== "ru"),
          "Chromium covers the capture matrix. WebKit covers the Russian phone flow.",
        );
        const copy = sprintCopy[locale];
        const { sprints, cards } = sprintFixtures(copy);
        await open(page, singleProject, locale, cards, {
          sprints,
          outsideTaskFeed: "PAY-76",
          archiveOnComplete: "PAY-75",
        });
        await expect(
          page.getByRole("button", { name: copy.newSprint }),
        ).toBeVisible();
        await expect(
          page.getByRole("combobox", { name: copy.picker }),
        ).toHaveCount(0);
        if (width >= 1024)
          await expect(page.locator("nav.rail .project-list")).toBeVisible();
        await captureSprint(page, info, `sprint-${locale}-empty`);

        await page.goto(`/?project=${teamId}&tab=tasks`);
        const picker = page.getByRole("combobox", {
          name: copy.picker,
          exact: true,
        });
        await expect(picker).toContainText(copy.allTasks);
        await chooseByKeyboard(page, copy.picker, 1);
        await expect(
          page.getByRole("heading", { name: copy.inProgress }),
        ).toBeVisible();
        await expect(page.locator('[data-board-card="PAY-1"]')).toBeVisible();
        await expect(page.locator('[data-board-card="PAY-72"]')).toHaveCount(0);
        const header = page.locator(".sprint-header");
        await expect(header).toContainText(copy.progress);
        await expect(
          page.getByRole("searchbox", { name: copy.searchName, exact: true }),
        ).toHaveAttribute("placeholder", copy.search);
        const createButtons = page
          .locator(".board-heading-actions")
          .getByRole("button");
        await expect(createButtons).toHaveText([copy.newSprint, copy.newTask]);
        if (width === 390) {
          await expectCenteredSprintActions(header);
          expect(
            await createButtons.evaluateAll(([sprint, task]) => {
              const title = sprint
                ?.closest(".board-heading")
                ?.querySelector("h3");
              if (!title || !sprint || !task) return false;
              const first = sprint.getBoundingClientRect();
              const last = task.getBoundingClientRect();
              return (
                first.top === last.top &&
                first.top >= title.getBoundingClientRect().bottom
              );
            }),
          ).toBe(true);
        }
        if (width >= 1024)
          await expect(page.locator("nav.rail .project-list")).toBeVisible();
        if (width >= 1200) {
          await expect(page.locator(".workspace > .sections")).toBeVisible();
          const rowGap = await page
            .locator(".board-toolbar")
            .evaluate((toolbar) => getComputedStyle(toolbar).rowGap);
          await expect(page.locator(".board-filters")).toHaveCSS(
            "row-gap",
            rowGap,
          );
        }
        await captureSprint(page, info, `sprint-${locale}-active`);

        await chooseByKeyboard(page, copy.picker, 1);
        await expect(
          page.getByRole("heading", { name: copy.planned }),
        ).toBeVisible();
        await expect(
          page.getByRole("heading", { name: copy.unassigned }),
        ).toBeVisible();
        await expect(
          page.getByText(copy.activeAlready(copy.inProgress), { exact: true }),
        ).toBeVisible();
        await expect(
          page.getByRole("button", { name: copy.start }),
        ).toHaveCount(0);
        const longCard = page.locator('[data-board-card="PAY-73"]');
        await expect
          .soft(longCard.getByRole("button", { name: /^PAY-73 / }))
          .toHaveAccessibleName(`PAY-73 ${sprintStressTitle}`);
        await captureSprint(page, info, `sprint-${locale}-planning`);
        if (width === 390 && browserName === "chromium") {
          await page.setViewportSize({ width: 320, height: 844 });
          await captureSprint(page, info, `sprint-${locale}-planning`);
          await page.setViewportSize({ width, height: 844 });
        }

        await chooseByKeyboard(page, copy.picker, -1);
        const openCompletion = page.getByRole("button", {
          name: copy.complete,
          exact: true,
        });
        await openCompletion.focus();
        await page.keyboard.press("Enter");
        const completion = page.getByRole("region", {
          name: copy.complete,
          exact: true,
        });
        const finish = completion.getByRole("button", {
          name: copy.complete,
          exact: true,
        });
        await expect(
          completion.getByRole("heading", { name: copy.complete }),
        ).toBeFocused();
        await page.keyboard.press("Tab");
        await expect(
          completion.getByRole("combobox", { name: copy.destination }),
        ).toBeFocused();
        await chooseByKeyboard(page, copy.destination, 1);
        await expect(completion).toContainText("PAY-75");
        const stayLabel = (key: string) =>
          completion
            .getByRole("listitem")
            .filter({ hasText: key })
            .locator(".sprint-row-label");
        await expect(stayLabel("PAY-74")).toHaveText(copy.done);
        await expect(stayLabel("PAY-76")).toHaveText(copy.archived);
        await expect(finish).toBeEnabled();
        if (width === 390) {
          await expectCenteredSprintActions(completion);
          await expect(createButtons).toHaveText([copy.newSprint]);
          expect(
            await createButtons.first().evaluate((button) => {
              const heading = button
                .closest(".board-heading")
                ?.querySelector("h3")
                ?.getBoundingClientRect();
              const action = button.getBoundingClientRect();
              return heading && action.top < heading.bottom;
            }),
          ).toBe(true);
        }
        await captureSprint(page, info, `sprint-${locale}-completing`);

        await page.keyboard.press("Tab");
        await expect(finish).toBeFocused();
        await page.keyboard.press("Enter");
        await expect(completion.getByRole("alert")).toHaveText(copy.changed);
        await expect(
          completion.locator(".sprint-rows").first(),
        ).not.toContainText("PAY-75");
        await expect(completion.locator(".sprint-rows").last()).toContainText(
          "PAY-75",
        );
        await expect(stayLabel("PAY-75")).toHaveText(copy.archived);
        await expect(finish).toBeFocused();
        await captureSprint(page, info, `sprint-${locale}-changed`);
        await page.keyboard.press("Enter");
        await expect(
          page.getByRole("heading", { name: copy.outcome }),
        ).toBeVisible();
        await expect(
          page.getByText(copy.savedProgress, { exact: true }),
        ).toBeVisible();
        await expect(
          page.locator(".sprint-row").filter({ hasText: "PAY-75" }),
        ).toBeVisible();
        await expect(
          page.locator(".sprint-row").filter({ hasText: "PAY-1 " }),
        ).toBeVisible();
        await captureSprint(page, info, `sprint-${locale}-past`);

        await chooseByKeyboard(page, copy.picker, -1);
        await expect(
          page.getByRole("heading", { name: copy.planned }),
        ).toBeVisible();
        const start = page.getByRole("button", {
          name: copy.start,
          exact: true,
        });
        if (width === 390) await expectCenteredSprintActions(header);
        await start.focus();
        await page.keyboard.press("Enter");
        await expect(page.locator(".sprint-header")).toContainText(copy.active);
        await expect(page.locator('[data-board-card="PAY-1"]')).toBeVisible();
        await expect(page.locator('[data-board-card="PAY-75"]')).toHaveCount(0);
        await chooseByKeyboard(page, copy.picker, 2);
        await expect(
          page.getByRole("heading", { name: copy.outcome }),
        ).toBeVisible();
        await expect(
          page.getByRole("heading", { name: copy.archived, exact: true }),
        ).toBeVisible();
        await expect(page.locator(".sprint-row")).toContainText("PAY-71");
      });
    });
  }
}

test(
  "keeps a refused sprint draft and edits it in a solo project",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, singleProject, "en", tasks, {
      sprints: [],
      refuseSprintCreate: true,
    });
    await page.getByRole("button", { name: "New sprint", exact: true }).click();
    const name = page.getByRole("textbox", { name: "Sprint name" });
    await name.fill("Plan the next release");
    const goal = page.getByRole("textbox", { name: "Goal", exact: true });
    await goal.fill("Review the payment flow.");
    const create = page.getByRole("button", { name: "Create sprint" });
    await create.click();
    await expect(page.getByRole("alert")).toHaveText(
      "You don’t have permission to make this change.",
    );
    await expect(name).toHaveValue("Plan the next release");
    await expect(goal).toHaveValue("Review the payment flow.");
    await create.click();
    await expect(
      page.getByRole("heading", { name: "Plan the next release" }),
    ).toBeVisible();
    await page.getByRole("button", { name: "Edit sprint" }).click();
    await goal.fill("Review billing and the payment flow.");
    await page.getByRole("button", { name: "Save", exact: true }).click();
    await expect(page.locator(".sprint-goal")).toHaveText(
      "Review billing and the payment flow.",
    );

    await page.getByRole("button", { name: "New task", exact: true }).click();
    const sprint = page.getByRole("combobox", { name: "Sprint", exact: true });
    await expect(sprint).toContainText("Plan the next release");
    await page
      .getByRole("textbox", { name: "Title", exact: true })
      .fill("Verify the release notes");
    const save = page.getByRole("button", { name: "Save", exact: true });
    await save.click();
    await expect(page.getByRole("alert")).toHaveText(
      "You don’t have permission to make this change.",
    );
    await expect(sprint).toContainText("Plan the next release");
    await save.click();
    await expect(
      page.getByRole("heading", { name: "Verify the release notes" }),
    ).toBeVisible();
    await page.getByRole("button", { name: "Edit task" }).click();
    await chooseByKeyboard(page, "Sprint", -1);
    await save.click();
    await expect(page.getByRole("button", { name: "Edit task" })).toBeVisible();
    await page.getByRole("button", { name: "All tasks", exact: true }).click();
    const card = page
      .locator(".sprint-backlog")
      .locator('[data-board-card="SITE-1"]');
    await expect(card).toBeVisible();
    await card.getByRole("button", { name: "Move SITE-1" }).click();
    await card
      .getByRole("button", { name: "Add to Plan the next release" })
      .click();
    const member = page
      .locator(".board-columns")
      .locator('[data-board-card="SITE-1"]');
    await expect(member).toBeVisible();
    await member.getByRole("button", { name: "Move SITE-1" }).click();
    await member.getByRole("button", { name: "Remove from sprint" }).click();
    await expect(card).toBeVisible();
    await expect(member).toHaveCount(0);
  },
);

test("keeps the People card menu and focus on its copy after a feed update", async ({
  page,
}) => {
  const copy = sprintCopy.ru;
  const { cards, sprints } = sprintFixtures(copy);
  await open(page, teamProject, "ru", cards, { sprints });
  await page.getByRole("button", { name: "Кто что делает" }).click();
  const card = page
    .getByRole("list", { name: "Maya Chen", exact: true })
    .locator('[data-board-card="PAY-1"]');
  const toggle = card.locator("[data-board-move]");
  await toggle.click();
  const option = card.getByRole("button", {
    name: `В спринт «${copy.planned}»`,
  });
  await expect(option).toBeVisible();
  await option.focus();
  const renamed = `${copy.planned} 2`;
  await page.evaluate(
    ({ id, name }) =>
      (
        window as unknown as { boardFixture: BoardFixture }
      ).boardFixture.renameSprintFromCli(id, name),
    { id: sprints[0]!.id, name: renamed },
  );
  const renamedOption = card.getByRole("button", {
    name: `В спринт «${renamed}»`,
  });
  await expect(renamedOption).toBeFocused();

  await page.evaluate(() =>
    (
      window as unknown as { boardFixture: BoardFixture }
    ).boardFixture.updateTaskTitle("PAY-1", "Updated by the task feed"),
  );
  await expect(
    card.getByRole("button", { name: "PAY-1 Updated by the task feed" }),
  ).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(renamedOption).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(toggle).toBeFocused();
  await toggle.click();
  await expect(
    card.getByRole("button", { name: "Убрать из спринта" }),
  ).toBeVisible();
  await expect(renamedOption).toHaveCount(0);
});

const boardFixture = (page: Page) =>
  page.evaluate(() => {
    const fixture = (window as unknown as { boardFixture: BoardFixture })
      .boardFixture;
    return {
      requests: fixture.completionRequests,
      completions: fixture.completions,
      listsAfterCompletion: fixture.listsAfterCompletion,
    };
  });

async function openActiveSprint(
  page: Page,
  setup: Pick<Setup, "holdCompletion" | "loseCompletionReply"> = {},
) {
  const { cards, sprints } = sprintFixtures(sprintCopy.en);
  await open(page, teamProject, "en", cards, { sprints, ...setup });
  await expect(
    page.getByRole("combobox", { name: "Sprint", exact: true }),
  ).toBeVisible();
  await chooseByKeyboard(page, "Sprint", 1);
  await expect(
    page.getByRole("heading", { name: sprintCopy.en.inProgress }),
  ).toBeVisible();
  return sprints.find((sprint) => sprint.state === "active")!;
}

async function openCompletion(page: Page) {
  const name = sprintCopy.en.complete;
  await page.getByRole("button", { name, exact: true }).click();
  return page.getByRole("region", { name, exact: true });
}

test("completes a sprint once when Complete is pressed again in flight", async ({
  page,
}) => {
  await openActiveSprint(page, { holdCompletion: true });
  const form = await openCompletion(page);
  const finish = form.getByRole("button", {
    name: sprintCopy.en.complete,
    exact: true,
  });
  await expect(finish).toBeEnabled();
  await finish.focus();
  await page.keyboard.press("Enter");
  await expect
    .poll(async () => (await boardFixture(page)).requests.length)
    .toBe(1);
  await expect(finish).toHaveAttribute("aria-disabled", "true");
  await page.keyboard.press("Enter");
  await page.evaluate(() =>
    (
      window as unknown as { boardFixture: BoardFixture }
    ).boardFixture.releaseCompletion(),
  );
  await expect(
    page.getByRole("heading", { name: sprintCopy.en.outcome }),
  ).toBeVisible();
  await expect
    .poll(async () => (await boardFixture(page)).listsAfterCompletion)
    .toBeGreaterThan(0);
  const { requests, completions } = await boardFixture(page);
  expect(requests).toHaveLength(1);
  expect(completions).toBe(1);
});

test(
  "replays a lost completion reply without completing the sprint again",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openActiveSprint(page, { loseCompletionReply: true });
    const form = await openCompletion(page);
    const finish = form.getByRole("button", {
      name: sprintCopy.en.complete,
      exact: true,
    });
    await finish.click();
    await expect(form.getByRole("alert")).toHaveText(
      "Connection lost. Try again when connected.",
    );
    const first = await boardFixture(page);
    expect(first.requests).toHaveLength(1);
    expect(first.completions).toBe(1);
    await expect(finish).toBeEnabled();
    await finish.click();
    await expect(
      page.getByRole("heading", { name: sprintCopy.en.outcome }),
    ).toBeVisible();
    const { requests, completions } = await boardFixture(page);
    expect(requests).toEqual([first.requests[0], first.requests[0]]);
    expect(completions).toBe(1);

    await page.getByRole("combobox", { name: "Sprint", exact: true }).click();
    await page.getByRole("option", { name: "All tasks", exact: true }).click();
    const done = page.locator('[data-board-card="PAY-74"]');
    const move = done.getByRole("button", { name: "Move PAY-74" });
    await move.click();
    await expect(move).toHaveAttribute("aria-expanded", "true");
    await expect(
      done.getByRole("button", { name: "Remove from sprint" }),
    ).toHaveCount(0);
    await expect(done.getByRole("button", { name: /^Add to / })).toHaveCount(0);
    await done.getByRole("button", { name: /^PAY-74 / }).click();
    await page.getByRole("button", { name: "Edit task" }).click();
    const sprint = page.getByRole("textbox", { name: "Sprint", exact: true });
    await expect(sprint).toHaveValue(sprintCopy.en.inProgress);
    await expect(sprint).toHaveJSProperty("readOnly", true);
  },
);

for (const action of ["Edit sprint", "Complete sprint"]) {
  test(
    `shows the saved outcome when a sprint completes elsewhere during ${action}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const sprint = await openActiveSprint(page);
      const button = page.getByRole("button", { name: action, exact: true });
      if (action === "Edit sprint") await button.click();
      await page.evaluate(
        (id) =>
          (
            window as unknown as { boardFixture: BoardFixture }
          ).boardFixture.completeElsewhere(id),
        sprint.id,
      );
      if (action === "Edit sprint")
        await page.getByRole("button", { name: "Save", exact: true }).click();
      else await button.click();
      await expect(
        page.getByRole("heading", { name: sprintCopy.en.outcome }),
      ).toBeVisible();
      await expect(
        page.getByText(
          "This sprint was completed elsewhere. Its saved outcome is shown below.",
        ),
      ).toBeVisible();
      await expect(
        page.getByRole("region", { name: action, exact: true }),
      ).toHaveCount(0);
    },
  );
}
