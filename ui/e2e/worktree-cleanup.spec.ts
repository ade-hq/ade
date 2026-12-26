// ADE-545: the cleanup of finished tasks' folders in «Worktree» (core-ipc.md
// 4.4.9): what can go, why the rest stays, the pin, a removal and its history.
// The shell and its IPC adapter are the built ones; the core is a bridge in
// the page that judges a folder again when it is asked to remove it.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type {
  Common_Terminal,
  Common_Worktree,
  Worktrees_CleanupFolder,
  Worktrees_CleanupLogEntry,
  Worktrees_CleanupMode,
  Worktrees_CleanupPass,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  ago,
  epoch,
  teamId,
  teamProject,
  terminals as sharedTerminals,
} from "./support/control-core";

type Language = "ru" | "en";

const id = (group: number, n: number) =>
  `01a254bc-f780-70${String(group).padStart(2, "0")}-8010-${String(n).padStart(12, "0")}`;
const head = "a".repeat(40);

const longFolder =
  "repeat-charge-after-the-bank-answered-late-and-receipt-sent";

/** Every folder of the fixture, in the order of the core's ids. */
const folders = [
  "main",
  "card-form",
  "mail-receipts",
  longFolder,
  "refund-note",
  "try-sandbox",
  "old-copy",
  "payment-date",
  "address-fields",
  "phone-fields",
  "bank-choice",
  "wip-refund",
] as const;
type Folder = (typeof folders)[number];
const folderId = (name: Folder) => id(30, folders.indexOf(name) + 1);
const taskId = (n: number) => id(31, n);
const tab = id(32, 1);

const words = {
  ru: {
    title: "Уборка",
    summary: "Можно убрать: 6. Останутся: 5.",
    pinnedSummary: "Можно убрать: 5. Останутся: 6.",
    ready: "Можно убрать",
    note: "Задачи закрыты, изменения уже в основной ветке.",
    byHand: "Можно убрать вручную",
    stays: "Останутся",
    nothing: "Убирать пока нечего",
    remove: (n: number) => `Убрать выбранные (${String(n)})`,
    confirm: "Удалить эти папки? Ветки останутся.",
    yes: "Да, удалить",
    cancel: "Отмена",
    result: "Убрано: 2. Освободилось 1,5 ГБ.",
    kept: "Не убрано: 1. Причина указана у каждой папки.",
    finish: "Закончить удаление",
    off: "Уборка выключена в настройках",
    pin: "Не убирать эту папку",
    pinned: "Закреплена",
    history: "Что убрано за 30 дней",
    historyEmpty: "За 30 дней ничего не убрано",
    more: "Показать ещё",
    worker: "Разработчик экрана оплаты картой и повторных списаний 12",
    cutOff:
      "Удаление прервалось на середине, часть файлов уже удалена. Ветка цела, удаление можно закончить.",
    changed: "Пока список был открыт, папка изменилась. Она осталась.",
    reasons: {
      "try-sandbox": "У папки нет задачи.",
      "old-copy": "Папку создал не adehq, сам он её не удалит.",
      "payment-date":
        "Есть несохранённые в Git файлы: 3. Сохраните их коммитом или удалите.",
      "address-fields": "Задача WEB-4 ещё открыта.",
      "phone-fields":
        "Есть файлы, которых нет в Git: .env, app (3), certs, keys, logs и ещё 2, всего файлов: 9. Проверьте их и удалите папку в её строке ниже.",
      "bank-choice":
        "Здесь открыт терминал: Разработчик экрана оплаты картой и повторных списаний 12. Завершите работу в нём.",
      "wip-refund":
        "Удаление прервалось на середине, а в папке есть новые файлы: 2. Перенесите их в другое место, потом закончите удаление.",
    },
    pinnedWhy:
      "Закреплена вами. Снимите отметку «Не убирать эту папку», если она больше не нужна.",
    newFile:
      "Есть несохранённые в Git файлы: 1. Сохраните их коммитом или удалите.",
    past: [
      "refund-note: {time}, 100 МБ, вами",
      "card-form: WEB-1, {time}, 1,4 ГБ, вами",
      "old-form: {time}, 12,3 МБ, lead",
      "big-build: {time}, размер неизвестен, из командной строки",
      "half-gone: {time}, с телефона. Папка удалена не полностью, остаток: /projects/.worktrees/payments/half-gone",
      "locked-one: {time}, автоматически. Удалить не получилось: Git завершился с ошибкой",
    ],
  },
  en: {
    title: "Cleanup",
    summary: "Can be removed: 6. Will stay: 5.",
    pinnedSummary: "Can be removed: 5. Will stay: 6.",
    ready: "Can be removed",
    note: "The tasks are closed and the changes are already in the main branch.",
    byHand: "Can be removed by hand",
    stays: "Will stay",
    nothing: "Nothing to remove yet",
    remove: (n: number) => `Remove selected (${String(n)})`,
    confirm: "Delete these folders? The branches stay.",
    yes: "Yes, delete",
    cancel: "Cancel",
    result: "Removed: 2. 1.5 GB freed.",
    kept: "Not removed: 1. Each folder says why.",
    finish: "Finish the removal",
    off: "Cleanup is off in Settings",
    pin: "Do not remove this folder",
    pinned: "Pinned",
    history: "Removed in the last 30 days",
    historyEmpty: "Nothing was removed in 30 days",
    more: "Show more",
    worker: "Developer of the card payment screen and repeated charges 12",
    cutOff:
      "The removal was cut off half way, and some files are already deleted. The branch is intact, and the removal can be finished.",
    changed: "The folder changed while the list was open. It stays.",
    reasons: {
      "try-sandbox": "The folder has no task.",
      "old-copy":
        "adehq did not make this folder and will not remove it by itself.",
      "payment-date": "Files not saved in Git: 3. Commit or delete them.",
      "address-fields": "Task WEB-4 is still open.",
      "phone-fields":
        "It has files that are not in Git: .env, app (3), certs, keys, logs and 2 more, 9 files in all. Check them, then remove the folder from its own row below.",
      "bank-choice":
        "A terminal is open here: Developer of the card payment screen and repeated charges 12. Finish the work in it.",
      "wip-refund":
        "The removal was cut off half way, and the folder has new files: 2. Move them elsewhere, then finish the removal.",
    },
    pinnedWhy:
      "You pinned it. Clear “Do not remove this folder” if you no longer need it.",
    newFile: "Files not saved in Git: 1. Commit or delete them.",
    past: [
      "refund-note: {time}, 100 MB, by you",
      "card-form: WEB-1, {time}, 1.4 GB, by you",
      "old-form: {time}, 12.3 MB, lead",
      "big-build: {time}, size unknown, from the command line",
      "half-gone: {time}, from the phone. The folder was not deleted completely. What is left: /projects/.worktrees/payments/half-gone",
      "locked-one: {time}, automatically. Could not be removed: Git returned an error",
    ],
  },
} satisfies Record<Language, object>;

const staying = [
  "payment-date",
  "address-fields",
  "phone-fields",
  "bank-choice",
  "wip-refund",
] as const;
const ready = [
  "card-form",
  "mail-receipts",
  longFolder,
  "refund-note",
] as const;
const byHand = ["try-sandbox", "old-copy"] as const;

function worktree(name: Folder): Common_Worktree {
  const main = name === "main";
  const path = main
    ? teamProject.path
    : `/projects/.worktrees/${teamProject.key}/${name}`;
  return {
    id: folderId(name),
    project_id: teamId,
    path,
    canonical_path: path,
    location: main ? "main" : "sibling",
    origin: main || name === "old-copy" ? "discovered" : "ade",
    task: main ? null : name,
    branch: main ? "main" : `feature/${name}`,
    head,
    base_commit: main ? null : head,
    state: name === "refund-note" || name === "wip-refund" ? "failed" : "ready",
    locked: null,
    prunable: null,
    path_issue: null,
    holders: [],
    pinned_at: null,
    created_at: ago(600),
    updated_at: ago(600),
  };
}

function judged(
  name: Folder,
  reason: Worktrees_CleanupFolder["reason"] = null,
  details: Worktrees_CleanupFolder["details"] = {},
  more: Partial<Worktrees_CleanupFolder> = {},
): Worktrees_CleanupFolder {
  return {
    worktree_id: folderId(name),
    branch: name === "main" ? "main" : `feature/${name}`,
    head,
    task_ids: [],
    reason,
    holds: reason === null ? null : "all",
    details,
    partly_removed: false,
    ...more,
  };
}

function task(n: number, title: string, name: Folder | null, closed: boolean) {
  return {
    id: taskId(n),
    project_id: teamId,
    key: `WEB-${String(n)}`,
    title,
    state: closed ? "closed" : "open",
    status: closed ? "closed" : "waiting",
    step: closed ? "merge" : "worker",
    kind: "implementation",
    branch: name ? `feature/${name}` : null,
    head: null,
    holder: null,
    assignments: [],
    parent_id: null,
    stacked_on: null,
    report_id: null,
    worktree_id: name ? folderId(name) : null,
    review: null,
    outcome: closed ? "merged" : null,
    ci: "none",
    created_at: ago(300),
    updated_at: ago(100 + n),
  };
}

function past(
  n: number,
  name: string,
  by: Worktrees_CleanupLogEntry["by"],
  more: Partial<Worktrees_CleanupLogEntry>,
): Worktrees_CleanupLogEntry {
  return {
    op_id: id(33, n),
    at: ago(60 * n),
    path: `/projects/.worktrees/${teamProject.key}/${name}`,
    branch: `feature/${name}`,
    task_ids: [],
    by,
    outcome: "removed",
    freed_bytes: null,
    ...more,
  };
}

const lastCheck = { ru: "Последняя проверка: ", en: "Last check: " };

type Setup = FixtureBuild & {
  language: Language;
  welcome: typeof fixtureWelcome;
  offered: boolean;
  project: typeof teamProject;
  terminals: Common_Terminal[];
  worktrees: Common_Worktree[];
  plan: Worktrees_CleanupFolder[];
  mode: Worktrees_CleanupMode;
  log: Worktrees_CleanupLogEntry[];
  /** What each folder takes on the disk. */
  sizes: Record<string, number>;
  tasks: ReturnType<typeof task>[];
  /** Folders and removals of one answer. */
  page: number;
  /** The second page of the plan waits for ADE_GO. */
  slow: boolean;
  /** `worktree.pin` answers only when `ADE_GO` lets it. */
  holdPin: boolean;
  epoch: string;
  /** The core's last look at the folders by itself; none by default. */
  lastPass: Worktrees_CleanupPass | null;
};

function fixture(language: Language) {
  const base = sharedTerminals[0]!;
  return {
    language,
    welcome: fixtureWelcome,
    offered: true,
    project: teamProject,
    terminals: [
      {
        ...base,
        id: tab,
        worktree_id: folderId("bank-choice"),
        title: words[language].worker,
        title_user: words[language].worker,
        position: 0,
      },
    ],
    worktrees: folders.map(worktree),
    plan: [
      judged("main", "main_folder"),
      judged("card-form", null, {}, { task_ids: [taskId(1)] }),
      judged("mail-receipts", null, {}, { task_ids: [taskId(2)] }),
      judged(longFolder, null, {}, { task_ids: [taskId(3)] }),
      judged("refund-note", null, {}, { partly_removed: true }),
      judged("try-sandbox", "no_closed_task", {}, { holds: "automatic" }),
      judged("old-copy", "not_by_ade", {}, { holds: "automatic" }),
      judged("payment-date", "uncommitted", { modified: 1, untracked: 2 }),
      judged("address-fields", "task_open", { task_ids: [taskId(4)] }),
      judged("phone-fields", "ignored_files", {
        groups: [".env", "app", "certs", "keys", "logs", "seed", "tmp"].map(
          (path) => ({ path, files: path === "app" ? 3 : 1 }),
        ),
        count: 9,
      }),
      judged("bank-choice", "in_use", { terminal_ids: [tab] }),
      judged(
        "wip-refund",
        "uncommitted",
        { modified: 0, untracked: 2 },
        { partly_removed: true },
      ),
    ],
    mode: "suggest" as Worktrees_CleanupMode,
    log: [
      past(
        1,
        "old-form",
        { kind: "role", key: "lead" },
        {
          freed_bytes: 12_300_000,
        },
      ),
      past(2, "big-build", { kind: "cli", session: "lead" }, {}),
      past(
        3,
        "half-gone",
        { kind: "phone" },
        {
          outcome: "leftover",
          leftover_path: "/projects/.worktrees/payments/half-gone",
        },
      ),
      past(
        4,
        "locked-one",
        { kind: "automatic" },
        {
          outcome: "failed",
          code: "git_failed",
        },
      ),
    ],
    sizes: {
      [folderId("card-form")]: 1_400_000_000,
      [folderId("refund-note")]: 100_000_000,
    } as Record<string, number>,
    tasks: [
      task(1, "Card form", "card-form", true),
      task(2, "Receipts", "mail-receipts", true),
      task(3, "Repeat charge", longFolder, true),
      task(4, "Address fields", "address-fields", false),
    ],
    page: 5,
    slow: false,
    holdPin: false,
    epoch,
    lastPass: null as Worktrees_CleanupPass | null,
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
  let go = () => undefined as void;
  const requests: { op: string; args: unknown }[] = [];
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
  const publish = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
  const judged = (worktreeId: string) =>
    setup.plan.find((item) => item.worktree_id === worktreeId)!;

  /** One page after the cursor, and the cursor of the next one. */
  function page<T>(all: T[], key: (item: T) => string, after?: string) {
    const from = after ? all.findIndex((item) => key(item) === after) + 1 : 0;
    const items = all.slice(from, from + setup.page);
    const more = from + setup.page < all.length;
    return { items, next: more ? key(items[items.length - 1]!) : null };
  }

  function answer(request: Extract<ClientFrame, { t: "req" }>) {
    const { op, id } = request;
    const args = (request.args ?? {}) as {
      worktree_id: string;
      worktree_ids?: string[];
      pinned?: boolean;
      cleanup?: { branch: string | null; head: string | null };
      after?: string;
      before?: string;
      limit?: number;
    };
    const reply = (result: object) =>
      send({ t: "res", id, ev, ok: true, result });
    const refuse = (code: string, details: object = {}) =>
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
    const operation: string = op;
    requests.push({ op: operation, args: request.args });
    switch (operation) {
      case "core.status":
        return reply({ ...status, limits });
      case "events.subscribe":
        return reply({
          sub: ++sub,
          cursor: { epoch: setup.epoch, ev },
          snapshot: {
            core: status,
            projects: [setup.project],
            roles: [],
            terminals: setup.terminals,
            operations: [],
            worktrees: setup.worktrees,
            accounts: [],
          },
        });
      case "events.unsubscribe":
        return reply({});
      case "terminal.list":
        return reply({ terminals: setup.terminals });
      case "worktree.list":
        return reply({ worktrees: setup.worktrees });
      case "worktree.cleanup.plan": {
        const { items, next } = page(
          setup.plan.filter(
            (item) =>
              !args.worktree_ids ||
              args.worktree_ids.includes(item.worktree_id),
          ),
          (item) => item.worktree_id,
          args.after,
        );
        const plan = {
          mode: setup.mode,
          project_mode: "inherit",
          days: 3,
          automatic_available: true,
          default_branch: "main",
          folders: items,
          next,
          last_pass: setup.lastPass,
        };
        if (!setup.slow || !args.after) return reply(plan);
        go = () => reply(plan);
        return;
      }
      case "worktree.cleanup.log": {
        const all = args.limit ? setup.log.slice(0, args.limit) : setup.log;
        if (args.limit) return reply({ entries: all, next: null });
        const { items, next } = page(all, (item) => item.op_id, args.before);
        return reply({ entries: items, next });
      }
      case "worktree.pin": {
        const found = setup.worktrees.find(
          (item) => item.id === args.worktree_id,
        )!;
        const pinned = args.pinned === true;
        found.pinned_at = pinned ? new Date().toISOString() : null;
        const folder = judged(found.id);
        folder.reason = pinned ? "pinned" : null;
        folder.holds = pinned ? "all" : null;
        if (setup.holdPin) {
          go = () => {
            publish("worktree.updated", { worktree: found });
            reply({ worktree: found });
          };
          return;
        }
        publish("worktree.updated", { worktree: found });
        return reply({ worktree: found });
      }
      case "worktree.remove": {
        const folder = judged(args.worktree_id);
        const { cleanup } = args;
        if (!cleanup) return refuse("unsupported");
        if (folder.holds === "all")
          return refuse("worktree_kept", {
            ...folder.details,
            reason: folder.reason,
          });
        if (cleanup.head !== folder.head || cleanup.branch !== folder.branch)
          return refuse("worktree_kept", { reason: "changed_since_plan" });
        const gone = setup.worktrees.find(
          (item) => item.id === folder.worktree_id,
        )!;
        setup.worktrees = setup.worktrees.filter((item) => item !== gone);
        setup.plan = setup.plan.filter((item) => item !== folder);
        setup.log.unshift({
          op_id: request.op_id!,
          at: new Date().toISOString(),
          path: gone.path,
          branch: gone.branch,
          task_ids: folder.task_ids,
          by: { kind: "owner" },
          outcome: "removed",
          freed_bytes: setup.sizes[gone.id] ?? null,
        });
        publish("worktree.removed", {
          worktree_id: gone.id,
          project_id: gone.project_id,
        });
        return reply({
          worktree_id: gone.id,
          removed_path: gone.path,
          evidence: { kind: "merged", ref: "refs/heads/main", commit: null },
          branch: { outcome: "not_requested" },
        });
      }
      case "account.list":
        return reply({ accounts: [] });
      case "role.list":
        return reply({ roles: [] });
      case "task.list":
        return reply({ tasks: setup.tasks, next: null });
      case "mail.list":
        return reply({ messages: [], next: null });
      default:
        return refuse("unsupported");
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_REQUESTS: (op: string) =>
      requests.filter((item) => item.op === op).map((item) => item.args),
    /** Somebody works in the folder, and the page does not hear of it. */
    ADE_CHANGE: (worktreeId: string, change: object) => {
      Object.assign(judged(worktreeId), change);
    },
    /** A pass ended: it removed these folders by itself. */
    ADE_PASS: (pass: Worktrees_CleanupPass, removed: string[]) => {
      setup.lastPass = pass;
      setup.plan = setup.plan.filter(
        (item) => !removed.includes(item.worktree_id),
      );
      publish("worktree.cleanup.passed", {
        project_id: setup.project.id,
        last_pass: pass,
      });
    },
    /** The core's own removal: the folder is gone, or it stays with an error. */
    ADE_REMOVAL: (entry: Worktrees_CleanupLogEntry) => {
      setup.log.unshift(entry);
      const gone = setup.worktrees.find((item) => item.path === entry.path)!;
      if (entry.outcome === "failed") return;
      setup.worktrees = setup.worktrees.filter((item) => item !== gone);
      setup.plan = setup.plan.filter((item) => item.worktree_id !== gone.id);
      publish("worktree.removed", {
        worktree_id: gone.id,
        project_id: gone.project_id,
      });
    },
    ADE_GO: () => {
      setup.slow = false;
      go();
    },
    ADE_DROP: () => {
      down = true;
      deliver(0xff, { reason: "closed" });
    },
    ADE_RETURN: () => {
      down = false;
    },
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
        if (command === "core_open" && "channel" in args) {
          if (down) throw new Error("the core is not reachable");
          channel = callbacks.get(args.channel.id);
          index = 0;
          sub = 0;
          return { conn: 1 };
        }
        if (command === "core_send" && args instanceof Uint8Array) {
          const frame: ClientFrame = JSON.parse(
            new TextDecoder().decode(args.subarray(1)),
          );
          if (frame.t === "hello") {
            const known = ["agents", "accounts", "tasks"];
            if (setup.offered) known.push("worktree_cleanup");
            send({
              ...setup.welcome,
              core,
              features: frame.features.filter((name) => known.includes(name)),
            });
          }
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
  change: (setup: ReturnType<typeof fixture>) => void = () => undefined,
) {
  const setup = fixture(language);
  change(setup);
  await addCoreBridge<Setup>(page, bridge, setup);
  await page.goto(`/?project=${teamId}&tab=worktree`);
}

interface Bridge {
  ADE_REQUESTS(op: string): Record<string, unknown>[];
  ADE_CHANGE(worktreeId: string, change: object): void;
  ADE_PASS(pass: Worktrees_CleanupPass, removed: string[]): void;
  ADE_REMOVAL(entry: Worktrees_CleanupLogEntry): void;
  ADE_GO(): void;
  ADE_DROP(): void;
  ADE_RETURN(): void;
}

const requested = (page: Page, op: string) =>
  page.evaluate((op) => (window as unknown as Bridge).ADE_REQUESTS(op), op);

const change = (
  page: Page,
  name: Folder,
  to: Partial<Worktrees_CleanupFolder>,
) =>
  page.evaluate(
    ([worktreeId, to]) =>
      (window as unknown as Bridge).ADE_CHANGE(worktreeId, to),
    [folderId(name), to] as const,
  );

const block = (page: Page) => page.locator(".wt-cleanup");
const listed = (page: Page, name: Folder) =>
  block(page).locator(`[data-cleanup="${folderId(name)}"]`);
const ownRow = (page: Page, name: Folder) =>
  page.locator(`li.core-worktree[data-worktree="${folderId(name)}"]`);
const group = (page: Page, name: "ready" | "byHand" | "stays") =>
  block(page).locator(`[data-group="${name}"]`);
const button = (area: Page | Locator, name: string) =>
  area.getByRole("button", { name, exact: true });

/** The heading, the note and the folders that can go, as they are read. */
const readyOrder = (page: Page) =>
  group(page, "ready")
    .locator("h5, .wt-cleanup-note, li")
    .evaluateAll((nodes) =>
      nodes.map(
        (node) => node.getAttribute("data-cleanup") ?? node.textContent,
      ),
    );

/** No folder that stays has anything to tick. */
async function onlyRemovableIsOffered(page: Page) {
  await expect(group(page, "stays").getByRole("checkbox")).toHaveCount(0);
}

/** Nothing in `area` reaches past the window's sides or is cut. */
async function insideWindow(page: Page, area: Locator) {
  const outside = await area.evaluate((node) =>
    [node, ...node.querySelectorAll("button, p, span, li, label, summary")]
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

for (const width of [390, 1024, 1200, 1440]) {
  test.describe(`The cleanup of task folders at ${String(width)}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });

    for (const language of ["ru", "en"] as const) {
      test(`lists, pins, removes and remembers in ${language}`, async ({
        page,
      }, info) => {
        const say = words[language];
        const frame = async (name: string, target: Locator) => {
          await target.evaluate((node) =>
            node.scrollIntoView({ block: "start" }),
          );
          await insideWindow(page, target);
          await page.evaluate(() => document.fonts.ready);
          await shot(page, {
            path: info.outputPath(
              `ade-545-${name}-${language}-${String(width)}.png`,
            ),
            animations: "disabled",
          });
        };
        await open(page, language);

        // What can go is ticked, what only a person removes is not, and what
        // stays has nothing to tick and says why.
        await expect(block(page).getByRole("heading", { level: 4 })).toHaveText(
          say.title,
        );
        await expect(block(page)).toContainText(say.summary);
        await expect(group(page, "ready").getByRole("heading")).toHaveText(
          say.ready,
        );
        for (const name of ready)
          await expect(listed(page, name).getByRole("checkbox")).toBeChecked();
        for (const name of byHand) {
          await expect(
            group(page, "byHand").locator(`[data-cleanup="${folderId(name)}"]`),
          ).toContainText(say.reasons[name]);
          await expect(
            listed(page, name).getByRole("checkbox"),
          ).not.toBeChecked();
        }
        for (const name of staying)
          await expect(
            group(page, "stays").locator(`[data-cleanup="${folderId(name)}"]`),
          ).toContainText(say.reasons[name]);
        await onlyRemovableIsOffered(page);
        await frame("can-go-and-long-names", block(page));
        await frame("stays", group(page, "stays"));

        // A removal that was cut off is finished beside its text, and not
        // while new files lie there.
        const half = listed(page, "refund-note");
        await expect(half).toContainText(say.cutOff);
        await expect(half.getByRole("button")).toHaveText(say.finish);
        await expect(half.getByRole("button")).toBeEnabled();
        await expect(
          listed(page, "wip-refund").getByRole("button"),
        ).toBeDisabled();
        await frame("cut-off", half);

        // The pin in the folder's own row moves it among those that stay.
        const own = ownRow(page, longFolder);
        await own.getByRole("checkbox", { name: say.pin }).click();
        await expect(own).toContainText(say.pinned);
        await expect(
          group(page, "stays").locator(
            `[data-cleanup="${folderId(longFolder)}"]`,
          ),
        ).toContainText(say.pinnedWhy);
        await expect(block(page)).toContainText(say.pinnedSummary);
        await onlyRemovableIsOffered(page);
        await frame("pin", own);

        // The question names the folders, and a no removes nothing.
        await button(page, say.remove(3)).click();
        const question = block(page).getByRole("group", { name: say.title });
        await expect(question).toContainText(say.confirm);
        await expect(question.getByRole("listitem")).toHaveText([
          "card-form",
          "mail-receipts",
          "refund-note",
        ]);
        await frame("question", question);
        await button(question, say.cancel).click();
        await expect(button(page, say.remove(3))).toBeFocused();
        expect(await requested(page, "worktree.remove")).toEqual([]);

        // A file came after the list was read: its folder stays with it.
        await change(page, "mail-receipts", {
          reason: "uncommitted",
          holds: "all",
          details: { modified: 0, untracked: 1 },
        });
        await button(page, say.remove(3)).click();
        await button(question, say.yes).click();
        await expect(block(page)).toContainText(say.result);
        await expect(block(page)).toContainText(say.kept);
        await expect(listed(page, "mail-receipts")).toContainText(say.newFile);
        await onlyRemovableIsOffered(page);
        for (const name of ["card-form", "refund-note"] as const)
          await expect(ownRow(page, name)).toHaveCount(0);
        await expect(ownRow(page, "mail-receipts")).toHaveCount(1);
        const asked = await requested(page, "worktree.remove");
        expect(asked).toEqual(
          (["card-form", "mail-receipts", "refund-note"] as const).map(
            (name) => ({
              worktree_id: folderId(name),
              cleanup: { branch: `feature/${name}`, head },
            }),
          ),
        );
        await frame("some-stayed", block(page));

        const history = block(page).locator(".wt-cleanup-history");
        await history.getByText(say.history).click();
        await expect(history.getByRole("listitem")).toHaveCount(5);
        await button(history, say.more).click();
        await expect(history.getByRole("listitem")).toHaveCount(6);
        await expect(button(history, say.more)).toHaveCount(0);
        const rows = await history.getByRole("listitem").evaluateAll((items) =>
          items.map((item) => {
            const lines = [...item.querySelectorAll("p")];
            return `${item.querySelector("span")!.textContent}: ${lines
              .map((line) => line.textContent)
              .join(". ")}`;
          }),
        );
        const time = /(?:(?:[A-Z][a-z]{2} \d+|\d+ \S+), )?\d\d:\d\d/;
        expect(
          rows.map((row) =>
            row.replace(/\u00a0/g, " ").replace(time, "{time}"),
          ),
        ).toEqual(say.past);
        await frame("history", history);
      });

      test(`has nothing to remove in ${language}`, async ({ page }, info) => {
        const say = words[language];
        await open(page, language, (setup) => {
          setup.worktrees = setup.worktrees.slice(0, 1);
          setup.plan = setup.plan.slice(0, 1);
          setup.log = [];
        });
        await expect(block(page)).toContainText(say.nothing);
        await expect(block(page).getByRole("checkbox")).toHaveCount(0);
        await expect(block(page).locator("button")).toHaveCount(0);
        await block(page).getByText(say.history).click();
        await expect(block(page)).toContainText(say.historyEmpty);
        await insideWindow(page, block(page));
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(
            `ade-545-empty-${language}-${String(width)}.png`,
          ),
          animations: "disabled",
        });
      });
    }
  });
}

test.describe("The cleanup of task folders", () => {
  test.use({ viewport: { width: 1200, height: 900 } });
  const say = words.en;

  test("never offers a folder that must stay", async ({ page }) => {
    await open(page, "en");
    await expect(button(page, say.remove(4))).toBeEnabled();
    for (const name of staying)
      await expect(listed(page, name).getByRole("checkbox")).toHaveCount(0);
    await button(page, say.remove(4)).click();
    await expect(
      block(page).getByRole("group", { name: say.title }).getByRole("listitem"),
    ).toHaveText([...ready].sort());
  });

  for (const language of ["ru", "en"] as const) {
    const {
      ready: title,
      note,
      cutOff,
      changed,
      remove,
      yes,
    } = words[language];

    // A removal that was cut off is offered without a look at its task or at
    // the main branch, so the note never stands over it.
    test(`says that the changes are in the main branch only where they are, in ${language}`, async ({
      page,
    }) => {
      await open(page, language);
      await expect(listed(page, "refund-note")).toContainText(cutOff);
      await expect
        .poll(() => readyOrder(page))
        .toEqual([
          title,
          folderId("refund-note"),
          note,
          folderId("card-form"),
          folderId("mail-receipts"),
          folderId(longFolder),
        ]);
      await expect(block(page).locator(".wt-cleanup-note")).toHaveCount(1);

      // A folder that changed under the list leaves the note as well.
      await change(page, "card-form", { head: "b".repeat(40) });
      await button(page, remove(4)).click();
      await button(page, yes).click();
      await expect(listed(page, "card-form")).toContainText(changed);
      await expect
        .poll(() => readyOrder(page))
        .toEqual([title, folderId("card-form")]);
    });
  }

  test("has no note where only a cut-off removal can go", async ({ page }) => {
    await open(page, "en", (setup) => {
      setup.plan = setup.plan.filter(
        (item) => item.partly_removed || item.reason !== null,
      );
      setup.worktrees = setup.worktrees.filter((item) =>
        setup.plan.some((folder) => folder.worktree_id === item.id),
      );
    });
    await expect(listed(page, "refund-note")).toContainText(say.cutOff);
    expect(await readyOrder(page)).toEqual([
      say.ready,
      folderId("refund-note"),
    ]);
  });

  test("counts the folders while the core judges them", async ({ page }) => {
    await open(page, "en", (setup) => {
      setup.slow = true;
    });
    await expect(block(page)).toContainText("Checking the folders: 4 of 11");
    await expect(block(page).getByRole("checkbox")).toHaveCount(0);
    await page.evaluate(() => (window as unknown as Bridge).ADE_GO());
    await expect(block(page)).toContainText(say.summary);
    await expect(block(page)).not.toContainText("Checking the folders");
  });

  test("finishes one removal that was cut off, and nothing else", async ({
    page,
  }) => {
    await open(page, "en", (setup) => {
      setup.sizes = {};
    });
    await listed(page, "refund-note").getByRole("button").click();
    await expect(listed(page, "refund-note")).toHaveCount(0);
    expect(await requested(page, "worktree.remove")).toEqual([
      {
        worktree_id: folderId("refund-note"),
        cleanup: { branch: "feature/refund-note", head },
      },
    ]);
    // The core could not measure it, so the page names no size.
    await expect(block(page).locator(".wt-cleanup-outcome")).toHaveText(
      "Removed: 1.",
    );
  });

  test("leaves a folder unticked after it changed under the list", async ({
    page,
  }) => {
    await open(page, "en", (setup) => {
      setup.plan = setup.plan.slice(0, 2);
      setup.worktrees = setup.worktrees.slice(0, 2);
    });
    await expect(listed(page, "card-form").getByRole("checkbox")).toBeChecked();
    await change(page, "card-form", { head: "b".repeat(40) });
    await button(page, say.remove(1)).click();
    await button(page, say.yes).click();
    await expect(listed(page, "card-form")).toContainText(say.changed);
    await expect(block(page)).toContainText(say.kept);
    await expect(
      listed(page, "card-form").getByRole("checkbox"),
    ).not.toBeChecked();
    await expect(button(page, say.remove(0))).toBeDisabled();
    // Ticked again by the person, it goes with what the list shows now.
    await listed(page, "card-form").getByRole("checkbox").check();
    await button(page, say.remove(1)).click();
    await button(page, say.yes).click();
    await expect(listed(page, "card-form")).toHaveCount(0);
  });

  test("names no check of its own before there was one", async ({ page }) => {
    await open(page, "en");
    await expect(block(page)).toContainText(say.summary);
    await expect(block(page)).not.toContainText(lastCheck.en);
  });

  test("shows only the history and the pin where the cleanup is off", async ({
    page,
  }) => {
    await open(page, "en", (setup) => {
      setup.mode = "off";
    });
    await expect(block(page)).toContainText(say.off);
    await expect(block(page).locator("[data-group]")).toHaveCount(0);
    await expect(block(page).locator("button")).toHaveCount(0);
    await expect(block(page).getByText(say.history)).toBeVisible();
    await ownRow(page, "card-form")
      .getByRole("checkbox", { name: say.pin })
      .click();
    await expect(ownRow(page, "card-form")).toContainText(say.pinned);
    expect(await requested(page, "worktree.pin")).toEqual([
      { worktree_id: folderId("card-form"), pinned: true },
    ]);
  });

  // ADE-823. An update of a folder is not a new removal.
  test(
    "keeps the older removals through an update of a folder (ADE-823)",
    { tag: "@chromium" },
    async ({ page }) => {
      await open(page, "en", (setup) => {
        setup.log.push(
          past(5, "old-search", { kind: "owner" }, {}),
          past(6, "old-theme", { kind: "owner" }, {}),
        );
      });
      const history = block(page).locator(".wt-cleanup-history");
      const rows = history.getByRole("listitem");
      await history.getByText(say.history).click();
      await expect(rows).toHaveCount(5);
      await button(history, say.more).click();
      await expect(rows).toHaveCount(6);

      // A pin updates the folder; the list of folders stays the same.
      await ownRow(page, "card-form")
        .getByRole("checkbox", { name: say.pin })
        .click();
      await expect(ownRow(page, "card-form")).toContainText(say.pinned);
      // The answer to a new read of the history would be drawn by now.
      await page.waitForTimeout(300);
      await expect(rows).toHaveCount(6);

      // A new removal reads the first page again.
      await page.evaluate(
        (entry) => (window as unknown as Bridge).ADE_REMOVAL(entry),
        past(0, "mail-receipts", { kind: "automatic" }, {}),
      );
      await expect(rows).toHaveCount(5);
      await expect(rows.first()).toContainText("mail-receipts");
      await expect(button(history, say.more)).toBeVisible();
    },
  );

  test("is not there where the core has no cleanup", async ({ page }) => {
    await open(page, "en", (setup) => {
      setup.offered = false;
    });
    await expect(ownRow(page, "card-form")).toBeVisible();
    await expect(block(page)).toHaveCount(0);
    await expect(page.getByRole("checkbox", { name: say.pin })).toHaveCount(0);
    expect(await requested(page, "worktree.cleanup.plan")).toEqual([]);
  });

  test("starts nothing without a connection and reads the folders after it", async ({
    page,
  }) => {
    await open(page, "en");
    const remove = button(page, say.remove(4));
    await expect(remove).toBeEnabled();
    await page.evaluate(() => (window as unknown as Bridge).ADE_DROP());
    await expect(remove).toBeDisabled();
    await expect(
      listed(page, "refund-note").getByRole("button"),
    ).toBeDisabled();
    await expect(
      listed(page, "card-form").getByRole("checkbox"),
    ).toBeDisabled();
    await change(page, "card-form", {
      reason: "uncommitted",
      holds: "all",
      details: { modified: 0, untracked: 1 },
    });
    await page.evaluate(() => (window as unknown as Bridge).ADE_RETURN());
    await expect(listed(page, "card-form")).toContainText(say.newFile, {
      timeout: 15_000,
    });
    await expect(button(page, say.remove(3))).toBeEnabled();
    await onlyRemovableIsOffered(page);
  });
});

/** Local noon of a day in the past, and how each language writes it. */
const checkedAt = new Date(2026, 2, 5, 12, 40).toISOString();
const checkedText = { ru: "5 мар., 12:40", en: "Mar 5, 12:40" };

for (const width of [390, 1024, 1200, 1440])
  for (const language of ["ru", "en"] as const)
    test.describe(`After a check at ${String(width)}px in ${language}`, () => {
      test.use({
        viewport: { width, height: width === 390 ? 844 : 900 },
        isMobile: width === 390,
        hasTouch: width === 390,
      });

      test("the block names it and reads the folders again when one ends", async ({
        page,
      }, info) => {
        const pass: Worktrees_CleanupPass = {
          at: checkedAt,
          mode: "automatic",
          removed: 0,
          freed_bytes: 0,
          removable: 0,
          kept: { waiting: 1 },
        };
        await open(page, language, (setup) => {
          setup.lastPass = pass;
          setup.mode = "automatic";
        });
        const line = block(page).getByText(lastCheck[language]);
        await expect(line).toHaveText(
          `${lastCheck[language]}${checkedText[language]}`,
        );
        await block(page).evaluate((node) =>
          node.scrollIntoView({ block: "start" }),
        );
        await insideWindow(page, block(page));
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(
            `ade-547-last-check-${language}-${String(width)}.png`,
          ),
          animations: "disabled",
        });

        await expect(listed(page, "card-form")).toBeVisible();
        await page.evaluate(
          ([pass, gone]) =>
            (window as unknown as Bridge).ADE_PASS(
              { ...pass, at: new Date().toISOString(), removed: 1 },
              [gone],
            ),
          [pass, folderId("card-form")] as const,
        );
        await expect(listed(page, "card-form")).toHaveCount(0);
        await expect(line).not.toContainText(checkedText[language]);
        await expect(line).toContainText(/\d:\d\d/);
      });

      test("the open history takes what the core did by itself", async ({
        page,
      }, info) => {
        const say = {
          ru: {
            removed: "1,4 ГБ, автоматически",
            failed: "Удалить не получилось",
          },
          en: {
            removed: "1.4 GB, automatically",
            failed: "Could not be removed",
          },
        }[language];
        const removal = (entry: Worktrees_CleanupLogEntry) =>
          page.evaluate(
            (entry) => (window as unknown as Bridge).ADE_REMOVAL(entry),
            { ...entry, at: new Date().toISOString() },
          );
        await open(page, language, (setup) => {
          setup.mode = "automatic";
          setup.log = setup.log.slice(0, 2);
        });
        const history = block(page).locator(".wt-cleanup-history");
        const rows = history.getByRole("listitem");
        await history.getByText(words[language].history).click();
        await expect(rows).toHaveCount(2);

        await removal(
          past(
            5,
            "card-form",
            { kind: "automatic" },
            {
              task_ids: [taskId(1)],
              freed_bytes: 1_400_000_000,
            },
          ),
        );
        await expect(rows).toHaveCount(3);
        await expect(rows.first()).toContainText("card-form");
        await expect(rows.first()).toContainText(say.removed);
        await expect(ownRow(page, "card-form")).toHaveCount(0);
        await history.evaluate((node) =>
          node.scrollIntoView({ block: "start" }),
        );
        await insideWindow(page, history);
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(
            `ade-547-removed-by-itself-${language}-${String(width)}.png`,
          ),
          animations: "disabled",
        });

        // The folder stays, so only the end of the pass tells of this one.
        await removal(
          past(
            6,
            "mail-receipts",
            { kind: "automatic" },
            {
              outcome: "failed",
              code: "git_failed",
            },
          ),
        );
        await page.evaluate(
          (pass) => (window as unknown as Bridge).ADE_PASS(pass, []),
          {
            at: new Date().toISOString(),
            mode: "automatic",
            removed: 1,
            freed_bytes: 1_400_000_000,
            removable: 0,
            kept: { removal_failed: 1 },
          } satisfies Worktrees_CleanupPass,
        );
        await expect(rows).toHaveCount(4);
        await expect(rows.first()).toContainText("mail-receipts");
        await expect(rows.first()).toContainText(say.failed);
        await expect(ownRow(page, "mail-receipts")).toHaveCount(1);
      });
    });

const spare = (n: number) => `spare-${String(n).padStart(3, "0")}`;
/**
 * ADE-610: `count` folders stay, the fixture's own five among them. None is a
 * removal that was cut off, and the plan comes in pages of the core's size.
 */
function letStay(setup: ReturnType<typeof fixture>, count: number) {
  setup.page = 20;
  for (const folder of setup.plan)
    if (folder.worktree_id === folderId("wip-refund"))
      folder.partly_removed = false;
  for (let n = 1; n <= count - staying.length; n += 1) {
    const path = `/projects/.worktrees/${teamProject.key}/${spare(n)}`;
    const branch = `feature/${spare(n)}`;
    setup.worktrees.push({
      ...worktree("payment-date"),
      id: id(34, n),
      branch,
      path,
      canonical_path: path,
      task: spare(n),
    });
    setup.plan.push({
      ...judged("payment-date", "uncommitted", { modified: 1, untracked: 0 }),
      worktree_id: id(34, n),
      branch,
    });
  }
}

const notRemoved = { ru: "Не удалось убрать.", en: "Could not be removed." };
const stays = (page: Page) => group(page, "stays");
const stayRows = (page: Page) => stays(page).getByRole("listitem");
/** The heading's button, by the words and the number that are read out. */
const fold = (page: Page, language: Language, count: number) =>
  stays(page)
    .getByRole("heading", { level: 5 })
    .getByRole("button", {
      name: `${words[language].stays} ${String(count)}`,
      exact: true,
    });
const passed = (page: Page, gone: Folder[]) =>
  page.evaluate(
    ([pass, gone]) => (window as unknown as Bridge).ADE_PASS(pass, gone),
    [
      {
        at: new Date().toISOString(),
        mode: "automatic",
        removed: gone.length,
        freed_bytes: 0,
        removable: 0,
        kept: {},
      } satisfies Worktrees_CleanupPass,
      gone.map(folderId),
    ] as const,
  );

for (const width of [390, 1024, 1200, 1440])
  for (const language of ["ru", "en"] as const)
    test.describe(`Many folders that stay at ${String(width)}px in ${language}`, () => {
      test.use({
        viewport: { width, height: width === 390 ? 844 : 900 },
        isMobile: width === 390,
        hasTouch: width === 390,
      });
      const say = words[language];
      const press = (target: Locator) =>
        width === 390 ? target.tap() : target.click();
      const frame = async (page: Page, info: TestInfo, name: string) => {
        await stays(page).evaluate((node) =>
          node.scrollIntoView({ block: "start" }),
        );
        await insideWindow(page, block(page));
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(
            `ade-610-${name}-${language}-${String(width)}.png`,
          ),
          animations: "disabled",
        });
      };

      test("their list is folded and opens by key and by touch", async ({
        page,
      }, info) => {
        await open(page, language, (setup) => letStay(setup, 240));
        const heading = fold(page, language, 240);
        await expect(heading).toHaveAttribute("aria-expanded", "false");
        await expect(stays(page).locator("li")).toHaveCount(0);
        const box = await heading.boundingBox();
        expect(box?.height).toBeGreaterThanOrEqual(44);
        await frame(page, info, "folded");

        await heading.focus();
        await page.keyboard.press("Enter");
        await expect(heading).toHaveAttribute("aria-expanded", "true");
        await expect(stayRows(page)).toHaveCount(240);
        await expect(listed(page, "address-fields")).toContainText(
          say.reasons["address-fields"],
        );
        await expect(heading).toBeFocused();
        await page.keyboard.press("Space");
        await expect(heading).toHaveAttribute("aria-expanded", "false");
        await expect(stayRows(page)).toHaveCount(0);

        await press(heading);
        await expect(heading).toHaveAttribute("aria-expanded", "true");
        await expect(stayRows(page)).toHaveCount(240);
        await onlyRemovableIsOffered(page);
        await frame(page, info, "open");
        await press(heading);
        await expect(stayRows(page)).toHaveCount(0);
      });

      test("a folder that was not removed is seen above the fold", async ({
        page,
      }, info) => {
        await open(page, language, (setup) => letStay(setup, 240));
        await expect(fold(page, language, 240)).toBeVisible();
        await change(page, "mail-receipts", {
          reason: "uncommitted",
          holds: "all",
          details: { modified: 0, untracked: 1 },
        });
        await button(page, say.remove(4)).click();
        await button(page, say.yes).click();
        await expect(block(page)).toContainText(say.kept);

        const heading = fold(page, language, 241);
        await expect(heading).toHaveAttribute("aria-expanded", "false");
        await expect(stayRows(page)).toHaveCount(1);
        await expect(listed(page, "mail-receipts")).toBeVisible();
        await expect(listed(page, "mail-receipts").locator("p")).toHaveText([
          notRemoved[language],
          say.newFile,
        ]);
        await frame(page, info, "failed");

        await press(heading);
        await expect(stayRows(page)).toHaveCount(241);
        await expect(stayRows(page).first()).toHaveAttribute(
          "data-cleanup",
          folderId("mail-receipts"),
        );
      });
    });

test.describe("The folders that stay", () => {
  test.use({ viewport: { width: 1200, height: 900 } });

  test("are listed whole up to ten", async ({ page }) => {
    await open(page, "en", (setup) => letStay(setup, 10));
    await expect(stayRows(page)).toHaveCount(10);
    await expect(stays(page).getByRole("heading")).toHaveText(words.en.stays);
    await expect(stays(page).getByRole("button")).toHaveCount(0);
  });

  test("are folded from eleven on", async ({ page }) => {
    await open(page, "en", (setup) => letStay(setup, 11));
    const heading = fold(page, "en", 11);
    await expect(heading).toHaveAttribute("aria-expanded", "false");
    await expect(stayRows(page)).toHaveCount(0);
    await heading.click();
    await expect(stayRows(page)).toHaveCount(11);
  });

  test("keep the fold as the person left it when they are read again", async ({
    page,
  }) => {
    const say = words.en;
    await open(page, "en", (setup) => letStay(setup, 11));
    await fold(page, "en", 11).click();
    await expect(stayRows(page)).toHaveCount(11);

    const isOpen = async (count: number) => {
      const heading = fold(page, "en", count);
      await expect(heading).toHaveAttribute("aria-expanded", "true");
      await expect(stayRows(page)).toHaveCount(count);
    };
    // An event of one folder: the person pins it.
    await ownRow(page, longFolder)
      .getByRole("checkbox", { name: say.pin })
      .click();
    await isOpen(12);
    // The core's own pass.
    await passed(page, ["refund-note"]);
    await expect(listed(page, "refund-note")).toHaveCount(0);
    await isOpen(12);
    // The end of a cleanup.
    await button(page, say.remove(2)).click();
    await button(page, say.yes).click();
    await expect(block(page).locator(".wt-cleanup-outcome")).toContainText(
      "Removed: 2.",
    );
    await isOpen(12);
    // A new connection, after which Git is read again.
    await page.evaluate(() => (window as unknown as Bridge).ADE_DROP());
    await expect(listed(page, "old-copy").getByRole("checkbox")).toBeDisabled();
    await change(page, "old-copy", { reason: "submodules", holds: "all" });
    await page.evaluate(() => (window as unknown as Bridge).ADE_RETURN());
    await expect(fold(page, "en", 13)).toBeVisible({ timeout: 15_000 });
    await isOpen(13);

    // Folded by the person, it stays folded.
    await fold(page, "en", 13).click();
    await change(page, "try-sandbox", { reason: "submodules", holds: "all" });
    await passed(page, []);
    await expect(fold(page, "en", 14)).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await expect(stayRows(page)).toHaveCount(0);
  });

  test("are folded by a removal that failed, all but its folder", async ({
    page,
  }) => {
    const say = words.en;
    await open(page, "en", (setup) => letStay(setup, 10));
    await expect(stayRows(page)).toHaveCount(10);
    await change(page, "card-form", {
      reason: "uncommitted",
      holds: "all",
      details: { modified: 0, untracked: 1 },
    });
    await button(page, say.remove(4)).click();
    await button(page, say.yes).click();
    await expect(fold(page, "en", 11)).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await expect(stayRows(page)).toHaveCount(1);
    await expect(listed(page, "card-form")).toContainText(say.newFile);
  });

  test("show a removal that was cut off above the fold", async ({ page }) => {
    await open(page, "en", (setup) => {
      letStay(setup, 11);
      for (const folder of setup.plan)
        if (folder.worktree_id === folderId("wip-refund"))
          folder.partly_removed = true;
    });
    await expect(fold(page, "en", 11)).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await expect(stayRows(page)).toHaveCount(1);
    await expect(listed(page, "wip-refund")).toContainText(
      words.en.reasons["wip-refund"],
    );
  });
});

// ADE-918: the core may try a refused press again for a while.
for (const width of [390, 1440])
  test(
    `the pin shows the choice while it is saved, at ${String(width)}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "the badge and the line for saving meet at 390 and stand far apart at 1440",
      },
    },
    async ({ page }, info) => {
      const say = words.ru;
      await page.setViewportSize({ width, height: 900 });
      await open(page, "ru", (setup) => {
        setup.holdPin = true;
      });
      const own = ownRow(page, "card-form");
      const pin = own.getByRole("checkbox", { name: say.pin });
      const saving = own.getByText("Сохраняем…", { exact: true });
      const badge = own.getByText(say.pinned, { exact: true });
      const height = async () => (await own.boundingBox())!.height;
      for (const pinned of [true, false]) {
        const before = await height();
        await pin.click();
        await expect(saving).toBeVisible();
        await expect(pin).toBeChecked({ checked: pinned });
        // It says what was saved before, and at 390 it stands where the line for saving does.
        await expect(badge.filter({ visible: true })).toHaveCount(0);
        expect(await height()).toBe(before);
        await insideWindow(page, own);
        await shot(own, {
          path: info.outputPath(
            `ade-918-pin-${pinned ? "on" : "off"}-${String(width)}.png`,
          ),
          animations: "disabled",
        });
        await page.evaluate(() => (window as unknown as Bridge).ADE_GO());
        await expect(saving).toHaveCount(0);
        await expect(pin).toBeChecked({ checked: pinned });
        await expect(badge).toHaveCount(pinned ? 1 : 0);
      }
      expect(await requested(page, "worktree.pin")).toEqual(
        [true, false].map((pinned) => ({
          worktree_id: folderId("card-form"),
          pinned,
        })),
      );
    },
  );
