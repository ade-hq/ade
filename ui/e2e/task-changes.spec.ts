import { expect, test, type Page } from "@playwright/test";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type {
  Common_TaskEvent,
  Common_TaskSummary,
  Common_Worktree,
} from "../src/ipc/wire.generated";
import type { TaskDiff } from "../src/overview/task-changes";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  ago,
  epoch,
  leadRole,
  roles,
  teamId,
  teamProject,
  workerRole,
} from "./support/control-core";

const taskId = "01a254bc-f780-7008-8008-000000000011";
const assignment = "01a254bc-f780-7008-8008-000000000012";
const diff: TaskDiff = {
  task_id: taskId,
  project_id: teamId,
  base: "a".repeat(40),
  head: "b".repeat(40),
  truncated: false,
  files: [
    {
      status: "renamed",
      old_path: "src/list.ts",
      new_path: "src/items.ts",
      binary: false,
      truncated: false,
      lines: [
        { kind: "hunk", old_line: null, new_line: null, text: "@@ -7 +7 @@" },
        { kind: "delete", old_line: 7, new_line: null, text: "return [];" },
        {
          kind: "add",
          old_line: null,
          new_line: 7,
          text: 'return ["<b>item</b>"];',
        },
      ],
    },
    {
      status: "added",
      old_path: null,
      new_path: "icons/list.png",
      binary: true,
      truncated: false,
      lines: [],
    },
    {
      status: "deleted",
      old_path: "docs/" + "catalog".repeat(24) + ".md",
      new_path: null,
      binary: false,
      truncated: true,
      lines: [
        { kind: "delete", old_line: 1, new_line: null, text: "Old list" },
      ],
    },
  ],
};

type Setup = FixtureBuild & {
  language: string;
  welcome: typeof fixtureWelcome;
  project: typeof teamProject;
  roster: typeof roles;
  diff: TaskDiff;
  assignment: string;
  role: string;
  epoch: string;
  /** For the task whose agent goes on after its hand-in; else it has no folder. */
  folders?: {
    worktrees: Common_Worktree[];
    /** The task's own. */
    own: string;
    /** What the core offers about them. */
    features: string[];
  };
};

/** What changes of the task, and the journal row that the core writes for it. */
type TaskChange = Partial<Common_TaskSummary>;
type TaskStep = Common_TaskEvent["kind"] | null;

// Drive the built shell and its production IPC adapter. Negotiate the feature
// only if the client actually asks for it. Refuse the first guarded send.
function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let sub = 0;
  let ev = 1;
  let refused = false;
  const { task_id, project_id, base, head } = setup.diff;
  const worktrees = setup.folders?.worktrees ?? [];
  // The last commit of the task's branch, and the last one the core has told of.
  let tip = head;
  let told = head;
  // The next merge.check waits for ADE_LATE.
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
  const holder = { kind: "role", role_id: setup.role };
  const task = {
    id: task_id,
    project_id,
    key: "WEB-1",
    title: setup.language === "ru" ? "Список товаров" : "Product list",
    state: "open",
    status: "working",
    step: "worker",
    kind: "implementation",
    branch: "feature/items",
    head,
    holder: { holder, assignment_id: setup.assignment, purpose: "work" },
    assignments: [
      {
        id: setup.assignment,
        task_id,
        purpose: "work",
        holder,
        parent_id: null,
        state: "open",
        end: null,
        worker_ended: null,
        generations: [],
      },
    ],
    parent_id: null,
    stacked_on: null,
    report_id: null,
    worktree_id: setup.folders?.own ?? null,
    review: null,
    outcome: null,
    ci: "none",
    created_at: core.started_at,
    updated_at: core.started_at,
    body: "",
    words: [],
    reviews: [],
    verifications: [],
    findings: [],
    same_maker: [],
    checks: [],
    merge: null,
    close: null,
    earlier_closes: [],
  };
  const send = (frame: object) => {
    const payload = new TextEncoder().encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  /** One event, once for each subscription, as the core sends it. */
  const tell = (kind: TaskStep, data: Common_TaskEvent["data"] = {}) => {
    ev++;
    const event = kind && {
      n: ev,
      task_id,
      project_id,
      kind,
      by: { kind: "core" },
      at: core.started_at,
      data,
    };
    for (let to = 1; to <= sub; to++)
      send({
        t: "evt",
        sub: to,
        ev,
        name: "task.updated",
        data: { task, event },
      });
  };
  function readFolder(worktree_id: string, commits: boolean) {
    const own = worktree_id === setup.folders?.own;
    const look = {
      worktree_id,
      project_id,
      branch: own ? task.branch : "main",
      head: own ? tip : base,
      read_at: new Date().toISOString(),
      files: [] as object[],
      total: 0,
      truncated: false,
    };
    if (!commits) return { ...look, merging: false };
    const later = own && tip !== task.head;
    const file = {
      status: "modified",
      old_path: "src/items.ts",
      new_path: "src/items.ts",
      binary: false,
      truncated: false,
      lines: [
        { kind: "hunk", old_line: null, new_line: null, text: "@@ -7 +7 @@" },
        { kind: "delete", old_line: 7, new_line: null, text: "return items;" },
        {
          kind: "add",
          old_line: null,
          new_line: 7,
          text: "return items.filter(inStock);",
        },
      ],
      omitted: null,
      count: null,
    };
    return {
      ...look,
      target: "main",
      base: own ? task.head : base,
      since: own ? "handed_in" : "branch",
      includes_handed_in: false,
      commits: later ? 1 : 0,
      files: later ? [file] : [],
      total: later ? 1 : 0,
    };
  }
  function answer(request: Extract<ClientFrame, { t: "req" }>) {
    const { op, id, args } = request;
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
            terminals: [],
            operations: [],
            worktrees,
            accounts: [],
          },
        });
      case "events.unsubscribe":
        return reply({});
      case "terminal.list":
        return reply({ terminals: [] });
      case "worktree.list":
        return reply({ worktrees });
      case "worktree.changes":
      case "worktree.commits": {
        const { worktree_id } = args as { worktree_id: string };
        return reply(readFolder(worktree_id, operation === "worktree.commits"));
      }
      case "account.list":
        return reply({ accounts: [] });
      case "role.list":
        return reply({ roles: setup.roster });
      case "task.list":
        return reply({ tasks: [task], next: null });
      case "mail.list":
        return reply({ messages: [], next: null });
      case "task.get":
        return reply({ task });
      case "merge.check":
        // A commit that the core first sees here is told before the answer.
        if (tip !== task.head && tip !== told) {
          told = tip;
          tell("head_changed", { head: tip });
        }
        if (hold) {
          hold = false;
          late = () => answer(request);
          return;
        }
        return reply({
          check: {
            project_id,
            integration_head: task.head,
            members: [
              {
                task_id,
                subject: { kind: "commit", base, head: task.head },
                items: [
                  tip === task.head
                    ? { name: "head_is_tip", state: "pass" }
                    : {
                        name: "head_is_tip",
                        state: "fail",
                        reason: "moved",
                        evidence: { commits: [tip] },
                      },
                ],
              },
            ],
          },
        });
      case "task.diff":
        return reply({ ...setup.diff, head: task.head });
      case "mail.send": {
        if (
          !request.op_id ||
          !args ||
          typeof args !== "object" ||
          !("expected_task" in args) ||
          !("task_id" in args) ||
          args.task_id !== task_id
        )
          return refuse("invalid_argument");
        if (!refused) {
          refused = true;
          return refuse("permission_denied");
        }
        return reply({ message: { ...args, delivery: { state: "queued" } } });
      }
      default:
        return refuse("unsupported");
    }
  }
  Object.assign(window, {
    isTauri: true,
    /** The agent commits; the core has not looked at the branch yet. */
    ADE_COMMIT: (commit: string) => {
      tip = commit;
    },
    ADE_HOLD: () => {
      hold = true;
    },
    ADE_HELD: () => !!late,
    ADE_LATE: () => late?.(),
    ADE_TASK: (change: TaskChange, step: TaskStep) => {
      Object.assign(task, change);
      if (step === "head_changed") told = tip;
      tell(step);
    },
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(
        command: string,
        args: Uint8Array | { channel: { id: number } },
      ) {
        if (command === "desktop_build") return setup.desktop;
        if (command === "list_repositories") return [];
        if (command === "core_open" && "channel" in args) {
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
                  setup.folders?.features.includes(name),
              ),
            });
          if (frame.t === "req") answer(frame);
        }
        return null;
      },
    },
  });
}

async function open(page: Page, language: string, fromProjects = false) {
  await addCoreBridge<Setup>(page, bridge, {
    language,
    welcome: fixtureWelcome,
    project: teamProject,
    roster: roles.filter((role) => role.project_id === teamId),
    diff,
    assignment,
    role: workerRole,
    epoch,
  });
  if (fromProjects) {
    await page.goto("/");
    await page
      .locator("nav.rail .project-list")
      .getByRole("link", { name: teamProject.name, exact: true })
      .click();
    await page.getByRole("tab", { name: "Code", exact: true }).click();
  } else {
    await page.goto(`/?project=${teamId}&tab=code`);
  }
  const panel = page.locator(".project-panel-code .task-changes");
  const picker = panel.getByRole("combobox");
  await expect(picker).toBeVisible();
  await picker.press("End");
  await picker.press("Enter");
  await expect(panel.locator(".tc-revision")).toContainText(diff.head);
  return panel;
}

for (const width of [390, 1024, 1200, 1440]) {
  test.describe(`Task changes at ${width}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });

    for (const language of ["en", "ru"]) {
      test(`shows changes in ${language}`, async ({ page }, info) => {
        const panel = await open(page, language);
        if (width >= 1024)
          await expect(page.locator("nav.rail .project-list")).toBeVisible();
        if (width >= 1200)
          await expect(page.locator(".workspace > .sections")).toBeVisible();
        const ru = language === "ru";
        await expect(panel.getByRole("heading", { level: 4 })).toHaveText(
          ru ? "Изменения по задаче" : "Task changes",
        );
        await expect(panel.locator(".tc-revision")).toContainText(diff.base);
        await expect(panel).toContainText("src/list.ts → src/items.ts");
        await expect(panel).toContainText(ru ? "Двоичный файл" : "Binary file");
        await expect(panel).toContainText(
          ru ? "Показана только часть" : "Only part",
        );
        await expect(panel.locator(".tc-lines b")).toHaveCount(0);
        await expect(panel).toContainText("<b>item</b>");
        const old = panel.getByRole("button", {
          name: ru ? /База 7/ : /Base 7/,
        });
        const added = panel.getByRole("button", {
          name: ru ? /Вершина 7/ : /Head 7/,
        });
        await expect(old).toBeVisible();
        await expect(added).toBeVisible();
        await expect(panel.locator(".tc-row button")).toHaveCount(3);
        await shot(page, {
          path: info.outputPath(`task-changes-${language}-${width}.png`),
          animations: "disabled",
          fullPage: width === 390,
        });
        if (width === 390) await added.tap();
        else await added.press("Enter");
        await expect(panel.getByRole("textbox")).toBeFocused();
        await expect(panel.locator(".tc-comment")).toContainText(
          "src/items.ts:7",
        );
        const anchor = panel.locator(".tc-comment-anchor");
        const recipient = anchor.locator(".tc-comment-recipient bdi");
        const location = anchor.locator(".tc-comment-location");
        await expect(recipient).toHaveText("Разработчик 2");
        await expect(location).toHaveText(
          ru ? "Вершина src/items.ts:7" : "Head src/items.ts:7",
        );
        await expect(recipient).toBeInViewport({ ratio: 1 });
        await expect(location.locator("code")).toBeInViewport({ ratio: 1 });
        const uncovered = await anchor.evaluate((node) =>
          [
            ...node.querySelectorAll(
              ".tc-comment-recipient, .tc-comment-location",
            ),
          ].every((element) => {
            const { left, top, width, height } =
              element.getBoundingClientRect();
            return element.contains(
              document.elementFromPoint(left + width / 2, top + height / 2),
            );
          }),
        );
        expect(uncovered).toBe(true);
        const revision = panel.locator(".tc-revision");
        const revisionLink = panel.locator(".tc-comment-revision a");
        await expect(revisionLink).toHaveAttribute(
          "href",
          `#${await revision.getAttribute("id")}`,
        );
        await expect(revisionLink).toHaveAttribute(
          "title",
          `${diff.base} → ${diff.head}`,
        );
        const broken = await panel.evaluate((node) => {
          for (const control of node.querySelectorAll("button, p, label, h4")) {
            const walker = document.createTreeWalker(
              control,
              NodeFilter.SHOW_TEXT,
            );
            while (walker.nextNode()) {
              const text = walker.currentNode;
              const words = (text.textContent ?? "").matchAll(/\p{L}+/gu);
              for (const word of words) {
                const range = new Range();
                range.setStart(text, word.index);
                range.setEnd(text, word.index + word[0].length);
                if (range.getClientRects().length > 1) return word[0];
              }
            }
          }
          return null;
        });
        expect(broken).toBeNull();
        const fits = await panel.evaluate((node) => {
          const rect = node.getBoundingClientRect();
          return (
            rect.left >= 0 &&
            rect.right <= innerWidth + 1 &&
            node.scrollWidth <= node.clientWidth + 1 &&
            document.documentElement.scrollWidth <= innerWidth + 1
          );
        });
        expect(fits).toBe(true);
        if (width === 390)
          await shot(page, {
            path: info.outputPath(`task-comment-${language}-390-viewport.png`),
            animations: "disabled",
            fullPage: false,
          });
        await shot(page, {
          path: info.outputPath(`task-comment-${language}-${width}.png`),
          animations: "disabled",
          fullPage: width === 390,
        });
      });
    }

    if (width === 390 || width === 1200) {
      test("activates the revision link in place without changing history", async ({
        page,
      }) => {
        const panel = await open(page, "en", true);
        await panel.getByRole("button", { name: /Head 7/ }).press("Enter");
        const revisionLink = panel.locator(".tc-comment-revision a");
        const revision = panel.locator(".tc-revision");
        const historyEntry = () =>
          page.evaluate(() => {
            const state: unknown = history.state;
            return { url: location.href, length: history.length, state };
          });
        const before = await historyEntry();
        expect(before.state).toEqual({ adeOpenedProject: true });
        for (const activate of [
          () => (width === 390 ? revisionLink.tap() : revisionLink.click()),
          () => revisionLink.press("Enter"),
        ]) {
          await activate();
          await expect(revision).toBeFocused();
          await expect(revision).toBeInViewport({ ratio: 1 });
          expect(await historyEntry()).toEqual(before);
        }
      });
    }
  });
}

test("a denied line send keeps the original side, draft and keyboard focus target", async ({
  page,
}) => {
  const panel = await open(page, "en");
  const old = panel.getByRole("button", { name: /Base 7/ });
  await old.press("Enter");
  const field = panel.getByRole("textbox");
  await expect(field).toBeFocused();
  await expect(panel.locator(".tc-comment")).toContainText("src/list.ts:7");
  await field.fill("Check this return value");
  await field.press("Control+Enter");
  await expect(panel.getByRole("status")).toContainText("does not allow");
  await expect(field).toHaveValue("Check this return value");
  await panel.getByRole("button", { name: "Send comment" }).click();
  await expect(panel.getByRole("status")).toContainText("queued");
  await expect(field).toHaveCount(0);
  await expect(old).toBeFocused();
});

const mainFolder = "01a254bc-f780-7050-8010-000000000001";
const taskFolder = "01a254bc-f780-7050-8010-000000000002";

function worktree(id: string, name: string | null): Common_Worktree {
  const path = name
    ? `/projects/.worktrees/payments/${name}`
    : teamProject.path;
  return {
    id,
    project_id: teamId,
    path,
    canonical_path: path,
    location: name ? "sibling" : "main",
    origin: name ? "ade" : "discovered",
    task: name,
    branch: name ? "feature/items" : "main",
    head: name ? diff.head : diff.base,
    base_commit: name ? diff.base : null,
    state: "ready",
    locked: null,
    prunable: null,
    path_issue: null,
    holders: [],
    created_at: ago(600),
    updated_at: ago(600),
  };
}

const after = {
  en: {
    wentOn:
      "The agent is still working after the hand-in. New changes will appear here when it hands in the task again; until then they are in “New commits”.",
    stale: "The task or comparison changed. Refresh before continuing.",
    commits: "New commits · items",
    refresh: "Refresh",
    folder: "Folder",
    projectFolder: "Project folder",
  },
  ru: {
    wentOn:
      "Агент продолжает работу после сдачи. Новые правки появятся здесь, когда он сдаст задачу снова, а пока они в «Новых коммитах».",
    stale: "Задача или сравнение изменились. Обновите данные.",
    commits: "Новые коммиты · items",
    refresh: "Обновить",
    folder: "Папка",
    projectFolder: "Папка проекта",
  },
};

/** The task was handed in once and is with the agent again. */
async function openHandedIn(
  page: Page,
  language: "en" | "ru",
  features = ["worktree_changes", "worktree_commits"],
) {
  const worktrees = [worktree(mainFolder, null), worktree(taskFolder, "items")];
  await addCoreBridge<Setup>(page, bridge, {
    language,
    welcome: fixtureWelcome,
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
    diff,
    assignment,
    role: workerRole,
    epoch,
    folders: { worktrees, own: taskFolder, features },
  });
  await page.goto(`/?project=${teamId}&tab=code`);
  const tab = page.locator(".project-panel-code");
  const panel = tab.locator(".task-changes");
  const picker = panel.getByRole("combobox");
  await expect(picker).toBeVisible();
  await picker.press("End");
  await picker.press("Enter");
  await expect(panel.locator(".tc-revision")).toContainText(diff.head);
  const say = after[language];
  return {
    tab,
    panel,
    commits: tab.locator(".folder-commits"),
    refresh: panel.getByRole("button", { name: say.refresh }),
    say,
  };
}

const commitNow = (page: Page, commit: string) =>
  page.evaluate(
    (commit) =>
      (Reflect.get(window, "ADE_COMMIT") as (commit: string) => void)(commit),
    commit,
  );

const changeTask = (page: Page, change: TaskChange, step: TaskStep) =>
  page.evaluate(
    ([change, step]) =>
      (
        Reflect.get(window, "ADE_TASK") as (
          change: TaskChange,
          step: TaskStep,
        ) => void
      )(change, step),
    [change, step] as const,
  );

const withLead: TaskChange = {
  step: "lead",
  holder: {
    holder: { kind: "role", role_id: leadRole },
    assignment_id: "01a254bc-f780-7008-8008-000000000013",
    purpose: "lead",
  },
};

for (const [width, language] of [
  [390, "ru"],
  [1024, "ru"],
  [1200, "ru"],
  [1440, "ru"],
  [390, "en"],
] as const) {
  test.describe(`After a hand-in at ${width}px`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      isMobile: width === 390,
      hasTouch: width === 390,
    });

    test(`says that the agent goes on until it hands in again in ${language}`, async ({
      page,
    }, info) => {
      const { panel, commits, refresh, say } = await openHandedIn(
        page,
        language,
      );
      const second = "c".repeat(40);
      await commitNow(page, second);
      await refresh.click();
      const words = panel.getByRole("status");
      await expect(words).toHaveText(say.wentOn);
      await expect(panel.getByRole("alert")).toHaveCount(0);
      await expect(panel.locator(".tc-view")).toHaveCount(0);

      // The group that the words name has the commit.
      await expect(commits.getByRole("heading", { level: 4 })).toHaveText(
        say.commits,
      );
      await commits.getByRole("button", { name: say.refresh }).click();
      await expect(commits).toContainText("return items.filter(inStock);");
      const wide = await page.evaluate(
        () => document.documentElement.scrollWidth,
      );
      expect(wide).toBeLessThanOrEqual(width);
      // The panel of a wide window scrolls by itself; a phone's page is taken whole.
      await words.evaluate(
        (node, whole) =>
          whole
            ? scrollTo({ top: 0, behavior: "instant" })
            : node.scrollIntoView({ block: "nearest", behavior: "instant" }),
        width === 390,
      );
      await shot(page, {
        path: info.outputPath(`task-went-on-${language}-${width}.png`),
        animations: "disabled",
        fullPage: width === 390,
      });

      // Nobody presses a button from here on.
      await changeTask(page, { status: "waiting" }, null);
      await changeTask(page, { status: "working" }, null);
      await expect(words).toHaveText(say.wentOn);
      await changeTask(
        page,
        { ...withLead, status: "waiting", head: second },
        "returned",
      );
      await expect(panel.locator(".tc-revision")).toContainText(second);
      await expect(panel).toContainText("src/list.ts → src/items.ts");
      await expect(panel).not.toContainText(say.wentOn);
      await expect(panel.getByRole("alert")).toHaveCount(0);
    });
  });
}

test(
  "the words go when the task leaves the agent without a hand-in",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { panel, refresh, say } = await openHandedIn(page, "en");
    await commitNow(page, "c".repeat(40));
    await refresh.click();
    await expect(panel.getByRole("status")).toHaveText(say.wentOn);
    await changeTask(page, withLead, "withdrawn");
    await expect(panel.getByRole("alert")).toHaveText(say.stale);
    await expect(panel).not.toContainText(say.wentOn);
    await expect(refresh).toBeEnabled();
  },
);

for (const [what, change, step] of [
  ["a status change", { status: "working" }, null],
  [
    "a dispatch to the reviewer",
    {
      step: "review",
      holder: {
        holder: { kind: "role", role_id: leadRole },
        assignment_id: "01a254bc-f780-7008-8008-000000000014",
        purpose: "review",
      },
    },
    "dispatched",
  ],
] satisfies [string, TaskChange, TaskStep][])
  test(
    `${what} during the read after the second hand-in asks for no refresh`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const { panel, refresh, say } = await openHandedIn(page, "en");
      const second = "c".repeat(40);
      await commitNow(page, second);
      await refresh.click();
      await expect(panel.getByRole("status")).toHaveText(say.wentOn);
      await page.evaluate(() =>
        (Reflect.get(window, "ADE_HOLD") as () => void)(),
      );
      await changeTask(
        page,
        { ...withLead, status: "waiting", head: second },
        "returned",
      );
      await expect
        .poll(() =>
          page.evaluate(() =>
            (Reflect.get(window, "ADE_HELD") as () => boolean)(),
          ),
        )
        .toBe(true);
      await changeTask(page, change, step);
      await expect(panel.getByRole("alert")).toHaveCount(0);
      await page.evaluate(() =>
        (Reflect.get(window, "ADE_LATE") as () => void)(),
      );
      await expect(panel.locator(".tc-revision")).toContainText(second);
      await expect(panel.getByRole("alert")).toHaveCount(0);
    },
  );

test("a change of status or CI leaves the comparison and the draft of a comment", async ({
  page,
}) => {
  const { panel } = await openHandedIn(page, "en");
  await panel.getByRole("button", { name: /Head 7/ }).press("Enter");
  const field = panel.getByRole("textbox");
  await field.fill("Check this return value");
  await changeTask(page, { status: "waiting" }, null);
  await changeTask(page, { ci: "running" }, "ci_updated");
  await expect(panel.locator(".tc-revision")).toContainText(diff.head);
  await expect(panel.getByRole("alert")).toHaveCount(0);
  await expect(field).toHaveValue("Check this return value");
  await expect(
    panel.getByRole("button", { name: "Send comment" }),
  ).toBeEnabled();
});

test(
  "a new commit takes a shown comparison away as before",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { panel, refresh, say } = await openHandedIn(page, "en");
    await commitNow(page, "c".repeat(40));
    await changeTask(page, {}, "head_changed");
    await expect(panel.getByRole("alert")).toHaveText(say.stale);
    await expect(panel.locator(".tc-view")).toHaveCount(0);
    await expect(refresh).toBeEnabled();
  },
);

test(
  "the words need the task's own folder above them",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { tab, panel, commits, refresh, say } = await openHandedIn(
      page,
      "en",
    );
    await commitNow(page, "c".repeat(40));
    await refresh.click();
    await expect(panel.getByRole("status")).toHaveText(say.wentOn);
    const folder = tab
      .locator(".tab-actions")
      .getByRole("combobox", { name: say.folder, exact: true });
    await folder.click();
    await page.getByRole("option", { name: say.projectFolder }).click();
    await expect(commits.getByRole("heading", { level: 4 })).not.toHaveText(
      say.commits,
    );
    await expect(panel.getByRole("alert")).toHaveText(say.stale);
    await expect(panel).not.toContainText(say.wentOn);
    await folder.click();
    await page.getByRole("option", { name: "items" }).click();
    await expect(panel.getByRole("status")).toHaveText(say.wentOn);
  },
);

test(
  "an older core without the commits keeps the words of before",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { tab, panel, commits, refresh, say } = await openHandedIn(
      page,
      "en",
      ["worktree_changes"],
    );
    await commitNow(page, "c".repeat(40));
    await refresh.click();
    await expect(panel.getByRole("alert")).toHaveText(say.stale);
    await expect(panel).not.toContainText(say.wentOn);
    await expect(tab.locator(".folder-changes")).toBeVisible();
    await expect(commits).toHaveCount(0);
  },
);

test(
  "a diff comment names the assigned role among two saved as Лид",
  {
    tag: "@chromium",
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const worker = roles.find(({ id }) => id === workerRole)!;
    const lead = roles.find(({ id }) => id === leadRole)!;
    await addCoreBridge<Setup>(page, bridge, {
      language: "en",
      welcome: fixtureWelcome,
      project: teamProject,
      roster: [
        { ...worker, title: "Лид", legacy_title: "Lead 2" },
        { ...lead, title: "Лид", legacy_title: "Lead 3" },
      ],
      diff,
      assignment,
      role: workerRole,
      epoch,
    });
    await page.goto(`/?project=${teamId}&tab=code`);
    const panel = page.locator(".project-panel-code .task-changes");
    const picker = panel.getByRole("combobox");
    await expect(picker).toBeVisible();
    await picker.press("End");
    await picker.press("Enter");
    await panel.getByRole("button", { name: /Head 7/ }).click();
    await expect(panel.locator(".tc-comment-recipient bdi")).toHaveText(
      "Lead 2",
    );
    const comment = panel.getByRole("textbox");
    await comment.fill("Check the selected line");
    const send = panel.getByRole("button", { name: "Send comment" });
    await send.click();
    await expect(panel.getByRole("status")).toContainText("does not allow");
    await send.click();
    await expect(panel.getByRole("status")).toContainText("queued");
  },
);
