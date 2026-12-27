import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Args } from "../src/ipc/wire";
import type { Terminals_PastSession } from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  accounts,
  ago,
  epoch,
  keyAccount,
  mainAccount,
  nightAccount,
  singleProject,
  spareAccount,
  agentTerminal,
  agentRole,
  roles,
  terminals,
} from "./support/control-core";
import { heldEnterProof, repeatEnterOn } from "./support/held-enter";

const newest = "49a74f00-4a17-442e-b4ca-d660142e17d2";
type Locale = "ru" | "en";
type Launch =
  | { op: "agent.start"; args: Args<"agent.start"> }
  | { op: "terminal.create"; args: Args<"terminal.create"> };

type Scenario =
  | "missingProgram"
  | "codexSpawnFailed"
  | "heldList"
  | "blockedPlan"
  | "sharedCodex"
  | "stale"
  | "staleLast";

type Setup = FixtureBuild & {
  scenario?: Scenario;
  locale: Locale;
  project: typeof singleProject;
  accounts: typeof accounts;
  epoch: string;
  sessions: Terminals_PastSession[];
  terminal: (typeof terminals)[number];
  role: (typeof roles)[number];
};

// The fake only supplies history for an explicit listing of this project and
// records the actual wire arguments, including the absence of optional fields.
function bridge(setup: Setup) {
  const { accounts, project, epoch } = setup;
  localStorage.setItem("ade.ui.language.v1", setup.locale);
  const core = {
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: project.added_at,
    build: setup.build,
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 65536,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const status = {
    core,
    store: {
      state: "ok",
      schema_version: 4,
      path: "/state/ade.sqlite3",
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
  const calls: { op: string; args: unknown }[] = [];
  const callbacks = new Map<number, (message: unknown) => void>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  function send(frame: object) {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  }
  function answer(id: number, op: string, args: Record<string, unknown>) {
    const reply = (result: object) =>
      send({ t: "res", id, ev: 1, ok: true, result });
    const refuse = (code: string, reason: string, accountId?: string) =>
      send({
        t: "res",
        id,
        ev: 1,
        ok: false,
        error: {
          code,
          message: reason,
          retryable: false,
          admitted: false,
          details: { reason, account_id: accountId },
        },
      });
    switch (op) {
      case "core.status":
        return reply({ ...status, limits, control: { available: true } });
      case "events.subscribe":
        return reply({
          sub: 1,
          cursor: { epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: [project],
            accounts,
            roles: [],
            terminals: [],
            operations: [],
            worktrees: [],
          },
        });
      case "events.unsubscribe":
        return reply({});
      case "account.list":
        return reply({ accounts });
      case "account.resolve": {
        const account = accounts.find(
          (row) =>
            row.client === args.client &&
            (args.account_id ? row.id === args.account_id : row.is_default),
        );
        if (!account) break;
        // A default lookup has no input account_id. Like the core, name the
        // account selected before the launch gate refused it.
        if (
          setup.scenario === "missingProgram" &&
          args.client === "claude_code"
        )
          return refuse("account_unusable", "client_not_installed", account.id);
        if (setup.scenario === "blockedPlan" && account.is_default)
          return refuse("account_unusable", "vendor_limit_reached", account.id);
        return reply({
          account,
          binding: {
            account_id: account.id,
            client: account.client,
            resolved_by: args.account_id ? "explicit" : "client_default",
          },
        });
      }
      case "account.model_options":
        return reply({ default_model: "default", models: [], efforts: [] });
      case "account.project.get":
        return reply({
          settings: { project_id: project.id, auto_move: false, allowed: [] },
        });
      case "worktree.list":
        return reply({ worktrees: [] });
      case "role.list":
        return reply({ roles: [] });
      case "control.overage.list":
        return reply({ consents: [] });
      case "control.approval.list":
        return reply({ approvals: [] });
      case "terminal.list": {
        const query = (args as Args<"terminal.list">).past_sessions;
        if (!query || args.project_id !== project.id)
          return reply({ terminals: [] });
        const plan = accounts.find(
          (row) => row.client === query.client && row.is_default,
        );
        const deliver = () =>
          reply({
            terminals: [],
            past_sessions: {
              plan_account_id: plan?.id ?? null,
              sessions: setup.sessions.filter(
                (row) => row.client === query.client,
              ),
            },
          });
        if (setup.scenario === "heldList") {
          Object.assign(window, { ADE_DELIVER_HISTORY: deliver });
          return;
        }
        return deliver();
      }
      case "terminal.create":
      case "agent.start":
        calls.push({ op, args });
        if (setup.scenario === "codexSpawnFailed" && op === "terminal.create")
          return refuse("spawn_failed", "client_not_installed");
        if (
          calls.length === 1 &&
          (setup.scenario === "stale" || setup.scenario === "staleLast")
        ) {
          setup.sessions =
            setup.scenario === "stale" ? setup.sessions.slice(1) : [];
          return refuse("not_resumable", "missing");
        }
        return reply({
          terminal: setup.terminal,
          ...(op === "agent.start" ? { role: setup.role } : {}),
        });
    }
    send({
      t: "res",
      id,
      ev: 1,
      ok: false,
      error: {
        code: "unsupported",
        message: op,
        retryable: false,
        admitted: false,
        details: {},
      },
    });
  }
  Object.assign(window, {
    isTauri: true,
    ADE_PAST_CALLS: calls,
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
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return setup.desktop;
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
                limits,
                features: ["agents", "accounts", "control"],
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
  tab: "overview" | "terminals",
  locale: Locale = "en",
  empty = false,
  scenario?: Scenario,
) {
  const ru = locale === "ru";
  const recent: Terminals_PastSession = {
    client: "claude_code",
    account_id: nightAccount,
    worktree_id: null,
    session_id: newest,
    title: ru ? "Добавить поиск по заметкам" : "Add search to the notes page",
    last_activity: ago(4),
    live: false,
    can_move_to_plan: true,
  };
  await addCoreBridge<Setup>(page, bridge, {
    scenario,
    locale,
    epoch,
    project: { ...singleProject, name: "Notes" },
    terminal: terminals.find((item) => item.id === agentTerminal)!,
    role: roles.find((item) => item.id === agentRole)!,
    accounts: accounts.map((row) => {
      if (row.id === mainAccount) return { ...row, label: "Studio" };
      if (row.id === nightAccount) return { ...row, label: "Personal" };
      if (row.id === spareAccount)
        return {
          ...row,
          client: "codex",
          sign_in: { ...row.sign_in, method: "chatgpt" },
          label: "Studio Codex",
          is_default: true,
        };
      return {
        ...row,
        label: "Home",
        home: {
          ...row.home,
          origin: scenario === "sharedCodex" ? "created" : "adopted",
        },
      };
    }),
    sessions: empty
      ? []
      : [
          recent,
          {
            ...recent,
            session_id: "963a8320-62f6-4ad0-aa80-1eb94474dcde",
            account_id: mainAccount,
            last_activity: ago(54),
            title: ru ? "Проверить экспорт" : "Check export",
            can_move_to_plan: false,
          },
          {
            ...recent,
            session_id: "930ea0bc-ca96-4a22-a6fb-a78c44111955",
            last_activity: ago(90),
            title: ru ? "Обновить справку" : "Update help",
            live: true,
          },
          {
            ...recent,
            session_id: "f4786ef0-be9a-430d-8f3a-93302523c7aa",
            client: "codex",
            account_id: keyAccount,
            can_move_to_plan: scenario === "sharedCodex",
            title: "Import markdown",
          },
        ],
  });
  await page.goto(`/?project=${singleProject.id}&tab=${tab}`);
}

async function startForm(page: Page, locale: Locale = "en") {
  await page
    .getByRole("button", {
      name: locale === "ru" ? "Запустить агента" : "Start the agent",
      exact: true,
    })
    .click();
  return page.locator(".single-agent-start:visible");
}

async function launch(page: Page) {
  const read = () =>
    page.evaluate(
      () => (window as Window & { ADE_PAST_CALLS?: Launch[] }).ADE_PAST_CALLS,
    );
  await expect.poll(read).toHaveLength(1);
  return (await read())![0]!;
}

const source = {
  client: "claude_code",
  session_id: newest,
  account_id: nightAccount,
};

test("Overview selects the newest available session on its own account", async ({
  page,
}) => {
  await open(page, "overview");
  const form = await startForm(page);
  await expect(
    form.getByRole("button", { name: /Add search/ }),
  ).toHaveAttribute("aria-pressed", "true");
  await expect(
    form.getByRole("button", { name: /Already running/ }),
  ).toBeDisabled();
  await expect(
    form.getByRole("button", { name: "Stay on Personal" }),
  ).toHaveAttribute("aria-pressed", "true");
  await form
    .getByRole("button", { name: "Continue session", exact: true })
    .click();
  const request = await launch(page);
  expect(request).toMatchObject({
    op: "agent.start",
    args: {
      project_id: singleProject.id,
      role: { key: "agent" },
      resume_past: source,
    },
  });
  expect(request.args).not.toHaveProperty("cwd");
  expect(request.args).not.toHaveProperty("account_id");
});

test(
  "Terminals can copy Claude history to the plan account",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, "terminals");
    const form = await startForm(page);
    await form
      .getByRole("button", { name: "Copy history and continue on Studio" })
      .click();
    await form
      .getByRole("button", { name: "Continue session", exact: true })
      .click();
    expect(await launch(page)).toMatchObject({
      op: "agent.start",
      args: { resume_past: source, account_id: mainAccount },
    });
  },
);

test(
  "a fresh start drops the prior selection and uses the dialogue switch",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, "overview");
    const form = await startForm(page);
    await form
      .getByRole("button", { name: "Copy history and continue on Studio" })
      .click();
    await form
      .getByRole("button", { name: "New session", exact: true })
      .click();
    await form.getByRole("switch").check();
    await form.locator('button[type="submit"]').click();
    const request = await launch(page);
    expect(request).toMatchObject({
      op: "agent.start",
      args: { managed: true, cwd: { kind: "project" } },
    });
    expect(request.args).not.toHaveProperty("resume_past");
    expect(request.args).not.toHaveProperty("account_id");
  },
);

test("the chevron resumes through terminal.create without a shell override", async ({
  page,
}) => {
  await open(page, "terminals");
  await page.getByRole("button", { name: "Terminal with an agent" }).click();
  await page
    .getByRole("button", { name: "Start Claude Code as a separate agent" })
    .click();
  const dialog = page.getByRole("dialog", { name: "Claude Code" });
  await dialog
    .getByRole("button", { name: "Copy history and continue on Studio" })
    .click();
  await dialog
    .getByRole("button", { name: "Continue session", exact: true })
    .click();
  expect(await launch(page)).toEqual({
    op: "terminal.create",
    args: {
      cwd: { kind: "project", project_id: singleProject.id },
      resume_past: source,
      target_account_id: mainAccount,
    },
  });
});

test(
  "the chevron still starts immediately when history is empty",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, "terminals", "en", true);
    await page.getByRole("button", { name: "Terminal with an agent" }).click();
    await page
      .getByRole("button", { name: "Start Claude Code as a separate agent" })
      .click();
    expect(await launch(page)).toMatchObject({
      op: "terminal.create",
      args: { shell: { program: "claude", args: [] } },
    });
  },
);

async function viewport(page: Page, width: number) {
  await page.setViewportSize({ width, height: width === 390 ? 1120 : 950 });
}

async function capture(page: Page, info: TestInfo, name: string) {
  const width = page.viewportSize()!.width;
  if (width > 390) await expect(page.locator(".shell > .rail")).toBeVisible();
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  await expectColumns(page);
  const form = page.locator(".single-agent-start:visible");
  await form.scrollIntoViewIfNeeded();
  const centers = await form
    .locator(".single-agent-managed")
    .evaluate((label) => {
      const center = (el: Element) => {
        const box = el.getBoundingClientRect();
        return box.top + box.height / 2;
      };
      return Math.abs(
        center(label.querySelector("input")!) -
          center(label.querySelector(".settings-switch-text")!),
      );
    });
  expect(centers).toBeLessThanOrEqual(1);
  expect(
    await form.evaluate((node) => node.scrollWidth <= node.clientWidth + 1),
  ).toBe(true);
  await shot(page, {
    path: info.outputPath(`ade-317-${name}.png`),
    animations: "disabled",
  });
}

for (const locale of ["ru", "en"] as const) {
  const ru = locale === "ru";
  // What no language changes runs in one.
  if (locale === "ru")
    test(
      `a plain Codex home keeps its history on the source in ${locale}`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        await open(page, "terminals", locale);
        const form = await startForm(page, locale);
        await form
          .getByRole("button", { name: /Studio/ })
          .filter({ hasText: "Скопировать" })
          .click();
        await form.getByRole("combobox", { name: "Программа агента" }).click();
        await page.getByRole("option", { name: "Codex", exact: true }).click();
        await expect(
          form.getByText(
            "Продолжить сессию можно только на аккаунте «Home», где хранится её история.",
            { exact: true },
          ),
        ).toBeVisible();
        await expect(
          form.getByRole("button", { name: /Скопировать/ }),
        ).toHaveCount(0);
        await form.locator('button[type="submit"]').click();
        const request = await launch(page);
        expect(request).toMatchObject({
          op: "agent.start",
          args: {
            client: "codex",
            resume_past: { client: "codex", account_id: keyAccount },
          },
        });
        expect(request.args).not.toHaveProperty("account_id");
      },
    );

  for (const width of [390, 1024, 1200, 1440]) {
    const size = `${width}-${locale}`;
    test(`sessions and account choice at ${size}`, async ({ page }, info) => {
      await viewport(page, width);
      await open(page, "terminals", locale);
      const form = await startForm(page, locale);
      await expect(
        form.getByRole("button", {
          name: ru ? "Продолжить прошлую сессию" : "Continue a past session",
        }),
      ).toHaveAttribute("aria-pressed", "true");
      await expect(
        form.getByRole("button", { name: ru ? /Остаться на/ : /Stay on/ }),
      ).toHaveAttribute("aria-pressed", "true");
      await expect(form.getByRole("switch")).toBeVisible();
      await expect(form.locator("time").first()).toHaveText(/\d+:\d+/);
      await capture(page, info, `account-${size}`);
      const other = form.getByRole("button", {
        name: ru ? /Проверить экспорт/ : /Check export/,
      });
      await other.click();
      await expect(other).toHaveAttribute("aria-pressed", "true");
      await expect(form.locator(".past-session-accounts")).toHaveCount(0);
      await capture(page, info, `sessions-${size}`);
      await page
        .getByRole("button", {
          name: ru ? "Запустить агента" : "Start the agent",
          exact: true,
        })
        .click();
      await page
        .getByRole("button", {
          name: ru ? "Терминал с агентом" : "Terminal with an agent",
        })
        .click();
      await page
        .getByRole("button", {
          name: ru
            ? "Запустить Claude Code отдельно от агента проекта"
            : "Start Claude Code as a separate agent",
        })
        .click();
      const dialog = page.getByRole("dialog", { name: "Claude Code" });
      await expect(
        dialog.getByRole("button", { name: ru ? /Остаться на/ : /Stay on/ }),
      ).toHaveAttribute("aria-pressed", "true");
      const list = dialog.locator(".past-session-list");
      if (width === 390) {
        await expect
          .poll(() =>
            list.evaluate(
              (element) => element.scrollHeight > element.clientHeight,
            ),
          )
          .toBe(true);
        await expect(list).toHaveCSS("mask-image", /^linear-gradient\(/);
        const liveRow = dialog.getByRole("button", {
          name: ru ? /Уже запущена/ : /Already running/,
        });
        const title = liveRow.locator(".past-session-title");
        await expect(title).toHaveText(ru ? "Обновить справку" : "Update help");
        const fullyVisible = await title.evaluate((element) => {
          const rowBox = element.closest("button")!.getBoundingClientRect();
          const titleBox = element.getBoundingClientRect();
          const range = document.createRange();
          range.selectNodeContents(element);
          const textBox = range.getBoundingClientRect();
          return (
            titleBox.top >= rowBox.top &&
            titleBox.bottom <= rowBox.bottom &&
            titleBox.left >= rowBox.left &&
            titleBox.right <= rowBox.right &&
            textBox.top >= titleBox.top &&
            textBox.bottom <= titleBox.bottom &&
            textBox.left >= titleBox.left &&
            textBox.right <= titleBox.right
          );
        });
        expect(fullyVisible).toBe(true);
        await expect(title).toBeInViewport({ ratio: 1 });

        const modes = dialog.getByRole("group", {
          name: ru ? "Сессия" : "Session",
          exact: true,
        });
        const [previous, fresh] = await Promise.all([
          modes
            .getByRole("button", {
              name: ru ? "Прошлая сессия" : "Past session",
            })
            .boundingBox(),
          modes
            .getByRole("button", { name: ru ? "Новая сессия" : "New session" })
            .boundingBox(),
        ]);
        expect(previous).not.toBeNull();
        expect(fresh).not.toBeNull();
        expect(previous!.y).toBe(fresh!.y);
      }
      await shot(page, {
        path: info.outputPath(`ade-317-chevron-${size}.png`),
        animations: "disabled",
      });
      if (width === 390) {
        await list.evaluate((element) => {
          element.scrollTop = element.scrollHeight;
        });
        await expect(list).toHaveCSS("mask-image", "none");
      }
    });
    test(`no session controls for an empty history at ${size}`, async ({
      page,
    }, info) => {
      await viewport(page, width);
      await open(page, "terminals", locale, true);
      const form = await startForm(page, locale);
      await expect(form.locator('button[type="submit"]')).toBeEnabled();
      await expect(
        form.getByRole("combobox", { name: ru ? "Аккаунт" : "Account" }),
      ).toBeVisible();
      await expect(form.locator(".past-sessions")).toHaveCount(0);
      await expect(form.getByRole("switch")).not.toBeChecked();
      await capture(page, info, `empty-${size}`);
    });
  }
}

async function openClaudeDialog(page: Page) {
  await page.getByRole("button", { name: "Terminal with an agent" }).click();
  await page
    .getByRole("button", { name: "Start Claude Code as a separate agent" })
    .click();
  return page.getByRole("dialog", { name: "Claude Code" });
}

test(
  "ADE-1010 the past session form requires a new Enter",
  heldEnterProof,
  async ({ page }) => {
    await open(page, "terminals");
    const dialog = await openClaudeDialog(page);
    const press = dialog.getByRole("button", {
      name: "Continue session",
      exact: true,
    });
    await repeatEnterOn(page, press);
    expect(
      await page.evaluate(
        () => (window as Window & { ADE_PAST_CALLS?: Launch[] }).ADE_PAST_CALLS,
      ),
      "a repeated Enter submitted the past session form",
    ).toEqual([]);
    await press.press("Enter");
    expect(await launch(page)).toMatchObject({ op: "terminal.create" });
  },
);

test(
  "the chevron checks the source and copy target independently of the fresh launch",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, "terminals", "en", false, "blockedPlan");
    await page.getByRole("button", { name: "Terminal with an agent" }).click();
    const entry = page.getByRole("button", {
      name: "Start Claude Code as a separate agent",
    });
    await expect(entry).toContainText(/without the .Studio. account/);
    await entry.click();
    const dialog = page.getByRole("dialog", { name: "Claude Code" });
    const submit = dialog.getByRole("button", {
      name: "Continue session",
      exact: true,
    });
    await expect(submit).toBeEnabled();
    await dialog
      .getByRole("button", { name: "Copy history and continue on Studio" })
      .click();
    await expect(dialog.getByRole("alert")).toContainText(
      "The account reached its vendor limit.",
    );
    await expect(submit).toBeDisabled();
    await dialog.getByRole("button", { name: "Stay on Personal" }).click();
    await submit.click();
    const request = await launch(page);
    expect(request).toMatchObject({
      op: "terminal.create",
      args: { resume_past: source },
    });
    expect(request.args).not.toHaveProperty("target_account_id");
  },
);

test(
  "shared Codex history stays on its own account without offering a plan change",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, "terminals", "en", false, "sharedCodex");
    const form = await startForm(page);
    await form.getByRole("combobox", { name: "Agent program" }).click();
    await page.getByRole("option", { name: "Codex", exact: true }).click();
    await expect(
      form.getByRole("button", { name: /Import markdown.*Home/ }),
    ).toHaveAttribute("aria-pressed", "true");
    await expect(
      form.getByText(/project plan would use|only on Home/),
    ).toHaveCount(0);
    await expect(
      form.getByRole("button", { name: /Copy history/ }),
    ).toHaveCount(0);
    await form
      .getByRole("button", { name: "Continue session", exact: true })
      .click();
    const request = await launch(page);
    expect(request).toMatchObject({
      op: "agent.start",
      args: { resume_past: { client: "codex", account_id: keyAccount } },
    });
    expect(request.args).not.toHaveProperty("account_id");
  },
);

test(
  "a refused managed resume refreshes the open overview form",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, "overview", "en", false, "stale");
    const form = await startForm(page);
    await expect(
      form.getByRole("button", { name: /Add search/ }),
    ).toHaveAttribute("aria-pressed", "true");
    await form.getByRole("switch").check();
    await form
      .getByRole("button", { name: "Continue session", exact: true })
      .click();
    await expect(
      form.getByRole("button", { name: /Check export/ }),
    ).toHaveAttribute("aria-pressed", "true");
    await expect(form.getByRole("button", { name: /Add search/ })).toHaveCount(
      0,
    );
    expect(await launch(page)).toMatchObject({
      op: "agent.start",
      args: { resume_past: source, managed: true },
    });
  },
);

test(
  "a stale last session leaves the chevron dialog open without launching fresh",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, "terminals", "en", false, "staleLast");
    const dialog = await openClaudeDialog(page);
    await dialog
      .getByRole("button", { name: "Continue session", exact: true })
      .click();
    await expect(dialog.getByRole("alert")).toContainText("missing");
    await expect(
      dialog.getByRole("button", {
        name: "Start Claude Code as a separate agent",
      }),
    ).toBeEnabled();
    await expect(dialog.locator(".past-sessions")).toHaveCount(0);
    expect(await launch(page)).toMatchObject({
      op: "terminal.create",
      args: { resume_past: source },
    });
  },
);

test(
  "a missing executable blocks the chevron even with history",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, "terminals", "en", false, "missingProgram");
    await page.getByRole("button", { name: "Terminal with an agent" }).click();
    const entry = page.getByRole("button", {
      name: "Start Claude Code as a separate agent",
    });
    await expect(entry).toBeDisabled();
    await expect(entry).toHaveAccessibleDescription(
      /Claude Code is not installed/,
    );
    await expect(
      page.getByRole("button", { name: "Start Codex as a separate agent" }),
    ).toBeEnabled();
  },
);

test("the submit keeps focus through empty discovery and cannot launch early", async ({
  page,
}) => {
  await open(page, "overview", "en", true, "heldList");
  const form = await startForm(page);
  const submit = form.locator('button[type="submit"]');
  await expect(submit).toBeFocused();
  await expect(submit).toBeDisabled();
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => "ADE_DELIVER_HISTORY" in window);
  await page.evaluate(() =>
    (window as Window & { ADE_DELIVER_HISTORY?: () => void })
      .ADE_DELIVER_HISTORY!(),
  );
  await expect(submit).toBeEnabled();
  await expect(submit).toBeFocused();
  expect(
    await page.evaluate(
      () => (window as Window & { ADE_PAST_CALLS?: Launch[] }).ADE_PAST_CALLS,
    ),
  ).toEqual([]);
});

for (const empty of [true, false]) {
  test(
    `a failed Codex ${empty ? "fresh launch" : "resume"} offers installation instructions`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await open(page, "terminals", "en", empty, "codexSpawnFailed");
      await page
        .getByRole("button", { name: "Terminal with an agent" })
        .click();
      await page
        .getByRole("button", { name: "Start Codex as a separate agent" })
        .click();
      const dialog = page.getByRole("dialog", { name: "Codex" });
      if (!empty)
        await dialog
          .getByRole("button", { name: "Continue session", exact: true })
          .click();
      const alert = (empty ? page : dialog)
        .getByRole("alert")
        .filter({ hasText: "Codex was not found on PATH" });
      await expect(
        alert.getByRole("link", { name: "Installation instructions" }),
      ).toHaveAttribute("href", "https://learn.chatgpt.com/docs/codex/cli");
      if (empty) await expect(dialog).toHaveCount(0);
    },
  );
}
