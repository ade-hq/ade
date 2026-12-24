// ADE-556: «Код» shows the commits in a folder that are not handed in yet,
// between what is not in Git and the task's changes. The shell and its IPC
// adapter are the built ones; the core is a bridge in the page.
import { expect, test, type Page } from "@playwright/test";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type {
  Common_Worktree,
  Common_WorktreeChange,
  Common_worktree_changes_result,
  Common_worktree_commits_result,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import { ago, epoch, teamId, teamProject } from "./support/control-core";

type Language = "ru" | "en";
type Changes = Common_worktree_changes_result;
type Commits = Common_worktree_commits_result;
type Refusal = { code: string; details: Record<string, unknown> };
/** Each folder's answers in turn; the last one is given again. */
type Answers<Look> = Record<string, (Look | Refusal)[]>;
type Group = "changes" | "commits";

const main = "01a254bc-f780-7050-8010-000000000001";
const cart = "01a254bc-f780-7050-8010-000000000002";
const long = "01a254bc-f780-7050-8010-000000000003";
const longFolder =
  "repeat_charge_after_the_bank_answered_late_and_the_receipt_was_already_sent";

const commit = (letter: string) => letter.repeat(40);

function worktree(id: string, task: string | null): Common_Worktree {
  const path = task
    ? `/projects/.worktrees/payments/${task}`
    : teamProject.path;
  return {
    id,
    project_id: teamId,
    path,
    canonical_path: path,
    location: task ? "sibling" : "main",
    origin: task ? "ade" : "discovered",
    task,
    branch: task ?? "main",
    head: commit("a"),
    base_commit: task ? commit("a") : null,
    state: "ready",
    locked: null,
    prunable: null,
    path_issue: null,
    holders: [],
    created_at: ago(600),
    updated_at: ago(600),
  };
}

function file(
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

const cartFile = file("modified", "src/cart.ts", {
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
});
const keyFile = file("added", ".env.local", { omitted: "key_name" });

const changes = (id: string, more: Partial<Changes> = {}): Changes => ({
  worktree_id: id,
  project_id: teamId,
  branch: "cart-fix",
  head: commit("a"),
  merging: false,
  read_at: new Date().toISOString(),
  files: [],
  total: 0,
  truncated: false,
  ...more,
});

const commits = (id: string, more: Partial<Commits> = {}): Commits => ({
  worktree_id: id,
  project_id: teamId,
  branch: "cart-fix",
  head: commit("a"),
  target: "main",
  base: commit("b"),
  since: "branch",
  includes_handed_in: false,
  commits: 3,
  read_at: new Date().toISOString(),
  files: [cartFile],
  total: 1,
  truncated: false,
  ...more,
});

const named = (path: string) => ({ files: [file("added", path)], total: 1 });

type Setup = FixtureBuild & {
  language: Language;
  welcome: typeof fixtureWelcome;
  project: typeof teamProject;
  worktrees: Common_Worktree[];
  answers: { changes: Answers<Changes>; commits: Answers<Commits> };
  /** The core does not know the operation. */
  older: boolean;
  /** The first request of this group waits for ADE_LATE. */
  hold: Group | null;
  epoch: string;
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let sub = 0;
  let down = false;
  const asked: string[] = [];
  let open = 0;
  let most = 0;
  let hold = setup.hold;
  let late: (() => void) | undefined;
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
    const read = (group: Group) => {
      const { worktree_id } = request.args as { worktree_id: string };
      asked.push(`${group} ${worktree_id}`);
      most = Math.max(most, ++open);
      const answers = setup.answers[group][worktree_id] ?? [];
      const next = answers.length > 1 ? answers.shift() : answers[0];
      const finish = () => {
        open--;
        if (!next) refuse("not_found");
        else if ("code" in next) refuse(next.code, next.details);
        else reply(next);
      };
      if (hold !== group) return finish();
      hold = null;
      late = finish;
    };
    const operation: string = op;
    switch (operation) {
      case "core.status":
        return reply({ ...status, limits: setup.welcome.limits });
      case "events.subscribe":
        return reply({
          sub: ++sub,
          cursor: { epoch: setup.epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: [setup.project],
            roles: [],
            terminals: [],
            operations: [],
            worktrees: setup.worktrees,
            accounts: [],
          },
        });
      case "events.unsubscribe":
        return reply({});
      case "terminal.list":
        return reply({ terminals: [] });
      case "worktree.list":
        return reply({ worktrees: setup.worktrees });
      case "account.list":
        return reply({ accounts: [] });
      case "role.list":
        return reply({ roles: [] });
      case "task.list":
        return reply({ tasks: [], next: null });
      case "mail.list":
        return reply({ messages: [], next: null });
      case "worktree.changes":
        return read("changes");
      case "worktree.commits":
        return read("commits");
      default:
        return refuse("unsupported");
    }
  }

  Object.assign(window, {
    isTauri: true,
    ADE_READS: () => ({ asked, most }),
    /** The next read of the group is slow: its answer waits for ADE_LATE. */
    ADE_HOLD: (group: Group) => {
      hold = group;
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
                  [
                    "agents",
                    "accounts",
                    "tasks",
                    "task_diff",
                    "worktree_changes",
                  ].includes(name) ||
                  (name === "worktree_commits" && !setup.older),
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
  answers: Setup["answers"],
  more: Partial<Pick<Setup, "older" | "hold">> = {},
) {
  const worktrees = [
    worktree(main, null),
    worktree(cart, "cart-fix"),
    worktree(long, longFolder),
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
    worktrees,
    answers,
    older: false,
    hold: null,
    epoch,
    ...more,
  });
  await page.goto(`/?project=${teamId}&tab=code`);
  const panel = page.locator(".project-panel-code");
  const first = panel.locator(".folder-changes");
  await expect(first).toBeVisible();
  return { first, second: panel.locator(".folder-commits") };
}

const call = (page: Page, name: string, value?: string) =>
  page.evaluate(
    ([name, value]) =>
      (Reflect.get(window, name!) as (value?: string) => void)(value),
    [name, value] as const,
  );

const reads = (page: Page) =>
  page.evaluate(() =>
    (
      Reflect.get(window, "ADE_READS") as () => {
        asked: string[];
        most: number;
      }
    )(),
  );

/** Two frames later the page has drawn, and asked for, whatever it was going to. */
const drawn = (page: Page) =>
  page.evaluate(async () => {
    for (let frame = 0; frame < 2; frame++)
      await new Promise((done) => requestAnimationFrame(done));
  });

async function choose(page: Page, folder: string) {
  await page
    .locator(".project-panel-code .tab-actions")
    .getByRole("combobox", { name: /^(Folder|Папка)$/ })
    .click();
  await page.getByRole("option", { name: folder }).click();
}

const words = {
  ru: {
    title: "Новые коммиты",
    refresh: "Обновить",
    notIn: (target: string) =>
      `Эти правки уже в Git, но в ${target} их ещё нет.`,
    afterHandIn: "Эти правки агент сделал после сдачи, в задаче их ещё нет.",
    withHandedIn:
      "Здесь видны и уже сданные правки: после сдачи в ветку вливали другую.",
    lastCommit: "Сравнить не с чем, поэтому показан только последний коммит.",
    allHandedIn: "Все коммиты сданы. Они в «Изменениях по задаче».",
    none: "Новых коммитов нет.",
    noFiles: "Вместе эти коммиты ничего не меняют.",
    noneYet: "Коммитов ещё нет.",
    detached:
      "Ветки сейчас нет. Если идёт rebase, видны только уже перенесённые коммиты.",
    facts: (commits: number, base: string | null) =>
      new RegExp(
        `^Коммитов: ${commits}\\s*${base ? `сравнение с ${base.repeat(10)}\\s*` : ""}прочитано в \\d\\d:\\d\\d$`,
      ),
    clean:
      "Несохранённых правок нет. Файлы, которые Git игнорирует, здесь не показаны.",
    cut: "Показано файлов: 1 из 200. Остальные смотрите в папке на компьютере.",
    unknown: "Показано файлов: 1. Их больше, точное число неизвестно.",
    refusals: [
      "За 10 секунд прочитать коммиты не удалось. Попробуйте ещё раз.",
      "Git занят другой работой в этом проекте. Обновите через минуту.",
      "Сейчас читаются другие изменения. Обновите через несколько секунд.",
      "Не удалось прочитать изменения. Обновите данные.",
    ],
  },
  en: {
    title: "New commits",
    refresh: "Refresh",
    notIn: (target: string) =>
      `These changes are in Git but not in ${target} yet.`,
    afterHandIn:
      "The agent made these changes after the hand-in, and the task does not have them yet.",
    withHandedIn:
      "Changes already handed in are shown too: another branch was merged in after the hand-in.",
    lastCommit:
      "There is nothing to compare with, so only the last commit is shown.",
    allHandedIn: "All commits are handed in. See “Task changes”.",
    none: "No new commits.",
    noFiles: "Together these commits change nothing.",
    noneYet: "No commits yet.",
    detached:
      "There is no branch right now. During a rebase only the commits already moved are shown.",
    facts: (commits: number, base: string | null) =>
      new RegExp(
        `^Commits: ${commits}\\s*${base ? `compared with ${base.repeat(10)}\\s*` : ""}read at \\d\\d:\\d\\d$`,
      ),
    clean: "No unsaved changes. Files that Git ignores are not shown here.",
    cut: "Files shown: 1 of 200. See the rest in the folder on the computer.",
    unknown: "Files shown: 1. There are more, and the exact number is unknown.",
  },
};

/** What the group says for each kind of answer, in the order of the answers. */
function states(say: (typeof words)["en"]): {
  name: string;
  look: Partial<Commits>;
  notes: string[];
  base: string | null;
  frame?: boolean;
}[] {
  const nothing = { commits: 0, files: [], total: 0 };
  return [
    {
      name: "clean",
      look: { files: [cartFile, keyFile], total: 2 },
      notes: [say.notIn("main")],
      base: "b",
      frame: true,
    },
    {
      name: "handed-in",
      look: { since: "handed_in", base: commit("c"), commits: 1 },
      notes: [say.afterHandIn],
      base: "c",
      frame: true,
    },
    {
      name: "nothing",
      look: { since: "handed_in", base: commit("a"), ...nothing },
      notes: [say.allHandedIn],
      base: "a",
      frame: true,
    },
    {
      name: "nothing on a branch",
      look: { base: commit("a"), ...nothing },
      notes: [say.none],
      base: "a",
    },
    {
      name: "target merged in after the hand-in",
      look: { includes_handed_in: true, commits: 4 },
      notes: [say.notIn("main"), say.withHandedIn],
      base: "b",
    },
    {
      name: "last commit",
      look: { since: "last_commit", commits: 1, total: 200, truncated: true },
      notes: [say.lastCommit, say.cut],
      base: "b",
    },
    {
      name: "first commit",
      look: {
        since: "last_commit",
        base: null,
        commits: 1,
        total: null,
        truncated: true,
      },
      notes: [say.lastCommit, say.unknown],
      base: null,
    },
    {
      name: "a change and its revert",
      look: { commits: 2, files: [], total: 0 },
      notes: [say.noFiles],
      base: "b",
    },
    {
      name: "a rebase",
      look: { branch: null },
      notes: [say.notIn("main"), say.detached],
      base: "b",
    },
    {
      name: "no commit yet",
      look: { head: null, base: null, since: null, ...nothing },
      notes: [say.noneYet],
      base: null,
    },
  ];
}

/** The page is as wide as the screen, and the group breaks no word of its own texts. */
async function expectFits(page: Page, width: number) {
  const wide = await page.evaluate(() => document.documentElement.scrollWidth);
  expect(wide).toBeLessThanOrEqual(width);
  const problem = await page
    .locator(".project-panel-code .folder-commits")
    .evaluate((node) => {
      if (node.scrollWidth > node.clientWidth + 1) return "wide";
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
  test.describe(`Folder commits at ${width}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });

    for (const language of ["en", "ru"] as const) {
      test(`shows what is not handed in in ${language}`, async ({
        page,
      }, info) => {
        const say = words[language];
        const all = states(say);
        const { first, second } = await open(page, language, {
          changes: {
            // The last state has another head, so the older group is read again.
            [main]: [changes(main), changes(main, { head: null })],
            [long]: [changes(long, { branch: longFolder })],
          },
          commits: {
            [main]: all.map(({ look }) => commits(main, look)),
            [long]: [commits(long, { target: `release/${longFolder}` })],
          },
        });
        const title = second.getByRole("heading", { level: 4 });
        const refresh = second.getByRole("button", { name: say.refresh });
        const notes = second.locator(".tc-view > p:not(.tc-facts)");
        for (const [at, state] of all.entries())
          await test.step(state.name, async () => {
            if (at) await refresh.click();
            await expect(notes).toHaveText(state.notes);
            await expect(second.locator(".tc-facts")).toHaveText(
              say.facts(state.look.commits ?? 3, state.base),
            );
            await expect(second.locator(".tc-file")).toHaveCount(
              (state.look.files ?? [cartFile]).length,
            );
            await expect(title).toHaveText(`${say.title} · payments`);
            await expectFits(page, width);
            if (!state.frame) return;
            await expect(first).toContainText(say.clean);
            // The panel of a wide window scrolls by itself.
            await second.evaluate((node) =>
              node.scrollIntoView({ block: "nearest", behavior: "instant" }),
            );
            await shot(page, {
              path: info.outputPath(
                `folder-commits-${state.name}-${language}-${width}.png`,
              ),
              animations: "disabled",
              fullPage: width === 390,
            });
          });

        await choose(page, longFolder);
        await expect(title).toHaveText(`${say.title} · ${longFolder}`);
        await expect(notes).toHaveText([say.notIn(`release/${longFolder}`)]);
        const wide = await page.evaluate(
          () => document.documentElement.scrollWidth,
        );
        expect(wide).toBeLessThanOrEqual(width);
      });
    }
  });
}

test(
  "stands between the two other groups and shows files as data",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { first, second } = await open(page, "en", {
      changes: { [main]: [changes(main)] },
      commits: { [main]: [commits(main, { files: [cartFile, keyFile] })] },
    });
    await expect(second.locator(".tc-file h5")).toHaveText([
      "Modified · src/cart.ts",
      "Added · .env.local",
    ]);
    const order = await page
      .locator(".project-panel-code section.tc")
      .evaluateAll((groups) => groups.map((group) => group.classList[0]));
    expect(order).toEqual(["folder-changes", "folder-commits", "task-changes"]);
    await expect(first.locator(".tc-file")).toHaveCount(0);
    const key = second.locator(".tc-file").nth(1);
    await expect(key.locator("p")).toHaveText(
      "Content hidden: files with this name may hold passwords or keys.",
    );
    await expect(key.locator(".tc-lines")).toHaveCount(0);
    // The text of a file is data, and its lines take no comments.
    await expect(second.locator(".tc-lines")).toContainText("<b>discount</b>");
    await expect(second.locator(".tc-lines b")).toHaveCount(0);
    await expect(second.locator(".tc-row button")).toHaveCount(0);
  },
);

test(
  "is asked for after the first answer, and alone by its own button",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { first, second } = await open(
      page,
      "en",
      {
        changes: { [main]: [changes(main)] },
        commits: { [main]: [commits(main)] },
      },
      { hold: "changes" },
    );
    await expect(first).toHaveAttribute("aria-busy", "true");
    await expect(second.getByRole("status")).toHaveText("Reading commits…");
    await drawn(page);
    expect((await reads(page)).asked).toEqual([`changes ${main}`]);
    await call(page, "ADE_LATE");
    await expect(second).toContainText("src/cart.ts");
    const both = [`changes ${main}`, `commits ${main}`];
    expect((await reads(page)).asked).toEqual(both);

    await second.getByRole("button", { name: "Refresh" }).click();
    await expect
      .poll(async () => (await reads(page)).asked)
      .toEqual([...both, `commits ${main}`]);

    await expect(second).not.toHaveAttribute("aria-busy", "true");

    // The first button while the commits are read: that read ends before.
    await call(page, "ADE_HOLD", "commits");
    await second.getByRole("button", { name: "Refresh" }).click();
    await expect(second).toHaveAttribute("aria-busy", "true");
    await first.getByRole("button", { name: "Refresh" }).click();
    await expect(first).toHaveAttribute("aria-busy", "true");
    await drawn(page);
    const waiting = [...both, `commits ${main}`, `commits ${main}`];
    expect((await reads(page)).asked).toEqual(waiting);
    await call(page, "ADE_LATE");
    await expect(second).not.toHaveAttribute("aria-busy", "true");
    await expect(first).not.toHaveAttribute("aria-busy", "true");
    expect(await reads(page)).toEqual({
      asked: [...waiting, ...both],
      most: 1,
    });
  },
);

test(
  "a commit between the two reads repeats the older one once",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { first, second } = await open(page, "en", {
      changes: {
        [main]: [
          changes(main, named("moved.txt")),
          // One more commit came meanwhile; the person can refresh for it.
          changes(main, { head: commit("e") }),
        ],
      },
      commits: { [main]: [commits(main, { head: commit("d") })] },
    });
    await expect(first).toContainText(`last commit ${"e".repeat(10)}`);
    await expect(first).not.toContainText("moved.txt");
    await expect(second).toContainText("src/cart.ts");
    await expect(first).not.toHaveAttribute("aria-busy", "true");
    await expect(second).not.toHaveAttribute("aria-busy", "true");
    await drawn(page);
    expect(await reads(page)).toEqual({
      asked: [`changes ${main}`, `commits ${main}`, `changes ${main}`],
      most: 1,
    });
  },
);

test(
  "a late answer about the folder before leaves the chosen one as it is",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { second } = await open(
      page,
      "en",
      {
        changes: { [main]: [changes(main)], [cart]: [changes(cart)] },
        commits: {
          [main]: [commits(main, named("late.txt"))],
          [cart]: [commits(cart, named("in-cart.txt"))],
        },
      },
      { hold: "commits" },
    );
    await expect
      .poll(async () => (await reads(page)).asked)
      .toEqual([`changes ${main}`, `commits ${main}`]);
    await choose(page, "cart-fix");
    await expect(second.locator(".tc-file h5")).toHaveText(
      "Added · in-cart.txt",
    );
    await expect(second.getByRole("heading", { level: 4 })).toHaveText(
      "New commits · cart-fix",
    );
    await expect(second).not.toHaveAttribute("aria-busy", "true");
    const before = await second.innerText();
    await call(page, "ADE_LATE");
    await drawn(page);
    expect(await second.innerText()).toBe(before);
    expect((await reads(page)).asked).toHaveLength(4);
  },
);

const refusal = (
  code: string,
  details: Record<string, unknown> = {},
): Refusal => ({ code, details });
const changed = refusal("conflict", { reason: "changed" });

test(
  "a reason for both groups stands once, any other hides nothing",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const rounds: { answers: Refusal[]; hides: boolean }[] = [
      ...["missing", "creating", "removing", "failed"].map((state) => ({
        answers: [refusal("conflict", { state })],
        hides: true,
      })),
      { answers: [refusal("permission_denied")], hides: true },
      { answers: [refusal("timeout", { what: "repo_queue" })], hides: false },
      { answers: [refusal("timeout", { what: "git" })], hides: false },
      { answers: [refusal("too_many_requests")], hides: false },
      // The core is asked once more by itself, then the person is told.
      { answers: [changed, changed], hides: false },
      { answers: [refusal("git_failed")], hides: false },
    ];
    const { first, second } = await open(page, "en", {
      changes: { [main]: rounds.flatMap(({ answers }) => answers) },
      commits: { [main]: [commits(main)] },
    });
    const asked: string[] = [];
    for (const [at, { answers, hides }] of rounds.entries()) {
      if (at) await first.getByRole("button", { name: "Refresh" }).click();
      asked.push(...answers.map(() => `changes ${main}`));
      if (!hides) asked.push(`commits ${main}`);
      await expect
        .poll(async () => (await reads(page)).asked, `round ${at}`)
        .toEqual(asked);
      await expect(first).not.toHaveAttribute("aria-busy", "true");
      await expect(first.getByRole("alert")).toHaveCount(1);
      if (hides) await expect(second).toHaveCount(0);
      else await expect(second).toContainText("src/cart.ts");
    }
    await call(page, "ADE_DROP");
    await expect(first.getByRole("alert")).toHaveText(
      "Disconnected. Reconnect to read changes.",
    );
    await expect(second).toHaveCount(0);
  },
);

test(
  "says why the commits were not read in ru",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const say = words.ru;
    const { first, second } = await open(page, "ru", {
      changes: {
        [main]: [changes(main), refusal("conflict", { state: "missing" })],
      },
      commits: {
        [main]: [
          refusal("timeout", { what: "git", after_ms: 10_000 }),
          refusal("timeout", { what: "repo_queue", after_ms: 5000 }),
          refusal("too_many_requests"),
          refusal("git_failed"),
          // The folder went away between the two reads.
          refusal("conflict", { state: "missing" }),
        ],
      },
    });
    for (const text of say.refusals) {
      await expect(second.getByRole("alert")).toHaveText(text);
      await expect(first).toContainText(say.clean);
      await second.getByRole("button", { name: say.refresh }).click();
    }
    await expect(first.getByRole("alert")).toHaveCount(1);
    await expect(first).not.toContainText(say.clean);
    await expect(second).toHaveCount(0);
  },
);

test(
  "an older core leaves the tab as it was",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { first, second } = await open(
      page,
      "en",
      {
        changes: { [main]: [changes(main, named("in-main.txt"))] },
        commits: {},
      },
      { older: true },
    );
    await expect(first).toContainText("in-main.txt");
    await expect(first).not.toHaveAttribute("aria-busy", "true");
    await drawn(page);
    await expect(second).toHaveCount(0);
    expect((await reads(page)).asked).toEqual([`changes ${main}`]);
  },
);
