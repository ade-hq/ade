// ADE-486: a task leads to its roles' terminals and to its folder; a folder
// in «Worktree» leads to who is in it now or was there last, and to its
// tasks. ADE-539: an agent's «⋯» says where it works and leads there. The shell
// and its IPC adapter are the built ones; the core is a bridge in the page.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type {
  Common_AdapterRole,
  Common_Holder,
  Common_Terminal,
  Common_Worktree,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  ago,
  epoch,
  roles as sharedRoles,
  teamId,
  teamProject,
  terminals as sharedTerminals,
} from "./support/control-core";

type Language = "ru" | "en";

const id = (group: number, n: number) =>
  `01a254bc-f780-70${String(group).padStart(2, "0")}-8010-${String(n).padStart(12, "0")}`;

const folder = {
  main: id(20, 1),
  shared: id(20, 2),
  empty: id(20, 3),
  stopped: id(20, 4),
  batch: id(20, 5),
  long: id(20, 6),
};
const role = {
  worker: id(21, 1),
  reviewer: id(21, 2),
  gone: id(21, 3),
  stopped: id(21, 4),
  long: id(21, 5),
  lead: id(21, 6),
};
const tab = {
  worker: id(22, 1),
  reviewer: id(22, 2),
  gone: id(22, 3),
  stopped: id(22, 4),
  long: id(22, 5),
  quick: id(22, 6),
  lead: id(22, 7),
};

const words = {
  ru: {
    worker: "Разработчик 2",
    reviewer: "Ревьюер 1",
    gone: "Разработчик 7",
    stopped: "Разработчик 9",
    long: "Разработчик экрана оплаты картой и повторных списаний 12",
    form: "Форма оплаты картой",
    receipts: "Чеки в письмах",
    batch: ["Поля адреса", "Поля телефона", "Поля даты", "Поля суммы"],
    longTask:
      "Повторное списание по карте, когда банк ответил позже, чем закрылось окно оплаты, и чек уже ушёл покупателю",
    noFolderTask: "Выбрать банк для возвратов",
    now: "Сейчас здесь",
    nobody: "Сейчас здесь никого нет",
    offline: "Нет связи с adehq. Кто сейчас в папке, неизвестно.",
    unconfirmed:
      "Здесь могли остаться запущенные программы: adehq не смог проверить, что они завершились.",
    last: "Работал последним",
    lastFailed: "Не удалось узнать, кто работал здесь раньше",
    noTask: "Без задачи",
    tasksFailed: "Не удалось загрузить задачи",
    more: "Ещё 1",
    elsewhere: "терминал не из этого проекта",
    running: "Работает",
    approval: "Ждёт подтверждения",
    folder: "Папка",
    noFolder: "Отдельной папки нет",
    deleted: "Папка удалена",
    remove: "Удалить",
    folders: "5 worktree",
    limitReset: "Лимит сброшен",
    limitUsed: "Лимит исчерпан",
    open: (name: string) => `Открыть терминал «${name}»`,
    lead: "Лид разработки",
    branch: "Ветка",
    task: "Задача",
    projectFolder: "Папка проекта",
    moreTasks: "и ещё 3",
    changes: "Посмотреть изменения",
    editor: "Открыть в IDE",
  },
  en: {
    worker: "Developer 2",
    reviewer: "Reviewer 1",
    gone: "Developer 7",
    stopped: "Developer 9",
    long: "Developer of the card payment screen and repeated charges 12",
    form: "Card payment form",
    receipts: "Receipts in letters",
    batch: ["Address fields", "Phone fields", "Date fields", "Amount fields"],
    longTask:
      "A repeated card charge when the bank answered after the payment window had closed and the receipt was already sent",
    noFolderTask: "Choose a bank for refunds",
    now: "Here now",
    nobody: "Nobody is here now",
    offline: "No connection to adehq. Who is in the folder now is unknown.",
    unconfirmed:
      "Some programs may still be running here: adehq could not confirm that they ended.",
    last: "Worked here last",
    lastFailed: "Could not find out who worked here before",
    noTask: "No task",
    tasksFailed: "Could not load the tasks",
    more: "1 more",
    elsewhere: "a terminal from outside this project",
    running: "Running",
    approval: "Waiting for approval",
    folder: "Folder",
    noFolder: "No separate folder",
    deleted: "Folder deleted",
    remove: "Delete",
    folders: "5 worktrees",
    limitReset: "Limit reset",
    limitUsed: "Limit reached",
    open: (name: string) => `Open terminal “${name}”`,
    lead: "Development lead",
    branch: "Branch",
    task: "Task",
    projectFolder: "Project folder",
    moreTasks: "and 3 more",
    changes: "View changes",
    editor: "Open in IDE",
  },
} satisfies Record<Language, object>;

const longFolder =
  "repeat-charge-after-the-bank-answered-late-and-receipt-sent";
const longBranch = `feature/${longFolder}-with-the-second-attempt-of-the-same-order`;

function worktree(
  worktreeId: string,
  task: string | null,
  branch: string,
  holders: Common_Holder[] = [],
): Common_Worktree {
  const path = task
    ? `/projects/.worktrees/${teamProject.key}/${task}`
    : teamProject.path;
  return {
    id: worktreeId,
    project_id: teamId,
    path,
    canonical_path: path,
    location: task ? "sibling" : "main",
    origin: task ? "ade" : "discovered",
    task,
    branch,
    head: "a".repeat(40),
    base_commit: task ? "a".repeat(40) : null,
    state: "ready",
    locked: null,
    prunable: null,
    path_issue: null,
    holders,
    created_at: ago(600),
    updated_at: ago(600),
  };
}

function terminal(
  terminalId: string,
  roleId: string,
  title: string,
  worktreeId: string,
  state: "running" | "waiting_approval" | "ended",
  position: number,
): Common_Terminal {
  const base = sharedTerminals[0]!;
  return {
    ...base,
    id: terminalId,
    worktree_id: worktreeId,
    title,
    title_user: title,
    position,
    agent: {
      ...base.agent!,
      role_id: roleId,
      state,
      state_since: ago(state === "ended" ? 30 : 5),
    },
  };
}

function roleOf(
  roleId: string,
  key: string,
  title: string,
  terminalId: string | null,
): Common_AdapterRole {
  const base = sharedRoles.find((item) => item.key === "dev-2")!;
  return {
    ...base,
    id: roleId,
    key,
    title,
    terminal_id: terminalId,
    state: terminalId ? "running" : "ended",
    removed_at: terminalId ? null : ago(80),
  };
}

function assignment(
  n: number,
  taskId: string,
  purpose: "work" | "review",
  roleId: string,
  open: boolean,
) {
  return {
    id: id(24, n),
    task_id: taskId,
    parent_id: null,
    holder: { kind: "role", role_id: roleId },
    purpose,
    attempt: 1,
    by: { kind: "owner" },
    note: null,
    subject: null,
    continues: null,
    same_maker_id: null,
    state: open ? "open" : "ended",
    end: open ? null : { reason: "returned", result: "ready", at: ago(60) },
    worker_ended: null,
    generations: [],
    started_at: ago(200 - n),
  };
}

function task(
  n: number,
  title: string,
  worktreeId: string | null,
  more: object = {},
) {
  return {
    id: id(23, n),
    project_id: teamId,
    key: `WEB-${String(n)}`,
    title,
    state: "open",
    status: "waiting",
    step: "worker",
    kind: "implementation",
    branch: worktreeId ? "feature/items" : null,
    head: null,
    holder: null,
    assignments: [] as object[],
    parent_id: null,
    stacked_on: null,
    report_id: null,
    worktree_id: worktreeId,
    review: null,
    outcome: null,
    ci: "none",
    created_at: ago(300),
    updated_at: ago(100 + n),
    body: "",
    words: [],
    max_review_rounds: 3,
    created_by: { kind: "owner" },
    reviews: [] as object[],
    verifications: [],
    findings: [],
    same_maker: [],
    checks: [],
    merge: null,
    close: null,
    earlier_closes: [],
    ...more,
  };
}

type Setup = FixtureBuild & {
  language: Language;
  welcome: typeof fixtureWelcome;
  project: typeof teamProject;
  roles: Common_AdapterRole[];
  terminals: Common_Terminal[];
  closed: Common_Terminal[];
  worktrees: Common_Worktree[];
  tasks: ReturnType<typeof task>[];
  /** Refused operations; "closed" is `terminal.list` with closed tabs. */
  refuse: string[];
  /** The page is in ADE's window, where a folder opens in an editor. */
  editor: boolean;
  epoch: string;
};

function fixture(language: Language) {
  const say = words[language];
  const worktrees = [
    worktree(folder.main, null, "main"),
    worktree(folder.shared, "card-form", "feature/card-form"),
    worktree(folder.empty, "mail-receipts", "feature/mail-receipts"),
    worktree(folder.stopped, "try-sandbox", "try-sandbox"),
    worktree(folder.batch, "form-fields", "feature/form-fields"),
    worktree(folder.long, longFolder, longBranch),
  ];
  const review = assignment(2, id(23, 1), "review", role.reviewer, true);
  const gone = terminal(
    tab.gone,
    role.gone,
    say.gone,
    folder.empty,
    "ended",
    0,
  );
  return {
    language,
    welcome: fixtureWelcome,
    // The core counts the folders it lists.
    project: {
      ...teamProject,
      summary: {
        ...teamProject.summary,
        worktrees: {
          ...teamProject.summary.worktrees,
          total: worktrees.length,
          sibling: worktrees.filter((item) => item.location === "sibling")
            .length,
        },
      },
    },
    roles: [
      roleOf(role.worker, "dev-2", say.worker, tab.worker),
      roleOf(role.reviewer, "review-1", say.reviewer, tab.reviewer),
      roleOf(role.stopped, "dev-9", say.stopped, tab.stopped),
      roleOf(role.long, "dev-12", say.long, tab.long),
      roleOf(role.gone, "dev-7", say.gone, null),
    ],
    terminals: [
      terminal(
        tab.worker,
        role.worker,
        say.worker,
        folder.shared,
        "running",
        0,
      ),
      terminal(
        tab.reviewer,
        role.reviewer,
        say.reviewer,
        folder.shared,
        "waiting_approval",
        1,
      ),
      terminal(
        tab.stopped,
        role.stopped,
        say.stopped,
        folder.stopped,
        "ended",
        2,
      ),
      terminal(tab.long, role.long, say.long, folder.long, "running", 3),
    ],
    closed: [
      {
        ...gone,
        state: "closed" as const,
        exit: {
          status: { kind: "code", code: 0 },
          reason: "closed",
          forced: false,
          at: ago(90),
        } as unknown as Common_Terminal["exit"],
      },
    ],
    worktrees,
    tasks: [
      task(1, say.form, folder.shared, {
        status: "working",
        step: "review",
        holder: {
          holder: { kind: "role", role_id: role.reviewer },
          assignment_id: review.id,
          purpose: "review",
        },
        assignments: [
          assignment(1, id(23, 1), "work", role.worker, false),
          review,
        ],
        reviews: [
          {
            id: id(25, 1),
            task_id: id(23, 1),
            assignment_id: review.id,
            round: 1,
            subject: {
              kind: "commit",
              base: "a".repeat(40),
              head: "b".repeat(40),
            },
            by: { kind: "role", role_id: role.reviewer },
            vendors: [],
            author_vendors: [],
            same_maker_id: null,
            verdict: "approve",
            blocking: 0,
            minor: 0,
            finding_ids: [],
            files: null,
            report: {
              report_id: id(26, 1),
              bytes: 1,
              sha256: "c".repeat(64),
              kept: false,
            },
            at: ago(50),
          },
        ],
      }),
      task(2, say.receipts, folder.empty, {
        status: "working",
        holder: {
          holder: { kind: "role", role_id: role.gone },
          assignment_id: id(24, 3),
          purpose: "work",
        },
        assignments: [assignment(3, id(23, 2), "work", role.gone, true)],
      }),
      ...say.batch.map((title, index) => task(3 + index, title, folder.batch)),
      task(7, say.longTask, folder.long),
      task(8, say.noFolderTask, null),
      // The core cleared the link of a deleted folder and left the branch.
      task(9, say.noFolderTask, null, { branch: "feature/gone" }),
    ],
    refuse: [] as string[],
    editor: false,
    epoch,
  };
}

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let sub = 0;
  let ev = 1;
  let down = false;
  /** How often the page asked for the folders. */
  let listed = 0;
  /** The folders the page opened in an editor. */
  const opened: string[] = [];
  const { limits } = setup.welcome;
  const core = { ...setup.welcome.core, boot: "fixture", build: setup.build };
  const status = {
    core,
    store: {
      state: "ok",
      schema_version: 17,
      path: "/state/test.db",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: {
      source: "inherited",
      warning: null,
      read_at: core.started_at,
    },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const deliver = (kind: number, body: object) => {
    const payload = new TextEncoder().encode(JSON.stringify(body));
    const message = new Uint8Array(payload.length + 1);
    message[0] = kind;
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const send = (frame: object) => deliver(0, frame);
  const live = setup.roles.filter((item) => item.removed_at === null);

  function answer(request: Extract<ClientFrame, { t: "req" }>) {
    const { op, id } = request;
    const args = (request.args ?? {}) as {
      include_closed?: boolean;
      include_removed?: boolean;
      task?: { task_id?: string; key?: string };
    };
    const reply = (result: object) =>
      send({ t: "res", id, ev: 1, ok: true, result });
    const refuse = (code: string) =>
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
    const operation: string = op;
    if (setup.refuse.includes(operation)) return refuse("internal");
    switch (operation) {
      case "core.status":
        return reply({ ...status, limits });
      case "events.subscribe":
        return reply({
          sub: ++sub,
          cursor: { epoch: setup.epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: [setup.project],
            roles: live,
            terminals: setup.terminals,
            operations: [],
            worktrees: setup.worktrees,
            accounts: [],
          },
        });
      case "events.unsubscribe":
        return reply({});
      case "terminal.list":
        if (!args.include_closed) return reply({ terminals: setup.terminals });
        if (setup.refuse.includes("closed")) return refuse("internal");
        return reply({ terminals: [...setup.terminals, ...setup.closed] });
      case "worktree.list":
        listed++;
        return reply({ worktrees: setup.worktrees });
      case "account.list":
        return reply({ accounts: [] });
      case "role.list":
        return reply({ roles: args.include_removed ? setup.roles : live });
      case "task.list":
        return reply({ tasks: setup.tasks, next: null });
      case "mail.list":
        return reply({ messages: [], next: null });
      case "task.get": {
        const found = setup.tasks.find(
          (item) =>
            item.id === args.task?.task_id || item.key === args.task?.key,
        );
        return found ? reply({ task: found }) : refuse("not_found");
      }
      default:
        return refuse("unsupported");
    }
  }

  if (setup.editor) {
    localStorage.setItem("ade.desktop.editor.v1", '{"id":"code"}');
    Object.assign(window, {
      __ADE_DESKTOP__: { locale: null, ownFrame: true, editorSupported: true },
    });
  }
  Object.assign(window, {
    isTauri: true,
    ADE_OPENED: opened,
    /** The core tells every subscription of a change. */
    ADE_TELL: (name: string, data: object) => {
      ev++;
      for (let each = 1; each <= sub; each++)
        send({ t: "evt", sub: each, ev, name, data });
    },
    /** The connection ends, and the core stays out of reach. */
    ADE_DROP: () => {
      down = true;
      deliver(0xff, { reason: "closed" });
    },
    /** The core answers again; the page finds it by itself. */
    ADE_RETURN: () => {
      down = false;
    },
    ADE_LISTED: () => listed,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const next = callbacks.size + 1;
        callbacks.set(next, callback);
        return next;
      },
      unregisterCallback(gone: number) {
        callbacks.delete(gone);
      },
      async invoke(
        command: string,
        args: Uint8Array | { channel: { id: number } },
      ) {
        if (command === "desktop_build") return setup.desktop;
        if (command === "list_repositories") return [];
        if (command === "open_editor")
          opened.push(String(Reflect.get(args, "folder")));
        if (command === "core_open" && "channel" in args) {
          if (down) throw new Error("the core is not reachable");
          channel = callbacks.get(args.channel.id);
          index = 0;
          return { conn: 1 };
        }
        if (command === "core_send" && args instanceof Uint8Array) {
          const frame: ClientFrame = JSON.parse(
            new TextDecoder().decode(args.subarray(1)),
          );
          if (frame.t === "hello")
            send({
              ...setup.welcome,
              core,
              features: frame.features.filter((name) =>
                ["agents", "accounts", "tasks"].includes(name),
              ),
            });
          if (frame.t === "req") answer(frame);
        }
        return null;
      },
    },
  });
}

async function open(
  page: Page,
  language: Language,
  where: "worktree" | "tasks" | "terminals",
  change: (setup: ReturnType<typeof fixture>) => void = () => undefined,
) {
  const setup = fixture(language);
  change(setup);
  await addCoreBridge<Setup>(page, bridge, setup);
  await page.goto(`/?project=${teamId}&tab=${where}`);
}

const row = (page: Page, folderId: string) =>
  page.locator(`li.core-worktree[data-worktree="${folderId}"]`);

/** The folder's row, opened: its path, people, tasks and actions are there. */
async function unfold(page: Page, ...folderIds: string[]) {
  for (const folderId of folderIds) {
    const line = row(page, folderId).locator(".wt-row");
    if ((await line.getAttribute("aria-expanded")) === "false")
      await line.click();
    await expect(line).toHaveAttribute("aria-expanded", "true");
  }
}

const terminalTab = (page: Page, terminalId: string) =>
  page.locator(`[role="tab"][data-terminal="${terminalId}"]`);

async function atTerminal(page: Page, terminalId: string) {
  const chosen = terminalTab(page, terminalId);
  await expect(chosen).toHaveAttribute("aria-selected", "true");
  await expect(chosen).toBeFocused();
}

/** The task opened from the board or from a folder. */
const detail = (page: Page) => page.locator(".task-detail:visible");

async function openTask(page: Page, worktreeId: string, key: string) {
  await unfold(page, worktreeId);
  await row(page, worktreeId)
    .locator(".wt-panel")
    .getByRole("button", { name: new RegExp(`^${key} `) })
    .click();
  await expect(detail(page).locator(".team-view-head .task-id")).toHaveText(
    key,
  );
}

const fact = (page: Page, label: string) =>
  detail(page)
    .locator(".team-facts > div")
    .filter({ has: page.locator("dt", { hasText: new RegExp(`^${label}$`) }) })
    .locator("dd");

/** Nothing in `area` reaches past the window's sides. */
async function insideWindow(page: Page, area: Locator) {
  const outside = await area.evaluate((node) =>
    [node, ...node.querySelectorAll("button, p, span, li, dd")]
      .filter((element) => {
        const { left, right, width } = element.getBoundingClientRect();
        return width > 0 && (left < -0.5 || right > innerWidth + 0.5);
      })
      .map((element) => element.textContent),
  );
  expect(outside).toEqual([]);
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
}

/** Pairs of texts in `area` that are drawn over each other. */
const overlapping = (area: Locator) =>
  area.evaluate((node) => {
    const texts: { words: string; boxes: DOMRect[] }[] = [];
    const walker = document.createTreeWalker(node, NodeFilter.SHOW_TEXT);
    while (walker.nextNode()) {
      const range = document.createRange();
      range.selectNodeContents(walker.currentNode);
      const boxes = [...range.getClientRects()].filter(
        ({ width }) => width > 1,
      );
      const words = walker.currentNode.textContent?.trim();
      if (words && boxes.length > 0) texts.push({ words, boxes });
    }
    return texts.flatMap((one, n) =>
      texts
        .slice(n + 1)
        .filter((other) =>
          one.boxes.some((a) =>
            other.boxes.some(
              (b) =>
                Math.min(a.right, b.right) - Math.max(a.left, b.left) > 2 &&
                Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top) > 2,
            ),
          ),
        )
        .map((other) => `${one.words} / ${other.words}`),
    );
  });

for (const width of [390, 1024, 1200, 1440]) {
  test.describe(`Folders and their people at ${String(width)}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });

    for (const language of ["ru", "en"] as const) {
      test(`says who is in a folder and which task it has in ${language}`, async ({
        page,
      }, info) => {
        const say = words[language];
        const frame = async (name: string, target: Locator) => {
          await target.evaluate((node) =>
            node.scrollIntoView({ block: "center" }),
          );
          await insideWindow(page, target);
          await page.evaluate(() => document.fonts.ready);
          await shot(page, {
            path: info.outputPath(
              `ade-486-${name}-${language}-${String(width)}.png`,
            ),
            animations: "disabled",
          });
        };
        await open(page, language, "worktree");
        if (width >= 1024)
          await expect(page.locator("nav.rail .project-list")).toBeVisible();
        if (width >= 1200)
          await expect(page.locator(".workspace > .sections")).toBeVisible();

        // The header counts the folders the list shows beside the project's own.
        await expect(page.locator("li.core-worktree")).toHaveCount(6);
        await expect(
          page.locator(".project-head-part .state-line"),
        ).toContainText(say.folders);

        const linked = [
          folder.shared,
          folder.empty,
          folder.stopped,
          folder.batch,
          folder.long,
        ];
        await unfold(page, ...linked);
        const shared = row(page, folder.shared);
        await expect(shared.locator("[data-terminal-row]")).toHaveCount(2);
        await expect(shared).toContainText(say.now);
        for (const name of [say.worker, say.reviewer])
          await expect(
            shared.getByRole("button", { name: say.open(name), exact: true }),
          ).toBeVisible();
        await expect(
          shared.locator(`[data-terminal-row="${tab.worker}"]`),
        ).toContainText(say.running);
        await expect(
          shared.locator(`[data-terminal-row="${tab.reviewer}"]`),
        ).toContainText(say.approval);
        await expect(shared).not.toContainText(say.last);
        await frame("two-agents", shared);

        const empty = row(page, folder.empty);
        await expect(empty).toContainText(say.nobody);
        await expect(empty).toContainText(say.last);
        await expect(empty).toContainText(`${say.gone}, `);
        await expect(
          empty.getByRole("button", { name: say.open(say.gone) }),
        ).toHaveCount(0);
        await frame("nobody", empty);

        // A stopped agent left the folder; its tab is still the way to it.
        const stopped = row(page, folder.stopped);
        await expect(stopped).toContainText(say.nobody);
        await expect(
          stopped.getByRole("button", { name: say.open(say.stopped) }),
        ).toBeVisible();
        await expect(stopped).toContainText(say.noTask);

        // No record of anybody: the row says nothing about earlier work.
        const batch = row(page, folder.batch);
        await expect(batch).toContainText(say.nobody);
        await expect(batch).not.toContainText(say.last);
        await expect(batch).not.toContainText(say.lastFailed);
        await expect(
          batch.locator(".wt-panel").getByRole("button", { name: /^WEB-/ }),
        ).toHaveCount(3);
        await expect(
          batch.getByRole("button", { name: say.more, exact: true }),
        ).toBeVisible();
        await frame("four-tasks", batch);

        const main = row(page, folder.main);
        await expect(main).toContainText(say.nobody);
        await expect(main).not.toContainText(say.noTask);

        const long = row(page, folder.long);
        await expect(long).toContainText(say.long);
        await expect(long).toContainText(longBranch);
        await expect(
          long.getByRole("button", {
            name: new RegExp(`^${say.remove} worktree`),
          }),
        ).toBeVisible();
        await frame("long-names", long);

        await openTask(page, folder.shared, "WEB-1");
        await expect(fact(page, say.folder)).toHaveText("card-form");
        await frame("task-folder", detail(page).locator(".team-view-head"));

        await page.goto(`/?project=${teamId}&tab=worktree`);
        await unfold(page, ...linked);
        await expect(shared.locator("[data-terminal-row]")).toHaveCount(2);
        // What the lost connection takes away and leaves is on screen first.
        const emptyTask = empty
          .locator(".wt-panel")
          .getByRole("button", { name: /^WEB-2 / });
        await expect(empty).toContainText(say.last);
        await expect(empty).toContainText(say.gone);
        await expect(emptyTask).toBeVisible();
        await page.evaluate(() =>
          (window as unknown as { ADE_DROP: () => void }).ADE_DROP(),
        );
        await expect(shared).toContainText(say.offline);
        await expect(shared.locator("[data-terminal-row]")).toHaveCount(0);
        await expect(empty).toContainText(say.offline);
        await expect(empty).not.toContainText(say.nobody);
        await expect(empty).not.toContainText(say.last);
        await expect(empty).not.toContainText(say.gone);
        await expect(emptyTask).toBeVisible();
        // The message above the page names the reason: no second one, and
        // nothing to press that needs the core.
        const list = page.locator(".core-worktree-list");
        const removals = list.getByRole("button", {
          name: new RegExp(`^${say.remove} worktree`),
        });
        await expect(removals).toHaveCount(5);
        for (const removal of await removals.all())
          await expect(removal).toBeDisabled();
        const errors = page.locator(".tab-panel:visible .core-error");
        await expect(errors).toHaveCount(0);
        await frame("offline", shared);
        await expect(errors).toHaveCount(0);

        // Back again, the page reads the folders anew and says nothing old.
        const listed = () =>
          page.evaluate(() =>
            (window as unknown as { ADE_LISTED: () => number }).ADE_LISTED(),
          );
        const before = await listed();
        await page.evaluate(() =>
          (window as unknown as { ADE_RETURN: () => void }).ADE_RETURN(),
        );
        await expect(shared.locator("[data-terminal-row]")).toHaveCount(2, {
          timeout: 15_000,
        });
        await expect.poll(listed).toBe(before + 1);
        await expect(errors).toHaveCount(0);
        for (const removal of await removals.all())
          await expect(removal).toBeEnabled();
      });

      // What neither a width nor a language changes runs once.
      if (language === "ru" && width === 390)
        test(`names a limit that has reset in ${language}`, async ({
          page,
        }) => {
          const say = words[language];
          await open(page, language, "worktree", (setup) => {
            const worker = setup.terminals.find(
              (item) => item.id === tab.worker,
            )!;
            worker.waits = {
              id: "limit_reset:1:1796720400000",
              reason: "limit_reset",
              since: ago(5),
            };
            worker.agent = { ...worker.agent!, state: "at_limit" };
          });
          const line = row(page, folder.shared).locator(
            `[data-terminal-row="${tab.worker}"]`,
          );
          await expect(line).toContainText(say.limitReset);
          await expect(line).not.toContainText(say.limitUsed);
        });
    }
  });
}

for (const width of [390, 1200]) {
  test.describe(`From a task to its people and folder at ${String(width)}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });
    const say = words.ru;
    /** A tap on the phone, Enter from the keyboard on the desktop. */
    const press = async (control: Locator) => {
      if (width === 390) await control.tap();
      else await control.press("Enter");
    };

    test("a live reviewer and worker lead to their terminals", async ({
      page,
    }) => {
      await open(page, "ru", "worktree");
      await openTask(page, folder.shared, "WEB-1");
      const holder = detail(page).locator(
        `[data-opener="holder:${role.reviewer}"]`,
      );
      await expect(holder).toHaveText(say.reviewer);
      await press(holder);
      await atTerminal(page, tab.reviewer);

      // The task stays where it was left.
      await page.locator('[id$="-tab-tasks"]').click();
      const worker = detail(page).locator(
        `[data-opener="step-worker:${role.worker}"]`,
      );
      await expect(detail(page).locator(".task-path")).toBeVisible();
      if (!(await worker.isVisible()))
        await detail(page).locator(".task-path button").first().click();
      await expect(worker).toHaveText(say.worker);
      await press(worker);
      await atTerminal(page, tab.worker);
    });

    // What no width changes runs at one width.
    if (width === 390)
      test("a worker put away stays plain text", async ({ page }) => {
        await open(page, "ru", "worktree");
        await openTask(page, folder.empty, "WEB-2");
        await expect(detail(page).locator(".team-facts")).toContainText(
          say.gone,
        );
        await expect(
          detail(page).getByRole("button", { name: say.gone, exact: true }),
        ).toHaveCount(0);
      });

    test("a task and its folder lead to each other", async ({ page }) => {
      await open(page, "ru", "worktree");
      await openTask(page, folder.empty, "WEB-2");
      await press(
        fact(page, say.folder).getByRole("button", { name: "mail-receipts" }),
      );
      await expect(row(page, folder.empty)).toBeFocused();
      await expect(row(page, folder.empty)).toBeInViewport();
    });

    if (width === 390)
      test("a task without a folder says so", async ({ page }, info) => {
        await open(page, "ru", "tasks");
        for (const [key, words] of [
          ["WEB-8", say.noFolder],
          ["WEB-9", say.deleted],
        ] as const) {
          await page.locator(`[data-opener="board:${key}"]`).first().click();
          await expect(fact(page, say.folder)).toHaveText(words);
          await expect(fact(page, say.folder).getByRole("button")).toHaveCount(
            0,
          );
          if (key === "WEB-8")
            await shot(page, {
              path: info.outputPath(
                `ade-486-task-no-folder-ru-${String(width)}.png`,
              ),
              animations: "disabled",
            });
          await detail(page).locator(".team-back").click();
        }
      });

    test("a folder leads to the people in it and shows its other tasks", async ({
      page,
    }) => {
      await open(page, "ru", "worktree");
      await unfold(page, folder.batch, folder.shared, folder.stopped);
      await press(
        row(page, folder.batch).getByRole("button", {
          name: say.more,
          exact: true,
        }),
      );
      const fourth = row(page, folder.batch).getByRole("button", {
        name: /^WEB-6 /,
      });
      await expect(fourth).toBeFocused();

      await press(
        row(page, folder.shared).getByRole("button", {
          name: say.open(say.worker),
        }),
      );
      await atTerminal(page, tab.worker);
      await page.locator('[id$="-tab-worktree"]').click();
      await press(
        row(page, folder.stopped).getByRole("button", {
          name: say.open(say.stopped),
        }),
      );
      await atTerminal(page, tab.stopped);
    });
  });
}

for (const width of [390, 800, 1200])
  test(
    `an opened row draws no text over another at ${String(width)}px (ADE-935)`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description: "the row has another layout at each of the three",
      },
    },
    async ({ page }) => {
      await page.setViewportSize({ width, height: 900 });
      await open(page, "ru", "worktree", (setup) => {
        const long = setup.terminals.find((item) => item.id === tab.long)!;
        long.agent = { ...long.agent!, state: "waiting_approval" };
      });
      await unfold(page, folder.long, folder.batch);
      await expect(row(page, folder.long)).toContainText(words.ru.approval);
      for (const folderId of [folder.long, folder.batch])
        expect(await overlapping(row(page, folderId))).toEqual([]);
    },
  );

test("a folder does not guess what the core did not say", async ({ page }) => {
  const say = words.ru;
  await open(page, "ru", "worktree", (setup) => {
    setup.refuse.push("closed", "task.list");
    setup.terminals.push({
      ...setup.terminals[0]!,
      id: tab.quick,
      project_id: null,
      worktree_id: null,
      agent: undefined,
      accounts: undefined,
      cwd: "/projects/.worktrees/payments/form-fields",
    });
    const batch = setup.worktrees.find((item) => item.id === folder.batch)!;
    batch.holders = [
      { kind: "terminal", terminal_id: tab.quick, state: "running" },
      { kind: "possible_survivors", terminal_id: tab.gone, generation: 1 },
    ];
  });
  const empty = row(page, folder.empty);
  await expect(empty).toContainText(say.nobody);
  await expect(empty).toContainText(say.lastFailed);
  await expect(empty).not.toContainText(say.last);
  await expect(empty).toContainText(say.tasksFailed);
  await expect(empty).not.toContainText(say.noTask);

  const batch = row(page, folder.batch);
  await expect(batch).toContainText(say.elsewhere);
  await expect(batch).toContainText(say.unconfirmed);
  await expect(batch).not.toContainText(say.nobody);
});

/** Drawn on two lines and cut there; the tooltip has the whole text. */
async function cutAtTwoLines(line: Locator, whole: string) {
  const { lines, cut } = await line
    .getByTitle(whole, { exact: true })
    .evaluate((node) => ({
      lines:
        node.clientHeight /
        Number.parseFloat(getComputedStyle(node).lineHeight),
      cut: node.scrollHeight > node.clientHeight,
    }));
  expect(Math.round(lines)).toBe(2);
  expect(cut).toBe(true);
}

/** The role works on the task now. */
function hold(
  setup: ReturnType<typeof fixture>,
  key: string,
  roleId: string,
  n: number,
) {
  const held = setup.tasks.find((item) => item.key === key)!;
  const work = assignment(n, held.id, "work", roleId, true);
  Object.assign(held, {
    status: "working",
    holder: {
      holder: work.holder,
      assignment_id: work.id,
      purpose: "work",
    },
    assignments: [work],
  });
}

/** A lead in the project's own folder, with a task that has no folder. */
function withLead(setup: ReturnType<typeof fixture>) {
  const title = words[setup.language].lead;
  setup.roles.push(roleOf(role.lead, "lead-1", title, tab.lead));
  setup.terminals.push(
    terminal(tab.lead, role.lead, title, folder.main, "running", 4),
  );
  hold(setup, "WEB-8", role.lead, 8);
}

const tell = (page: Page, name: string, data: object) =>
  page.evaluate(
    ([name, data]) =>
      (
        window as unknown as { ADE_TELL: (name: string, data: object) => void }
      ).ADE_TELL(name, data),
    [name, data] as const,
  );

/** The agent's «⋯» on «Терминалы»: the lines about its folder. */
async function openPlace(page: Page, terminalId: string) {
  const chosen = terminalTab(page, terminalId);
  await chosen.click();
  await expect(chosen).toHaveAttribute("aria-selected", "true");
  const header = page.locator(".project-terminals .role-tab-header");
  await header.locator(".role-tab-more").click();
  await expect(header.locator(".role-tab-menu")).toBeVisible();
  return header.locator(".role-place");
}

async function closePlace(page: Page) {
  const header = page.locator(".project-terminals .role-tab-header");
  await header.locator(".role-tab-more").press("Escape");
  await expect(header.locator(".role-tab-menu")).toBeHidden();
}

const placeLine = (place: Locator, label: string) =>
  place
    .locator("dl > div")
    .filter({
      has: place.page().locator("dt", { hasText: new RegExp(`^${label}$`) }),
    })
    .locator("dd");

for (const width of [390, 1024, 1200, 1440]) {
  test.describe(`Where an agent works at ${String(width)}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });

    for (const language of ["ru", "en"] as const) {
      test(`an agent's menu names its folder, branch and task in ${language}`, async ({
        page,
      }, info) => {
        const say = words[language];
        // A phone has the page in a browser, a wide screen in ADE's window.
        const editor = width !== 390;
        await open(page, language, "terminals", (setup) => {
          setup.editor = editor;
          withLead(setup);
          const stopped = setup.terminals.find(
            (item) => item.id === tab.stopped,
          )!;
          stopped.state = "exited";
          stopped.exit = setup.closed[0]!.exit;
        });
        const frame = async (name: string, place: Locator) => {
          await insideWindow(page, place);
          await page.evaluate(() => document.fonts.ready);
          await shot(page, {
            path: info.outputPath(
              `ade-539-${name}-${language}-${String(width)}.png`,
            ),
            animations: "disabled",
          });
        };
        const buttons = (place: Locator) => ({
          changes: place.getByRole("button", {
            name: say.changes,
            exact: true,
          }),
          editor: place.getByRole("button", { name: say.editor, exact: true }),
        });
        const worker = await openPlace(page, tab.worker);
        await expect(placeLine(worker, say.folder)).toHaveText("card-form");
        await expect(placeLine(worker, say.branch)).toHaveText(
          "feature/card-form",
        );
        await expect(placeLine(worker, say.task)).toHaveText(
          `WEB-1 ${say.form}`,
        );
        await expect(buttons(worker).changes).toBeVisible();
        await expect(buttons(worker).editor).toHaveCount(editor ? 1 : 0);
        await frame("worker", worker);
        await closePlace(page);

        // The project's own folder is for no task: the one it holds stands.
        const lead = await openPlace(page, tab.lead);
        await expect(placeLine(lead, say.folder)).toHaveText(say.projectFolder);
        await expect(placeLine(lead, say.branch)).toHaveText("main");
        await expect(placeLine(lead, say.task)).toHaveText(
          `WEB-8 ${say.noFolderTask}`,
        );
        await frame("project-folder", lead);
        await closePlace(page);

        const long = await openPlace(page, tab.long);
        await expect(placeLine(long, say.folder)).toHaveText(longFolder);
        await expect(placeLine(long, say.branch)).toHaveText(longBranch);
        await expect(placeLine(long, say.task)).toHaveText(
          `WEB-7 ${say.longTask}`,
        );
        await cutAtTwoLines(placeLine(long, say.branch), longBranch);
        await cutAtTwoLines(placeLine(long, say.task), `WEB-7 ${say.longTask}`);
        await frame("long-names", long);
        await closePlace(page);

        // The folder goes while the menu is open.
        const stopped = await openPlace(page, tab.stopped);
        await expect(placeLine(stopped, say.folder)).toHaveText("try-sandbox");
        await expect(stopped).toContainText(say.noTask);
        await tell(page, "worktree.removed", {
          worktree_id: folder.stopped,
          project_id: teamId,
        });
        await expect(placeLine(stopped, say.folder)).toHaveText(say.deleted);
        await expect(placeLine(stopped, say.branch)).toHaveCount(0);
        await expect(stopped).not.toContainText(say.noTask);
        await expect(stopped.getByRole("button")).toHaveCount(0);
        await frame("deleted", stopped);
      });
    }
  });
}

for (const width of [390, 1200]) {
  test.describe(`From an agent to its folder and task at ${String(width)}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });
    const say = words.ru;
    /** A tap on the phone, Enter from the keyboard on the desktop. */
    const press = async (control: Locator) => {
      if (width === 390) await control.tap();
      else await control.press("Enter");
    };
    const toTab = (page: Page, name: "code" | "terminals") =>
      page.locator(`[id$="-tab-${name}"]`).click();
    /** The folder whose changes «Код» shows. */
    const shownFolder = (page: Page) =>
      page
        .locator('[role="tabpanel"]:visible')
        .getByRole("combobox", { name: say.folder, exact: true });
    const showFolder = async (page: Page, name: string) => {
      await toTab(page, "code");
      await shownFolder(page).click();
      await page.getByRole("option", { name }).click();
      await expect(shownFolder(page)).toHaveText(name);
      await toTab(page, "terminals");
    };
    const changes = (place: Locator) =>
      place.getByRole("button", { name: say.changes, exact: true });

    test("the menu leads to the changes, the folder and the task", async ({
      page,
    }) => {
      await open(page, "ru", "terminals");
      await expect(terminalTab(page, tab.worker)).toBeVisible();
      // «Код» stands on another folder, so the press has to choose this one.
      await openPlace(page, tab.worker);
      await closePlace(page);
      await showFolder(page, say.projectFolder);
      await press(changes(await openPlace(page, tab.worker)));
      await expect(shownFolder(page)).toHaveText("card-form");

      await toTab(page, "terminals");
      const place = await openPlace(page, tab.worker);
      await press(
        placeLine(place, say.folder).getByRole("button", { name: "card-form" }),
      );
      const shared = row(page, folder.shared);
      await expect(shared).toBeFocused();
      await expect(shared.locator(".wt-path")).toBeInViewport();
      await expect(shared.locator(".wt-path")).toHaveText(
        `/projects/.worktrees/${teamProject.key}/card-form`,
      );

      await toTab(page, "terminals");
      const again = await openPlace(page, tab.worker);
      await press(placeLine(again, say.task).getByRole("button"));
      await expect(detail(page).locator(".team-view-head .task-id")).toHaveText(
        "WEB-1",
      );
    });

    test("the menu follows a terminal to another folder", async ({ page }) => {
      await open(page, "ru", "terminals");
      const place = await openPlace(page, tab.worker);
      await expect(placeLine(place, say.folder)).toHaveText("card-form");
      await tell(page, "terminal.updated", {
        terminal: {
          ...terminal(
            tab.worker,
            role.worker,
            say.worker,
            folder.batch,
            "running",
            0,
          ),
          cwd: `/projects/.worktrees/${teamProject.key}/form-fields`,
        },
      });
      await expect(placeLine(place, say.folder)).toHaveText("form-fields");
      await expect(placeLine(place, say.branch)).toHaveText(
        "feature/form-fields",
      );
      await expect(placeLine(place, say.task)).toContainText(
        `WEB-3 ${say.batch[0]}`,
      );
      await expect(placeLine(place, say.task)).toContainText(say.moreTasks);
      await press(changes(place));
      await expect(shownFolder(page)).toHaveText("form-fields");

      await toTab(page, "terminals");
      const again = await openPlace(page, tab.worker);
      await press(placeLine(again, say.task).getByRole("button"));
      await expect(detail(page).locator(".team-view-head .task-id")).toHaveText(
        "WEB-3",
      );
    });

    test("an agent in the project's folder leads to that one", async ({
      page,
    }) => {
      await open(page, "ru", "terminals", withLead);
      await openPlace(page, tab.lead);
      await closePlace(page);
      await showFolder(page, "card-form");
      await press(changes(await openPlace(page, tab.lead)));
      await expect(shownFolder(page)).toHaveText(say.projectFolder);
    });
  });
}

test("the menu names the folder's task that the agent holds", async ({
  page,
}) => {
  const say = words.ru;
  await open(page, "ru", "terminals", (setup) => {
    setup.terminals.find((item) => item.id === tab.worker)!.worktree_id =
      folder.batch;
    // The first task it holds is in another folder, and this folder's first
    // task is not its own.
    hold(setup, "WEB-2", role.worker, 12);
    hold(setup, "WEB-3", role.reviewer, 13);
    hold(setup, "WEB-5", role.worker, 15);
  });
  const place = await openPlace(page, tab.worker);
  await expect(placeLine(place, say.folder)).toHaveText("form-fields");
  const link = placeLine(place, say.task).getByRole("button");
  await expect(link).toHaveText(`WEB-5 ${say.batch[2]}`);
  await link.click();
  await expect(detail(page).locator(".team-view-head .task-id")).toHaveText(
    "WEB-5",
  );
});

test("the menu opens the agent's folder in the editor", async ({ page }) => {
  await open(page, "ru", "terminals", (setup) => {
    setup.editor = true;
  });
  const place = await openPlace(page, tab.worker);
  await place
    .getByRole("button", { name: words.ru.editor, exact: true })
    .click();
  await expect
    .poll(() => page.evaluate(() => Reflect.get(window, "ADE_OPENED")))
    .toEqual([`/projects/.worktrees/${teamProject.key}/card-form`]);
});

test("the menu does not guess a task that was not read", async ({ page }) => {
  const say = words.ru;
  await open(page, "ru", "terminals", (setup) => {
    setup.refuse.push("task.list");
  });
  const place = await openPlace(page, tab.stopped);
  await expect(placeLine(place, say.folder)).toHaveText("try-sandbox");
  await expect(place).toContainText(say.tasksFailed);
  await expect(place).not.toContainText(say.noTask);
});
