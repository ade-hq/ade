// ADE-540: «Код» shows what an agent changed in a folder and Git does not
// have yet. The shell and its IPC adapter are the built ones; the core is a
// bridge in the page.
import { expect, test, type Page } from "@playwright/test";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type {
  Common_Terminal,
  Common_Worktree,
  Common_WorktreeChange,
  Common_worktree_changes_result,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  ago,
  epoch,
  roles,
  teamId,
  teamProject,
  terminals as sharedTerminals,
} from "./support/control-core";

type Language = "ru" | "en";
type Look = Common_worktree_changes_result;
type Answer = Look | { code: string; details: Record<string, unknown> };

const id = (group: number, n: number) =>
  `01a254bc-f780-70${String(group).padStart(2, "0")}-8010-${String(n).padStart(12, "0")}`;

const main = id(40, 1);
const receipts = id(40, 2);
const cart = id(40, 3);
const long = id(40, 4);
const gone = id(40, 5);
const agentTab = id(41, 1);
const mainTab = id(41, 2);
const shellTab = id(41, 3);

const longFolder =
  "repeat_charge_after_the_bank_answered_late_and_the_receipt_was_already_sent";

function worktree(
  worktreeId: string,
  task: string | null,
  branch: string,
): Common_Worktree {
  const path = task
    ? `/projects/.worktrees/payments/${task}`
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
    holders: [],
    created_at: ago(600),
    updated_at: ago(600),
  };
}

function terminal(
  terminalId: string,
  title: string,
  worktreeId: string | null,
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
    agent: { ...base.agent!, state: "running", state_since: ago(5) },
  };
}

function change(
  status: Common_WorktreeChange["status"],
  path: string,
  more: Partial<Common_WorktreeChange> = {},
): Common_WorktreeChange {
  return {
    status,
    old_path: status === "added" ? null : path,
    new_path: status === "deleted" ? null : path,
    binary: false,
    truncated: false,
    lines: [],
    omitted: null,
    count: null,
    ...more,
  };
}

const longPath = `src/${"checkout".repeat(20)}/payment.ts`;

const files: Common_WorktreeChange[] = [
  change("modified", "src/cart.ts", {
    lines: [
      { kind: "hunk", old_line: null, new_line: null, text: "@@ -12 +12 @@" },
      {
        kind: "delete",
        old_line: 12,
        new_line: null,
        text: "const total = sum(items);",
      },
      {
        kind: "add",
        old_line: null,
        new_line: 12,
        text: 'const total = sum(items) - "<b>discount</b>";',
      },
    ],
  }),
  change("renamed", "src/items.ts", { old_path: "src/list.ts" }),
  change("modified", "package-lock.json", {
    truncated: true,
    lines: [{ kind: "add", old_line: null, new_line: 1, text: "{" }],
  }),
  change("deleted", ".env.production", { omitted: "key_name" }),
  change("added", longPath, {
    lines: [
      {
        kind: "add",
        old_line: null,
        new_line: 1,
        text: `// ${"one long line ".repeat(30)}`,
      },
    ],
  }),
  change("added", "art/cover.png", { binary: true }),
  change("added", "node_modules/", { omitted: "folder", count: 14_210 }),
  change("added", "vendor/library/", { omitted: "repository" }),
  change("added", "shared/logo.svg", { omitted: "outside" }),
  change("added", "notes/locked.txt", { omitted: "unreadable" }),
];

function look(
  worktreeId: string,
  branch: string | null,
  more: Partial<Look> = {},
): Look {
  return {
    worktree_id: worktreeId,
    project_id: teamId,
    branch,
    head: "a".repeat(40),
    merging: false,
    read_at: new Date().toISOString(),
    files: [],
    total: 0,
    truncated: false,
    ...more,
  };
}

const one = (path: string): Partial<Look> => ({
  files: [change("added", path)],
  total: 1,
});

const task = {
  id: id(42, 1),
  project_id: teamId,
  key: "WEB-1",
  title: "Product list",
  state: "open",
  status: "working",
  step: "worker",
  kind: "implementation",
  // No commit yet: the comparison below says so, the folder is still read.
  branch: "receipts",
  head: null,
  holder: null,
  assignments: [],
  parent_id: null,
  stacked_on: null,
  report_id: null,
  worktree_id: receipts,
  review: null,
  outcome: null,
  ci: "none",
  created_at: ago(300),
  updated_at: ago(100),
  body: "",
  words: [],
  max_review_rounds: 3,
  created_by: { kind: "owner" },
  reviews: [],
  verifications: [],
  findings: [],
  same_maker: [],
  checks: [],
  merge: null,
  close: null,
  earlier_closes: [],
};

type Setup = FixtureBuild & {
  language: Language;
  welcome: typeof fixtureWelcome;
  project: typeof teamProject;
  roster: typeof roles;
  worktrees: Common_Worktree[];
  terminals: Common_Terminal[];
  tasks: (Omit<typeof task, "worktree_id"> & { worktree_id: string | null })[];
  /** Each folder's answers in turn; the last one is given again. */
  looks: Record<string, Answer[]>;
  /** The core is older and does not know the operation. */
  older: boolean;
  epoch: string;
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let sub = 0;
  let down = false;
  const reads: string[] = [];
  let hold = false;
  let late: (() => void) | undefined;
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

  function answer(request: Extract<ClientFrame, { t: "req" }>) {
    const { op, id } = request;
    const reply = (result: object) =>
      send({ t: "res", id, ev: 1, ok: true, result });
    const refuse = (code: string, details: object = {}) =>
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
          details,
        },
      });
    const operation: string = op;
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
            roles: setup.roster,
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
      case "account.list":
        return reply({ accounts: [] });
      case "role.list":
        return reply({ roles: setup.roster });
      case "task.list":
        return reply({ tasks: setup.tasks, next: null });
      case "task.get": {
        const { task_id } = (request.args as { task: { task_id: string } })
          .task;
        return reply({ task: setup.tasks.find((task) => task.id === task_id) });
      }
      case "mail.list":
        return reply({ messages: [], next: null });
      case "worktree.changes": {
        const { worktree_id } = request.args as { worktree_id: string };
        reads.push(worktree_id);
        const answers = setup.looks[worktree_id] ?? [];
        const next = answers.length > 1 ? answers.shift() : answers[0];
        if (!next) return refuse("not_found");
        const send = () =>
          "code" in next ? refuse(next.code, next.details) : reply(next);
        if (!hold) return send();
        hold = false;
        late = send;
        return;
      }
      default:
        return refuse("unsupported");
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_READS: reads,
    /** The next folder is read slowly: its answer waits for ADE_LATE. */
    ADE_HOLD: () => {
      hold = true;
    },
    ADE_LATE: () => late?.(),
    /** The connection ends, and the core stays out of reach. */
    ADE_DROP: () => {
      down = true;
      deliver(0xff, { reason: "closed" });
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
              features: frame.features.filter(
                (name) =>
                  ["agents", "accounts", "tasks", "task_diff"].includes(name) ||
                  (name === "worktree_changes" && !setup.older),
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
  looks: Record<string, Answer[]>,
  older = false,
  more: Partial<Pick<Setup, "tasks" | "worktrees" | "terminals">> = {},
) {
  const worktrees = [
    worktree(main, null, "main"),
    worktree(receipts, "a-receipts", "receipts"),
    worktree(cart, "cart-fix", "cart-fix"),
    worktree(long, longFolder, `feature/${longFolder}`),
    ...(more.worktrees ?? []),
  ];
  await addCoreBridge<Setup>(page, bridge, {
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
          sibling: worktrees.length - 1,
        },
      },
    },
    roster: roles.filter((role) => role.project_id === teamId),
    worktrees,
    terminals: [
      terminal(agentTab, "Developer 2", cart, 0),
      terminal(mainTab, "Lead", null, 1),
      ...(more.terminals ?? []),
    ],
    tasks: [task, ...(more.tasks ?? [])],
    looks,
    older,
    epoch,
  });
  await page.goto(`/?project=${teamId}&tab=code`);
  const group = page.locator(".project-panel-code .folder-changes");
  await expect(group).toBeVisible();
  return group;
}

const picker = (page: Page) =>
  page
    .locator(".project-panel-code .tab-actions")
    .getByRole("combobox", { name: /^(Folder|Папка)$/ });

const openTab = (page: Page, name: string) =>
  page.locator(".project-tabs").getByRole("tab", { name, exact: true }).click();

const reads = (page: Page) =>
  page.evaluate(() => Reflect.get(window, "ADE_READS") as string[]);

const words = {
  ru: {
    title: "Не сохранено в Git",
    refresh: "Обновить",
    note: (folder: string) =>
      `Эти правки есть только в папке «${folder}». Если её удалить, они пропадут.`,
    facts: /^Ветка main\s*последний коммит a{10}\s*прочитано в \d\d:\d\d$/,
    newFacts: /^Без ветки\s*последний коммит b{10}\s*прочитано в \d\d:\d\d$/,
    merging: "Идёт слияние веток",
    cut: /^Показано файлов: 9 из 14\s240\. Остальные смотрите в папке на компьютере\.$/,
    key: "Содержимое скрыто: в файлах с таким именем могут лежать пароли и ключи.",
    folder: /^Новая папка, файлов: 14\s210\. Список не показан\.$/,
    repository: "Отдельный Git-репозиторий. Его файлы здесь не показаны.",
    outside: "Файл лежит вне этой папки, содержимое не показано.",
    unreadable: "Файл не удалось прочитать.",
    binary: "Двоичный или очень большой файл, содержимое не показано.",
    cutFile: "Показана только часть изменений этого файла.",
    renamed: "Переименован · src/list.ts → src/items.ts",
    none: "Несохранённых правок нет. Файлы, которые Git игнорирует, здесь не показаны.",
    newCommit: `С прошлого просмотра последний коммит сменился: ${"b".repeat(10)}.`,
    offline: "Нет связи с ядром. Восстановите соединение.",
    older:
      "adehq на компьютере ещё не умеет показывать несохранённые правки. Обновите его.",
    many: "Новая папка, файлов очень много. Список не показан.",
    unknown: "Показано файлов: 1. Их больше, точное число неизвестно.",
    fresh: /^Ветка receipts\s*коммитов ещё нет\s*прочитано в \d\d:\d\d$/,
    refusals: [
      "Git занят другой работой в этом проекте. Обновите через минуту.",
      "За 10 секунд папку прочитать не удалось: она очень большая или диск занят. Попробуйте ещё раз.",
      "Сейчас читаются другие изменения. Обновите через несколько секунд.",
      "Папки больше нет на месте.",
      "Папка ещё создаётся.",
      "Папка сейчас удаляется.",
      "Папка создана или удалена не до конца. Подробности на вкладке «Worktree».",
      "Не удалось прочитать изменения. Обновите данные.",
    ],
  },
  en: {
    title: "Not saved in Git",
    refresh: "Refresh",
    note: (folder: string) =>
      `These changes exist only in the folder “${folder}”. If it is deleted, they are lost.`,
    facts: /^Branch main\s*last commit a{10}\s*read at \d\d:\d\d$/,
    newFacts: /^No branch\s*last commit b{10}\s*read at \d\d:\d\d$/,
    merging: "A merge is in progress",
    cut: /^Files shown: 9 of 14,240\. See the rest in the folder on the computer\.$/,
    key: "Content hidden: files with this name may hold passwords or keys.",
    folder: /^New folder, files: 14,210\. The list is not shown\.$/,
    repository: "A separate Git repository. Its files are not shown here.",
    outside: "The file is outside this folder, so its content is not shown.",
    unreadable: "The file could not be read.",
    binary: "A binary or very large file. Its content is not shown.",
    cutFile: "Only part of this file's changes is shown.",
    renamed: "Renamed · src/list.ts → src/items.ts",
    none: "No unsaved changes. Files that Git ignores are not shown here.",
    newCommit: `The last commit has changed since your last look: ${"b".repeat(10)}.`,
    offline: "Disconnected. Reconnect to read changes.",
    older: "adehq on the computer cannot show unsaved changes yet. Update it.",
    many: "New folder with a very large number of files. The list is not shown.",
    unknown: "Files shown: 1. There are more, and the exact number is unknown.",
    fresh: /^Branch receipts\s*no commits yet\s*read at \d\d:\d\d$/,
    refusals: [
      "Git is busy with other work in this project. Refresh in a minute.",
      "The folder could not be read in 10 seconds: it is very large or the disk is busy. Try again.",
      "Other changes are being read. Refresh in a few seconds.",
      "The folder is no longer there.",
      "The folder is still being created.",
      "The folder is being removed.",
      "The folder was not fully created or removed. See the “Worktree” tab.",
      "Could not read changes. Refresh to try again.",
    ],
  },
};

/**
 * The page is as wide as the screen. `innerWidth` cannot tell: on a phone
 * Chromium widens it together with the page.
 */
async function expectNarrow(page: Page, width: number) {
  const wide = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(wide).toBeLessThanOrEqual(width);
  const panel = await page
    .locator(".project-panel-code .tab-panel")
    .evaluate((node) => node.getBoundingClientRect().right);
  expect(panel).toBeLessThanOrEqual(width);
}

/** The group stays on the screen, shows whole names and breaks no word of its own texts. */
async function expectFits(page: Page, width: number) {
  await expectNarrow(page, width);
  const problem = await page
    .locator(".project-panel-code .folder-changes")
    .evaluate((node) => {
      if (node.scrollWidth > node.clientWidth + 1) return "wide";
      for (const name of node.querySelectorAll("h5"))
        if (name.scrollWidth > name.clientWidth + 1) return name.textContent;
      for (const element of node.querySelectorAll("button, p, h4")) {
        const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
        while (walker.nextNode()) {
          const text = walker.currentNode;
          for (const word of (text.textContent ?? "").matchAll(/\p{L}+/gu)) {
            const range = new Range();
            range.setStart(text, word.index);
            range.setEnd(text, word.index + word[0].length);
            if (range.getClientRects().length > 1) return word[0];
          }
        }
      }
      return null;
    });
  expect(problem).toBeNull();
}

for (const width of [390, 1024, 1200, 1440]) {
  test.describe(`Folder changes at ${width}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });

    for (const language of ["en", "ru"] as const) {
      test(`shows what is not in Git in ${language}`, async ({
        page,
      }, info) => {
        const say = words[language];
        const group = await open(page, language, {
          [main]: [
            look(main, "main", {
              files,
              total: 14_240,
              truncated: true,
              merging: true,
            }),
            look(main, null, { head: "b".repeat(40) }),
          ],
          [long]: [look(long, `feature/${longFolder}`, one("src/a.ts"))],
        });
        const capture = (name: string) =>
          shot(page, {
            path: info.outputPath(
              `folder-changes-${name}-${language}-${width}.png`,
            ),
            animations: "disabled",
            fullPage: width === 390,
          });
        const paragraph = (text: string | RegExp) =>
          group.locator("p").filter({ hasText: text });

        const title = group.getByRole("heading", { level: 4 });
        await expect(title).toHaveText(`${say.title} · payments`);
        await expect(paragraph(say.note("payments"))).toBeVisible();
        await expect(group.locator(".tc-facts")).toHaveText(say.facts);
        await expect(paragraph(say.merging)).toBeVisible();
        await expect(paragraph(say.cut)).toBeVisible();
        const row = (path: string) =>
          group.locator(".tc-file").filter({
            has: page.getByText(path, { exact: true }),
          });
        await expect(
          group.getByRole("heading", { name: say.renamed }),
        ).toBeVisible();
        for (const [path, text] of [
          [".env.production", say.key],
          ["node_modules/", say.folder],
          ["vendor/library/", say.repository],
          ["shared/logo.svg", say.outside],
          ["notes/locked.txt", say.unreadable],
          ["art/cover.png", say.binary],
          ["package-lock.json", say.cutFile],
        ] as const)
          await expect(row(path).locator("p")).toHaveText(text);
        await expect(row(".env.production").locator(".tc-lines")).toHaveCount(
          0,
        );
        // A new folder is not a file that was added.
        await expect(row("node_modules/").locator("h5")).toHaveText(
          "node_modules/",
        );
        // The text of a file is data, and its lines take no comments.
        await expect(row("src/cart.ts")).toContainText("<b>discount</b>");
        await expect(group.locator(".tc-lines b")).toHaveCount(0);
        await expect(group.locator(".tc-row button")).toHaveCount(0);
        await expectFits(page, width);
        await capture("list");

        await group.getByRole("button", { name: say.refresh }).click();
        await expect(paragraph(say.newCommit)).toBeVisible();
        await expect(paragraph(say.none)).toBeVisible();
        await expect(group.locator(".tc-facts")).toHaveText(say.newFacts);
        await expect(group.locator(".tc-file")).toHaveCount(0);
        await expect(title).toHaveText(`${say.title} · payments`);
        await expectFits(page, width);
        await capture("none");

        await picker(page).click();
        await page.getByRole("option", { name: longFolder }).click();
        await expect(paragraph(say.note(longFolder))).toBeVisible();
        await expect(row("src/a.ts")).toBeVisible();
        await expectNarrow(page, width);
        await capture("long-name");

        await page.evaluate(() => {
          (Reflect.get(window, "ADE_DROP") as () => void)();
        });
        await expect(group.getByRole("alert")).toHaveText(say.offline);
        await expect(title).toHaveText(`${say.title} · ${longFolder}`);
        await expect(group.locator(".tc-file")).toHaveCount(0);
        await expect(
          group.getByRole("button", { name: say.refresh }),
        ).toHaveCount(0);
        await capture("offline");
      });
    }
  });
}

test.describe("the folder", () => {
  const looks = () => ({
    [main]: [look(main, "main", one("in-main.txt"))],
    [receipts]: [look(receipts, "receipts", one("in-receipts.txt"))],
    [cart]: [look(cart, "cart-fix", one("in-cart.txt"))],
  });

  test.describe("by touch", () => {
    test.use({
      viewport: { width: 390, height: 844 },
      isMobile: true,
      hasTouch: true,
    });

    test("is chosen on a phone, where an agent works first", async ({
      page,
    }, info) => {
      const group = await open(page, "ru", looks());
      await expect(group).toContainText("in-main.txt");
      // No editor can be opened here, and the list is there all the same.
      await expect(
        page.locator(".project-panel-code .editor-action"),
      ).toHaveCount(0);
      await picker(page).tap();
      const options = page
        .locator(".project-panel-code .tab-actions")
        .getByRole("option");
      await expect(options.locator(".dropdown-option-label")).toHaveText([
        "Папка проекта",
        "cart-fix",
        "a-receipts",
        longFolder,
      ]);
      await expect(options.nth(1)).toContainText("Developer 2");
      await shot(page, {
        path: info.outputPath("folder-changes-picker-ru-390.png"),
        animations: "disabled",
      });
      await options.nth(1).tap();
      await expect(group).toContainText("in-cart.txt");
      await expect(group).toContainText(words.ru.note("cart-fix"));
      await expect(group).not.toContainText("in-main.txt");
      expect(await reads(page)).toEqual([main, cart]);
    });
  });

  test("follows a chosen task, to the main folder when it has none", async ({
    page,
  }) => {
    const group = await open(page, "en", looks(), false, {
      worktrees: [
        { ...worktree(gone, "gone-fix", "gone-fix"), state: "missing" },
      ],
      tasks: [
        { ...task, id: id(42, 2), key: "WEB-2", worktree_id: null },
        { ...task, id: id(42, 3), key: "WEB-3", worktree_id: gone },
      ],
    });
    await expect(group).toContainText("in-main.txt");
    const choose = async (key: string) => {
      const tasks = page.locator(".project-panel-code .task-changes");
      await tasks.getByRole("combobox").click();
      await tasks.getByRole("option", { name: key }).click();
    };
    for (const key of ["WEB-2", "WEB-3"]) {
      await choose("WEB-1");
      await expect(group).toContainText("in-receipts.txt");
      await expect(picker(page)).toContainText("a-receipts");
      await choose(key);
      await expect(group).toContainText("in-main.txt");
      await expect(picker(page)).toContainText("Project folder");
    }
  });

  test("follows a chosen agent, not a look at a plain shell", async ({
    page,
  }) => {
    const shell = terminal(shellTab, "Shell", null, 2);
    const group = await open(page, "en", looks(), false, {
      terminals: [{ ...shell, agent: undefined }],
    });
    await expect(group).toContainText("in-main.txt");
    await picker(page).click();
    await page.getByRole("option", { name: "a-receipts" }).click();
    await expect(group).toContainText("in-receipts.txt");

    const visit = async (terminalId: string) => {
      await openTab(page, "Terminals");
      const tab = page.locator(`[role="tab"][data-terminal="${terminalId}"]`);
      await tab.click();
      await expect(tab).toHaveAttribute("aria-selected", "true");
      await openTab(page, "Code");
    };
    await visit(shellTab);
    await expect(picker(page)).toContainText("a-receipts");
    await expect(group).toContainText("in-receipts.txt");
    await visit(mainTab);
    await expect(group).toContainText("in-main.txt");
    await visit(agentTab);
    await expect(group).toContainText("in-cart.txt");
    await expect(picker(page)).toContainText("cart-fix");
  });
});

test("a late answer about the folder before leaves the chosen one as it is", async ({
  page,
}) => {
  const group = await open(page, "en", {
    [main]: [
      look(main, "main", one("in-main.txt")),
      look(main, "main", one("late.txt")),
    ],
    [cart]: [look(cart, "cart-fix", one("in-cart.txt"))],
  });
  await expect(group).toContainText("in-main.txt");
  await page.evaluate(() => (Reflect.get(window, "ADE_HOLD") as () => void)());
  await group.getByRole("button", { name: "Refresh" }).click();
  await expect(group).toHaveAttribute("aria-busy", "true");
  await expect(group).toContainText("in-main.txt");

  await picker(page).click();
  await page.getByRole("option", { name: "cart-fix" }).click();
  await expect(group.locator(".tc-file h5")).toHaveText("Added · in-cart.txt");
  await expect(group.getByRole("heading", { level: 4 })).toHaveText(
    "Not saved in Git · cart-fix",
  );
  await expect(group.locator(".tc-facts")).toContainText("Branch cart-fix");
  await expect(group).not.toHaveAttribute("aria-busy", "true");
  const before = await group.innerText();
  // Two frames later the page has drawn whatever the answer changed.
  await page.evaluate(async () => {
    (Reflect.get(window, "ADE_LATE") as () => void)();
    for (let frame = 0; frame < 2; frame++)
      await new Promise((drawn) => requestAnimationFrame(drawn));
  });
  expect(await group.innerText()).toBe(before);
  expect(await reads(page)).toEqual([main, main, cart]);
});

test("the same folder is read again on the way back to Code", async ({
  page,
}) => {
  const group = await open(page, "en", {
    [main]: [
      look(main, "main", one("before.txt")),
      look(main, "main", one("after.txt")),
    ],
  });
  await expect(group).toContainText("before.txt");
  await openTab(page, "Terminals");
  await expect(group).toBeHidden();
  await openTab(page, "Code");
  await expect(group).toContainText("after.txt");
  await expect(group).not.toContainText("before.txt");
  expect(await reads(page)).toEqual([main, main]);
});

test("a commit during the read is met with one more read, not two", async ({
  page,
}) => {
  const changed = { code: "conflict", details: { reason: "changed" } };
  const group = await open(page, "en", {
    [main]: [
      changed,
      look(main, "main", one("after-one.txt")),
      changed,
      changed,
      look(main, "main", one("after-two.txt")),
    ],
  });
  await expect(group).toContainText("after-one.txt");
  await expect(group.getByRole("alert")).toHaveCount(0);
  expect(await reads(page)).toHaveLength(2);
  const refresh = group.getByRole("button", { name: "Refresh" });
  await refresh.click();
  await expect(group.getByRole("alert")).toHaveText(
    "The commit or branch in the folder changed while we were reading. Refresh.",
  );
  await expect(group).not.toContainText("after-one.txt");
  expect(await reads(page)).toHaveLength(4);
  await refresh.click();
  await expect(group).toContainText("after-two.txt");
  await expect(group.getByRole("alert")).toHaveCount(0);
});

for (const language of ["en", "ru"] as const) {
  test(`says why a folder was not read in ${language}`, async ({ page }) => {
    const say = words[language];
    const state = (name: string) => ({
      code: "conflict",
      details: { state: name },
    });
    const group = await open(page, language, {
      [main]: [
        { code: "timeout", details: { what: "repo_queue", after_ms: 5000 } },
        { code: "timeout", details: { what: "git", after_ms: 10_000 } },
        { code: "too_many_requests", details: {} },
        state("missing"),
        state("creating"),
        state("removing"),
        state("failed"),
        { code: "git_failed", details: {} },
        look(main, "receipts", {
          head: null,
          files: [
            change("added", "src/first.ts"),
            change("added", "cache/", { omitted: "folder" }),
          ],
          total: null,
          truncated: true,
        }),
      ],
    });
    const refresh = group.getByRole("button", { name: say.refresh });
    for (const text of say.refusals) {
      await expect(group.getByRole("alert")).toHaveText(text);
      await refresh.click();
    }
    // Before the first commit, with a folder too big to count.
    await expect(group.getByRole("alert")).toHaveCount(0);
    await expect(group.locator(".tc-facts")).toHaveText(say.fresh);
    await expect(group).toContainText(say.many);
    await expect(group).toContainText(say.unknown);
  });

  test(`says that an older core cannot read folders in ${language}`, async ({
    page,
  }) => {
    const say = words[language];
    const group = await open(page, language, {}, true);
    await expect(group.getByRole("alert")).toHaveText(say.older);
    await expect(group.getByRole("button")).toHaveCount(0);
    expect(await reads(page)).toEqual([]);
  });
}
