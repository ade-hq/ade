// @ts-nocheck
// Probe only: the frames of ADE-935. Not for main.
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
      case "worktree.cleanup.plan":
        return reply({ mode: "suggest", project_mode: "inherit", days: 3, automatic_available: true, default_branch: "main", folders: (setup as any).plan, next: null, last_pass: { at: setup.worktrees[0]!.updated_at } });
      case "worktree.cleanup.log":
        return reply({ entries: [], next: null });
      case "worktree.changes": {
        const at = setup.worktrees.findIndex((item) => item.id === (args as any).worktree_id);
        const total = [2, 0, 14, 0, 1, 0, 3][at % 7]!;
        if (at === 4) return refuse("timeout");
        setTimeout(() => reply({ worktree_id: (args as any).worktree_id, project_id: setup.project.id, branch: null, head: null, merging: false, read_at: setup.worktrees[0]!.updated_at, files: [], total, truncated: false }), 20);
        return;
      }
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
                ["agents", "accounts", "tasks", "worktree_cleanup", "worktree_changes"].includes(name),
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


test.describe.configure({ mode: "parallel" });

const reasons = [
  ["task_open", "all", (n) => ({ task_ids: [id(23, n)] })],
  [null, null, () => ({})],
  ["uncommitted", "all", () => ({ modified: 12, untracked: 2 })],
  ["no_closed_task", "automatic", () => ({})],
  ["in_use", "all", () => ({ terminal_ids: [tab.worker] })],
  ["not_in_main", "all", () => ({})],
];

/** 1, 5 or 30 folders: the main copy, then the others by their age. */
function grow(setup, count, language) {
  const uuidName = "01a254bc-f780-7031-8010-000000000099";
  const all = setup.worktrees;
  // A folder that is named by an id, with a task and, the last one, without.
  all[1].path = all[1].canonical_path = `/projects/.worktrees/payments/${uuidName}`;
  all[1].task = uuidName;
  for (let n = 7; all.length < count; n += 1) {
    const name = n % 5 === 0 ? `01a254bc-f780-7031-8010-0000000001${String(n).padStart(2, "0")}` : `folder-${n}`;
    const one = worktree(id(20, n), name, n % 5 === 0 ? `experiment-${n}` : `feature/folder-${n}`);
    all.push(one);
    if (n % 5 !== 0) setup.tasks.push(task(n + 10, `${setup.tasks[n % 7].title}`, one.id));
  }
  all.length = count;
  all.forEach((item, n) => (item.created_at = ago(6000 - n * 100)));
  setup.plan = all.slice(1).map((item, n) => {
    const [reason, holds, details] = reasons[n % reasons.length];
    return { worktree_id: item.id, task_ids: [], branch: item.branch, head: item.head, reason, holds, details: details(n + 1), partly_removed: false };
  });
  setup.project.summary.worktrees.total = count;
  setup.project.summary.worktrees.sibling = count - 1;
  setup.terminals = setup.terminals.filter((item) => all.some((folder) => folder.id === item.worktree_id));
}

async function frame(page, info, name) {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await page.waitForTimeout(400);
  const seen = await page.evaluate(() => ({
    wide: document.documentElement.scrollWidth - document.documentElement.clientWidth,
    rows: [...new Set([...document.querySelectorAll(".wt-row")].map((row) => row.getBoundingClientRect().height.toFixed(1)))],
  }));
  console.log(`ROWS ${name} ${seen.rows.join(" ")} sideways ${seen.wide}`);
  await shot(page, { path: info.outputPath(`${name}.png`), animations: "disabled" });
}

for (const language of ["ru", "en"])
  for (const [width, height, tall] of [[390, 844, 1500], [800, 600, 1200], [1200, 900, 1000], [2560, 1440, 1440]])
    test(`worktree ${language} ${width}`, async ({ page }, info) => {
      const at = `${language}-${width}`;
      await page.setViewportSize({ width, height });
      await open(page, language, "worktree", (setup) => grow(setup, 6, language));
      await expect(page.locator(".wt-row")).toHaveCount(6);
      await frame(page, info, `${at}-n6-1`);
      await page.setViewportSize({ width, height: tall });
      await frame(page, info, `${at}-n6-2-tall`);
      await page.locator(".wt-row").nth(1).click();
      await frame(page, info, `${at}-n6-3-row-open`);
      await page.locator(".wt-row").nth(1).click();
      await page.locator(".wt-cleanup-line button").click();
      await frame(page, info, `${at}-n6-4-choose`);
    });

for (const [width, height] of [[390, 844], [800, 600], [1200, 900], [2560, 1440]])
  for (const count of [1, 30])
    test(`worktree many ${width} ${count}`, async ({ page }, info) => {
      await page.setViewportSize({ width, height: count === 30 ? (width === 390 ? 4600 : width === 800 ? 4000 : 2600) : height });
      await open(page, "ru", "worktree", (setup) => grow(setup, count, "ru"));
      await expect(page.locator(".wt-row")).toHaveCount(count);
      await page.locator(".wt-cleanup-history > summary").click();
      await frame(page, info, `ru-${width}-n${count}`);
    });
