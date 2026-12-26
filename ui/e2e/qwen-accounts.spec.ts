// ADE-92 (S10-j): Qwen Code accounts on the accounts screen, next to Claude
// Code and Codex: the sign-in the core read from the folder, the sign-in tab
// without a status check, the subscription's quota reading, and where the
// session history of each folder lives. The core here is a bridge in the page
// (as in client-icons.spec.ts): no real core, client or account is involved.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type { Common_Account, Common_Project } from "../src/ipc/wire.generated";

const projectId = "01a254bc-f780-7001-8001-1c0000000001";
const claudeId = "01a254bc-f780-7004-8004-1c0000000004";
const codexId = "01a254bc-f780-7005-8005-1c0000000005";
const createdId = "01a254bc-f780-7006-8006-1c0000000006";
const personalId = "01a254bc-f780-7007-8007-1c0000000007";
const oldId = "01a254bc-f780-7008-8008-1c0000000008";
const epoch = "01a254bc-f780-7000-8000-1c0000000000";
const at = "2026-12-10T04:00:00.000Z";

const project: Common_Project = {
  id: projectId,
  key: "fixture",
  name: "Рабочий проект",
  path: "/projects/fixture",
  canonical_path: "/projects/fixture",
  common_dir: "/projects/fixture/.git",
  default_branch: "main",
  state: "ok",
  summary: {
    worktrees: {
      total: 0,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 0 },
  },
  added_at: at,
};

type Made = {
  id: string;
  client: Common_Account["client"];
  label: string;
  home: string;
  origin: Common_Account["home"]["origin"];
  signIn: Common_Account["sign_in"];
  isDefault?: boolean;
  limits?: Common_Account["limits"];
};

function account(made: Made): Common_Account {
  return {
    id: made.id,
    client: made.client,
    label: made.label,
    kind: "subscription",
    overage: "none",
    home: {
      path: made.home,
      canonical_path: made.home,
      location: made.origin === "created" ? "ade" : "elsewhere",
      origin: made.origin,
      state: "ok",
    },
    is_default: made.isDefault ?? false,
    sign_in: made.signIn,
    limits: made.limits ?? null,
    projection: made.origin === "created" ? "ade" : "none",
    created_at: at,
    updated_at: at,
  };
}

const signedIn: Common_Account["sign_in"] = {
  state: "signed_in",
  source: "vendor_status",
  method: "claude.ai",
  identity: null,
  plan: null,
  expires_at: null,
  checked_at: at,
};
/** What the core stores from the credential file's presence (1.5). */
const present: Common_Account["sign_in"] = {
  state: "configured",
  source: "credential_present",
  method: null,
  identity: null,
  plan: null,
  expires_at: null,
  checked_at: at,
};
/** What a session's sign-in message leaves behind (1.5). */
const expired: Common_Account["sign_in"] = {
  state: "expired",
  source: "session",
  method: null,
  identity: null,
  plan: null,
  expires_at: null,
  checked_at: at,
};

const accounts = [
  account({
    id: claudeId,
    client: "claude_code",
    label: "Claude рабочий",
    home: "/fixture/.claude",
    origin: "adopted",
    signIn: signedIn,
    isDefault: true,
  }),
  account({
    id: codexId,
    client: "codex",
    label: "Codex рабочий",
    home: "/fixture/.codex",
    origin: "adopted",
    signIn: { ...signedIn, method: "chatgpt" },
    isDefault: true,
  }),
  account({
    id: createdId,
    client: "qwen_code",
    label: "Qwen рабочий",
    home: "/fixture/data/accounts/qwen_code/01a254bc",
    origin: "created",
    signIn: present,
    isDefault: true,
  }),
  account({
    id: personalId,
    client: "qwen_code",
    label: "Qwen личный",
    home: "/fixture/.qwen-personal",
    origin: "adopted",
    signIn: present,
    limits: {
      source: "qwen_quota_error",
      read_at: at,
      verdict: "full",
      windows: [
        {
          name: "quota",
          used_percent: null,
          resets_at: null,
          window_minutes: null,
          reached: true,
        },
      ],
    },
  }),
  account({
    id: oldId,
    client: "qwen_code",
    label: "Qwen старый",
    home: "/fixture/.qwen-old",
    origin: "adopted",
    signIn: expired,
  }),
];

type Setup = {
  project: Common_Project;
  accounts: Common_Account[];
  epoch: string;
  at: string;
  /** The personal folder was handed over once, and nothing is written yet. */
  handedOver?: boolean;
  failFirstNodeDownload?: boolean;
} & FixtureBuild;

/** The core's side of the desktop bridge, in the page before the app loads. */
function coreBridge(setup: Setup) {
  const core = {
    version: "0.1.0",
    build: setup.build,
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.at,
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1048576,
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
    environment: { source: "inherited", warning: null, read_at: setup.at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const versions: Record<string, string | null> = {
    claude_code: "2.1.340",
    codex: "0.175.0",
    qwen_code: "0.29.9",
    antigravity: null,
  };
  const clients = ["claude_code", "codex", "qwen_code", "antigravity"].map(
    (client) => ({
      client,
      installed: client !== "antigravity",
      program: client === "antigravity" ? null : `/usr/bin/${client}`,
      version: versions[client],
      home_variable: null,
      default_home: null,
      multi_account: client !== "antigravity",
      checked_at: setup.at,
    }),
  );
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  const ev = 1;
  const calls: { op: string; args: Record<string, unknown> }[] = [];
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
  const refuse = (id: number, code: string, details: object) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code,
        message: code,
        retryable: false,
        admitted: false,
        details,
      },
    });
  const rulesync = "/fixture/rules";
  const accountPath = "/fixture/.qwen-personal/QWEN.md";
  const destination = `${rulesync}/rulesync.local.jsonc`;
  const content =
    '{"inputRoots":["/fixture/data/rulesync-layer","/fixture/rules/.rulesync"]}';
  const written = { state: "ok", reason: null, paths: [] };
  let layerOn = false;
  let failNodeDownload = setup.failFirstNodeDownload ?? false;
  Object.assign(window, {
    isTauri: true,
    ADE_CORE_CALLS: calls,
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
            const body = args as Uint8Array;
            const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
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
                features: ["agents", "accounts"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
            calls.push({ op: frame.op, args: frame.args });
            switch (frame.op) {
              case "core.status":
                reply(frame.id, { ...status, limits });
                break;
              case "events.subscribe":
                reply(frame.id, {
                  sub: 1,
                  cursor: { epoch: setup.epoch, ev },
                  snapshot: {
                    core: status,
                    projects: [setup.project],
                    terminals: [],
                    operations: [],
                    worktrees: [],
                    accounts: setup.accounts,
                  },
                });
                break;
              case "terminal.list":
                reply(frame.id, { terminals: [] });
                break;
              case "worktree.list":
                reply(frame.id, { worktrees: [] });
                break;
              case "account.list":
                reply(frame.id, { accounts: setup.accounts });
                break;
              case "account.detect":
                reply(frame.id, { clients, candidates: [] });
                break;
              case "account.generator.get":
                reply(frame.id, {
                  evidence: ["QWEN.md holds the Rulesync fence line"],
                  sources: [rulesync],
                  layer: {
                    base: `${rulesync}/rulesync.jsonc`,
                    folder: rulesync,
                    destination,
                    content,
                    blockers: [],
                  },
                  layer_on: layerOn,
                });
                break;
              case "account.generator.layer": {
                layerOn = frame.args.action === "add";
                const downloadFailed = layerOn && failNodeDownload;
                if (downloadFailed) failNodeDownload = false;
                reply(
                  frame.id,
                  layerOn
                    ? {
                        state: "written",
                        paths: [destination],
                        items: [],
                        ...(downloadFailed && { node_download_failed: true }),
                      }
                    : { state: "off", paths: [], items: [] },
                );
                break;
              }
              case "account.generator.preview":
                reply(frame.id, {
                  review: "01a254bc-f780-7007-8007-1c000000006f",
                  targets: [
                    {
                      id: 0,
                      path: accountPath,
                      key: null,
                      scope: "adopted_home",
                      kind: "file",
                      size: 96,
                      current_hash: "a",
                      generated_hash: "b",
                      blocked: false,
                      ...(setup.handedOver && { chosen: true }),
                    },
                    {
                      id: 1,
                      path: "/fixture/.qwen-personal/skills/shared",
                      key: null,
                      scope: "adopted_home",
                      kind: "dir",
                      size: null,
                      current_hash: null,
                      generated_hash: null,
                      blocked: true,
                    },
                    ...(setup.handedOver
                      ? [
                          {
                            id: 2,
                            path: "/fixture/.qwen-personal/skills/since",
                            key: null,
                            scope: "adopted_home",
                            kind: "dir",
                            size: null,
                            current_hash: "c",
                            generated_hash: "d",
                            blocked: false,
                          },
                        ]
                      : []),
                  ],
                  left_out: [],
                });
                break;
              case "account.update":
                if (setup.handedOver)
                  send({
                    t: "evt",
                    sub: 1,
                    ev: ev + 1,
                    name: "account.projection.updated",
                    data: {
                      account_id: frame.args.account_id,
                      projection: written,
                    },
                  });
                reply(frame.id, {
                  account: {
                    ...setup.accounts.find(
                      (account) => account.id === frame.args.account_id,
                    ),
                    projection: "ade",
                    ...(setup.handedOver && { projection_state: written }),
                  },
                });
                break;
              case "account.client_icons":
                reply(frame.id, { icons: [] });
                break;
              case "account.sign_in":
                // The tab itself is the terminal's business; the screen only
                // has to ask for it.
                refuse(frame.id, "unavailable", {});
                break;
              default:
                refuse(frame.id, "unsupported", {});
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

async function open(page: Page, width: number, withGenerator = false) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addCoreBridge(page, coreBridge, {
    project,
    accounts: accounts.map((account) =>
      withGenerator && account.id === personalId
        ? { ...account, projection: "external" as const }
        : account,
    ),
    epoch,
    at,
  });
  await page.goto("/?section=settings&settings=accounts");
}

function section(page: Page, screen: Locator, name: string) {
  return screen.locator("section.accounts-client").filter({
    has: page.getByRole("heading", { name, exact: true }),
  });
}

function row(scope: Locator, label: string) {
  return scope.locator("li.account").filter({
    has: scope.page().getByText(label, { exact: true }),
  });
}

async function menu(scope: Locator, label: string) {
  await scope
    .getByRole("button", { name: `Действия: ${label}`, exact: true })
    .click();
}

async function noSideScroll(page: Page, width: number) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
}

for (const width of [390, 1440]) {
  test(`the Qwen Code rows show the sign-in, the quota and the history at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width);
    const screen = page.getByRole("region", { name: "Аккаунты агентов" });
    const qwen = section(page, screen, "Qwen Code");
    await expect(qwen.locator("li.account")).toHaveCount(3);

    // 1.5: the folder holds a credential file, so the sign-in is set up; an
    // `expired` mark from a session is what the row shows after it.
    const created = row(qwen, "Qwen рабочий");
    const personal = row(qwen, "Qwen личный");
    const old = row(qwen, "Qwen старый");
    await expect(created.locator(".account-chip")).toHaveText("Вход настроен");
    await expect(personal.locator(".account-chip")).toHaveText("Вход настроен");
    await expect(old.locator(".account-chip")).toHaveText("Вход истёк");
    await expect(created.locator(".accounts-default")).toBeVisible();

    // 4.5: the quota line is on the row of the account that has the reading,
    // and on no other row.
    await expect(personal.locator(".accounts-warning")).toContainText(
      "Квота подписки исчерпана",
    );
    await expect(created.locator(".accounts-warning")).toHaveCount(0);
    await expect(old.locator(".accounts-warning")).toHaveCount(0);

    // The details: the quota fact only with a reading, and where each folder
    // keeps its sessions (5.5).
    for (const label of ["Qwen рабочий", "Qwen личный", "Qwen старый"])
      await row(qwen, label)
        .getByRole("button", { name: `Подробнее: ${label}`, exact: true })
        .click();
    await expect(
      personal.locator("dd", { hasText: "Qwen Code сообщил об этом" }),
    ).toBeVisible();
    await expect(created.getByText("Квота", { exact: true })).toHaveCount(0);
    await expect(
      created.getByText("в общей папке adehq для Qwen Code"),
    ).toBeVisible();
    for (const adopted of [personal, old])
      await expect(
        adopted.getByText("в самой папке аккаунта", { exact: false }),
      ).toBeVisible();

    await noSideScroll(page, width);
    await page.evaluate(() => document.fonts.ready);
    // The row that has the reading, opened, on its own: its quota line, its
    // facts and where its history lives.
    // Centred, so that the sticky top bar stays clear of it.
    await personal.evaluate((element) =>
      element.scrollIntoView({ block: "center" }),
    );
    await shot(personal, {
      path: info.outputPath(`qwen-accounts-row-${width}.png`),
      animations: "disabled",
    });
    // The list with the details closed, from the top, so that the top bar
    // sits once above it and covers no row.
    for (const label of ["Qwen рабочий", "Qwen личный", "Qwen старый"])
      await row(qwen, label)
        .getByRole("button", { name: `Подробнее: ${label}`, exact: true })
        .click();
    await page.evaluate(() => {
      window.scrollTo(0, 0);
      for (const element of document.querySelectorAll("*"))
        if (element.scrollTop > 0) element.scrollTop = 0;
    });
    // The desktop layout scrolls inside the window, so the window is made as
    // tall as the closed list for this one picture.
    if (width === 1440) await page.setViewportSize({ width, height: 1500 });
    await shot(page, {
      path: info.outputPath(`qwen-accounts-${width}.png`),
      fullPage: true,
      animations: "disabled",
    });
  });

  // What no width changes runs at one width.
  if (width === 390)
    test(
      `Qwen Code has a sign-in tab and no sign-in check, Claude Code and Codex keep both at ${width}px`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        await open(page, width);
        const screen = page.getByRole("region", { name: "Аккаунты агентов" });

        // Claude Code and Codex: unchanged, with the sign-in and its check.
        for (const [client, label] of [
          ["Claude Code", "Claude рабочий"],
          ["Codex", "Codex рабочий"],
        ] as const) {
          const scope = section(page, screen, client);
          await menu(scope, label);
          await expect(
            scope.getByRole("button", { name: "Войти", exact: true }),
          ).toBeVisible();
          await expect(
            scope.getByRole("button", { name: "Проверить вход", exact: true }),
          ).toBeVisible();
          await menu(scope, label);
        }

        // Qwen Code: the tab, without a check that the client cannot answer
        // (1.5, 1.8).
        const qwen = section(page, screen, "Qwen Code");
        await menu(qwen, "Qwen личный");
        await expect(
          qwen.getByRole("button", { name: "Проверить вход", exact: true }),
        ).toHaveCount(0);
        await qwen.getByRole("button", { name: "Войти", exact: true }).click();
        await expect
          .poll(() =>
            page.evaluate(() =>
              (
                window as unknown as {
                  ADE_CORE_CALLS: {
                    op: string;
                    args: { account_id?: string };
                  }[];
                }
              ).ADE_CORE_CALLS.filter(
                (call) => call.op === "account.sign_in",
              ).map((call) => call.args.account_id),
            ),
          )
          .toEqual([personalId]);
      },
    );
}

for (const width of [390, 1440]) {
  test(`an external home offers three generator choices at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, true);
    const personal = row(
      page.locator('section.accounts-client[data-client="qwen_code"]'),
      "Qwen личный",
    );
    await personal
      .getByRole("button", { name: "Подробнее: Qwen личный" })
      .click();
    await personal
      .getByRole("button", { name: "Кто обновляет эту папку?" })
      .click();
    const dialog = personal.locator(".accounts-generator");
    const calls = () =>
      page.evaluate(() =>
        (
          window as unknown as {
            ADE_CORE_CALLS: { op: string; args: unknown }[];
          }
        ).ADE_CORE_CALLS.filter(
          ({ op }) =>
            op === "account.update" || op === "account.generator.layer",
        ),
      );
    await expect(
      dialog.getByRole("radio", { name: "Оставить как есть" }),
    ).toBeChecked();
    await expect(
      dialog.getByText("Ваш инструмент продолжит обновлять эту папку.", {
        exact: false,
      }),
    ).toBeVisible();
    expect(await calls()).toHaveLength(0);
    await shot(dialog, {
      path: info.outputPath(`generator-keep-${width}.png`),
      animations: "disabled",
    });

    await dialog.getByRole("radio", { name: "Добавить слой adehq" }).check();
    await expect(dialog.locator("pre")).toContainText("inputRoots");
    await shot(dialog, {
      path: info.outputPath(`generator-layer-${width}.png`),
      animations: "disabled",
    });
    await dialog.getByRole("button", { name: "Добавить слой adehq" }).click();
    await expect(
      dialog.getByRole("button", { name: "Отключить слой" }),
    ).toBeVisible();
    await dialog.getByRole("button", { name: "Отключить слой" }).click();
    await expect(dialog.getByText("Слой отключён.")).toBeVisible();

    await dialog
      .getByRole("radio", { name: "Передать выбранное adehq" })
      .check();
    await dialog.getByRole("button", { name: "Посмотреть файлы" }).click();
    const rule = dialog.getByRole("checkbox", { name: /QWEN.md/ });
    await expect(rule).not.toBeChecked();
    await expect(
      dialog.getByRole("checkbox", { name: /skills\/shared/ }),
    ).toBeDisabled();
    await rule.check();
    const handover = dialog.getByRole("button", {
      name: "Передать выбранное adehq",
    });
    await expect(handover).toBeDisabled();
    await noSideScroll(page, width);
    await shot(dialog, {
      path: info.outputPath(`generator-handover-${width}.png`),
      animations: "disabled",
    });
    await dialog
      .getByRole("checkbox", {
        name: "Выбранные файлы и записи будет обновлять только adehq",
      })
      .check();
    await handover.click();
    await expect(
      dialog.getByText("Передача сохранена.", { exact: false }),
    ).toBeVisible();
    await expect(
      dialog.getByText("QWEN.md holds the Rulesync fence line"),
    ).toHaveCount(0);
    expect(await calls()).toMatchObject([
      {
        op: "account.generator.layer",
        args: { action: "add", source: "/fixture/rules" },
      },
      {
        op: "account.generator.layer",
        args: { action: "disable", source: "/fixture/rules" },
      },
      {
        op: "account.update",
        args: {
          projection: "ade",
          confirm_sole_writer: true,
          handover: { targets: [0] },
        },
      },
    ]);
  });
}

test(
  "adding the layer reports the skipped check when Node fails to download",
  { tag: "@webkit" },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await addCoreBridge(page, coreBridge, {
      project,
      accounts: accounts.map((account) =>
        account.id === personalId
          ? { ...account, projection: "external" as const }
          : account,
      ),
      epoch,
      at,
      failFirstNodeDownload: true,
    });
    await page.goto("/?section=settings&settings=accounts");
    const personal = row(
      page.locator('section.accounts-client[data-client="qwen_code"]'),
      "Qwen личный",
    );
    await personal
      .getByRole("button", { name: "Подробнее: Qwen личный" })
      .click();
    await personal
      .getByRole("button", { name: "Кто обновляет эту папку?" })
      .click();
    const dialog = personal.locator(".accounts-generator");
    await dialog.getByRole("radio", { name: "Добавить слой adehq" }).check();
    const add = dialog.getByRole("button", { name: "Добавить слой adehq" });
    const added =
      "Слой добавлен. Файлы обновятся при следующем запуске вашего Rulesync.";
    const warning =
      "adehq не смог проверить папки программ, потому что не удалось скачать Node.";
    const status = dialog.getByRole("status").filter({ hasText: added });
    await add.click();
    await expect(status).toBeVisible();
    await expect.poll(() => status.innerText()).toBe(`${added}\n${warning}`);
    await shot(status, {
      path: info.outputPath("layer-node-download-failed.png"),
    });

    await dialog.getByRole("button", { name: "Отключить слой" }).click();
    await expect(
      dialog.getByText("Слой отключён.", { exact: true }),
    ).toBeVisible();
    await add.click();
    await expect(status).toHaveText(added);
    await expect(dialog.getByText(warning, { exact: false })).toHaveCount(0);
    await shot(status, { path: info.outputPath("layer-added.png") });
  },
);

// ADE-690: their Rulesync changed before the files were written. The row leads
// to the review, and the same account is handed over once more.
test(
  "files are reviewed and handed over again after their Rulesync changed",
  { tag: "@chromium" },
  async ({ page }, info) => {
    const width = 390;
    await page.setViewportSize({ width, height: 844 });
    await addCoreBridge(page, coreBridge, {
      project,
      accounts: accounts.map((account) =>
        account.id === personalId
          ? {
              ...account,
              projection: "ade" as const,
              projection_state: {
                state: "failed" as const,
                reason: "source_changed" as const,
                paths: [],
              },
            }
          : account,
      ),
      epoch,
      at,
      handedOver: true,
    });
    await page.goto("/?section=settings&settings=accounts");
    const personal = row(
      page.locator('section.accounts-client[data-client="qwen_code"]'),
      "Qwen личный",
    );
    const line = personal.locator("[data-handover]");
    await expect(line.getByRole("status")).toHaveText(
      "Ваш источник Rulesync изменился после просмотра файлов, поэтому adehq ничего не записал в эту папку. Посмотрите файлы ещё раз и передайте их заново.",
    );
    // Another try would end the same, so it is not offered.
    await expect(line.getByRole("button")).toHaveText([
      "Посмотреть файлы заново",
    ]);
    await line.getByRole("button").click();

    const block = personal.locator(".accounts-generator");
    const before = block.getByRole("checkbox", { name: /QWEN\.md/ });
    const since = block.getByRole("checkbox", { name: /skills\/since/ });
    const confirmation = block.getByRole("checkbox", {
      name: "Выбранные файлы и записи будет обновлять только adehq",
    });
    const handover = block.getByRole("button", {
      name: "Передать выбранное adehq",
    });
    await expect(before).toBeChecked();
    await expect(before).toBeInViewport();
    await expect(since).toBeEnabled();
    await expect(since).not.toBeChecked();
    await expect(confirmation).not.toBeChecked();
    await expect(handover).toBeDisabled();
    // Who updates the folder is not asked again.
    await expect(block.getByRole("radio")).toHaveCount(0);
    await noSideScroll(page, width);
    await shot(personal, {
      path: info.outputPath("handover-review-again-390.png"),
      animations: "disabled",
    });

    await confirmation.check();
    await handover.click();
    await expect(
      block.getByText(
        "Передача сохранена. adehq записал выбранные файлы и записи.",
      ),
    ).toBeVisible();
    await expect(line).toHaveCount(0);
    const calls = await page.evaluate(() =>
      (
        window as unknown as {
          ADE_CORE_CALLS: { op: string; args: unknown }[];
        }
      ).ADE_CORE_CALLS.filter(
        ({ op }) =>
          op === "account.update" || op.startsWith("account.generator."),
      ),
    );
    expect(calls).toMatchObject([
      { op: "account.generator.get", args: { account_id: personalId } },
      { op: "account.generator.preview", args: { source: "/fixture/rules" } },
      {
        op: "account.update",
        args: {
          account_id: personalId,
          projection: "ade",
          confirm_sole_writer: true,
          handover: { targets: [0] },
        },
      },
    ]);
  },
);

// ADE-730: the line that says there is no ceiling never stands beside an old ceiling.
test(
  "a ceiling from before stands alone in the form until it is removed",
  { tag: "@chromium" },
  async ({ page }, info) => {
    // Tall, so that the whole form stands in one frame.
    await page.setViewportSize({ width: 390, height: 2600 });
    await addCoreBridge(page, coreBridge, {
      project,
      accounts: accounts.map((account) =>
        account.id === createdId
          ? {
              ...account,
              limit_ceiling_percent: 50,
              ceiling: {
                state: "unknown" as const,
                percent: null,
                window: null,
                resets_at: null,
              },
            }
          : account,
      ),
      epoch,
      at,
    });
    await page.goto("/?section=settings&settings=accounts");
    const qwen = page.locator(
      'section.accounts-client[data-client="qwen_code"]',
    );
    await menu(qwen, "Qwen рабочий");
    await qwen
      .getByRole("button", { name: "Изменить: Qwen рабочий", exact: true })
      .click();
    const form = page.locator("form.accounts-form");
    const note = form.getByText(
      "adehq не может измерить расход подписки Qwen Code, поэтому потолка здесь нет.",
    );
    const standing = form.getByText(
      "Стоит потолок 50 %. Проверить его нельзя, поэтому новые сессии не запускаются.",
    );
    const remove = form.getByRole("button", { name: "Убрать потолок" });
    await expect(standing).toBeVisible();
    await expect(remove).toBeVisible();
    await expect(note).toHaveCount(0);
    await page.evaluate(() => document.fonts.ready);
    await shot(form, {
      path: info.outputPath("ade-730-account-form-ceiling-ru-390.png"),
    });

    await remove.click();
    await expect(note).toBeVisible();
    await expect(standing).toHaveCount(0);
    await expect(remove).toHaveCount(0);
  },
);

// ADE-730: a pause ticked and unticked takes no ceiling off; only its own button does.
test(
  "the end of a pause brings a ceiling from before back",
  { tag: "@chromium" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await addCoreBridge(page, coreBridge, {
      project,
      accounts: accounts.map((account) =>
        account.id === createdId
          ? { ...account, limit_ceiling_percent: 50 }
          : account,
      ),
      epoch,
      at,
    });
    await page.goto("/?section=settings&settings=accounts");
    const qwen = page.locator(
      'section.accounts-client[data-client="qwen_code"]',
    );
    await menu(qwen, "Qwen рабочий");
    await qwen
      .getByRole("button", { name: "Изменить: Qwen рабочий", exact: true })
      .click();
    const form = page.locator("form.accounts-form");
    const standing = form.getByText(/^Стоит потолок 50/);
    const pause = form.getByRole("checkbox", {
      name: "Пауза: не запускать новые сессии.",
    });
    const save = form.getByRole("button", { name: "Сохранить", exact: true });

    await pause.check();
    await expect(save).toBeEnabled();
    await pause.uncheck();
    await expect(standing).toBeVisible();
    // Nothing differs from what is stored.
    await expect(save).toBeDisabled();

    await form.getByRole("button", { name: "Убрать потолок" }).click();
    await pause.check();
    await pause.uncheck();
    await expect(standing).toHaveCount(0);
    await expect(save).toBeEnabled();
  },
);
