import { expect, type Page } from "@playwright/test";
import { test } from "./support/watched-test";
import { fixtureWelcome } from "../src/ipc/fake/core";
import type { ClientFrame } from "../src/ipc/wire";
import type { TaskDiff } from "../src/overview/task-changes";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  epoch,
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
};

// Drive the built shell and its production IPC adapter. Negotiate the feature
// only if the client actually asks for it. Refuse the first guarded send.
function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language);
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let sub = 0;
  let refused = false;
  const { task_id, project_id, base, head } = setup.diff;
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
    worktree_id: null,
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
            worktrees: [],
            accounts: [],
          },
        });
      case "events.unsubscribe":
        return reply({});
      case "terminal.list":
        return reply({ terminals: [] });
      case "worktree.list":
        return reply({ worktrees: [] });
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
        return reply({
          check: {
            project_id,
            integration_head: head,
            members: [
              {
                task_id,
                subject: { kind: "commit", base, head },
                items: [{ name: "head_is_tip", state: "pass" }],
              },
            ],
          },
        });
      case "task.diff":
        return reply(setup.diff);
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
              features: frame.features.filter((name) =>
                ["agents", "accounts", "tasks", "task_diff"].includes(name),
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
