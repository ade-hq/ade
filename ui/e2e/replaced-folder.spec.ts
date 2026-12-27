// ADE-667: an account whose folder was replaced (a new disk, a restored copy;
// accounts.md 1.3). «Лимиты» and «Аккаунты» name it, no green sign-in stands
// beside it, and one press takes the folder. The core is a bridge in the page.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_Project,
  Common_usage_limits_result,
  Common_UsageLimitsAccount,
} from "../src/ipc/wire.generated";

const claudeId = "01a254bc-f780-7004-8004-667000000001";
const codexId = "01a254bc-f780-7004-8004-667000000002";
const qwenId = "01a254bc-f780-7004-8004-667000000003";
const antigravityId = "01a254bc-f780-7004-8004-667000000004";
const epoch = "01a254bc-f780-7000-8000-667000000000";
const now = new Date().toISOString();
const inTwoHours = new Date(Date.now() + 7_200_000).toISOString();

const project: Common_Project = {
  id: "01a254bc-f780-7001-8001-667000000001",
  key: "fixture",
  name: "Рабочий проект",
  path: "/projects/fixture",
  canonical_path: "/projects/fixture",
  common_dir: "/projects/fixture/.git",
  default_branch: "main",
  agent_mode: "team",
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
  added_at: now,
};

function account(
  id: string,
  client: Common_Account["client"],
  label: string,
  home: Partial<Common_Account["home"]>,
  identity: string | null = null,
): Common_Account {
  const path = `/home/user/.${client}`;
  return {
    id,
    client,
    label,
    kind: "subscription",
    overage: "none",
    home: {
      path,
      canonical_path: path,
      location: "client_default",
      origin: "adopted",
      state: "ok",
      ...home,
    },
    is_default: true,
    sign_in: {
      state: "signed_in",
      source: "vendor_status",
      method: null,
      identity,
      plan: null,
      expires_at: null,
      checked_at: now,
    },
    limits: null,
    projection: "none",
    created_at: now,
    updated_at: now,
  };
}

const accounts = [
  account(claudeId, "claude_code", "Claude рабочий", { changed: true }),
  account(
    codexId,
    "codex",
    "Codex рабочий",
    { changed: true, signed_in_as: "boris@example.com" },
    "anna@example.com",
  ),
  account(qwenId, "qwen_code", "Qwen личный", { state: "missing" }),
  account(antigravityId, "antigravity", "Antigravity", {}),
];

const sources = {
  claude_code: "claude_usage_control",
  codex: "codex_app_server",
  qwen_code: "qwen_quota_error",
  antigravity: "agy_usage",
  open_code2: "open_code2_console",
} as const;

function limitsRow(
  { id, client, label }: Common_Account,
  used_percent: number,
  home?: Common_UsageLimitsAccount["home"],
): Common_UsageLimitsAccount {
  return {
    account_id: id,
    client,
    label,
    kind: "subscription",
    is_default: true,
    sign_in: "signed_in",
    // The last numbers of the former folder stay with the row.
    reading: {
      state: "fresh",
      source: sources[client],
      read_at: now,
      completeness: "complete",
      headline: "five_hour",
      windows: [
        {
          name: "five_hour",
          class: "five_hour",
          used_percent,
          reached: false,
          resets_at: inTwoHours,
          window_minutes: 300,
          ends_at: inTwoHours,
          ends_by: "reset",
          state: "current",
        },
      ],
    },
    projects: [],
    ...(home && { home }),
  };
}

const limits: Common_usage_limits_result = {
  as_of: now,
  fresh_ms: 600_000,
  next_change_at: null,
  accounts: [
    limitsRow(accounts[0]!, 34, "changed"),
    limitsRow(accounts[1]!, 58, "changed"),
    limitsRow(accounts[2]!, 12, "missing"),
    limitsRow(accounts[3]!, 21),
  ],
};

interface Bridge {
  calls: { op: string; args: unknown }[];
  /** The core refuses the next press. */
  refusing: boolean;
}

type Setup = FixtureBuild & {
  project: Common_Project;
  accounts: Common_Account[];
  limits: Common_usage_limits_result;
  epoch: string;
  now: string;
};

function coreBridge(setup: Setup) {
  const core = {
    version: setup.build,
    build: setup.build,
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.now,
  };
  const frames = {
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
      schema_version: 18,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: setup.now },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const clients = setup.accounts.map(({ client, home }) => ({
    client,
    installed: true,
    program: `/usr/local/bin/${client}`,
    version: null,
    home_variable: null,
    default_home: home.path,
    multi_account: client !== "antigravity",
    checked_at: setup.now,
  }));
  const callbacks = new Map<number, (message: unknown) => void>();
  const subscriptions = new Map<number, string[]>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const bridge: Bridge = { calls: [], refusing: false };
  /** The folder is the account's own from now on, for both pages. */
  const take = (id: string) => {
    const account = setup.accounts.find((row) => row.id === id)!;
    delete account.home.changed;
    if (account.home.signed_in_as)
      account.sign_in.identity = account.home.signed_in_as;
    delete account.home.signed_in_as;
    delete setup.limits.accounts.find((row) => row.account_id === id)!.home;
    ev += 1;
    for (const [sub, topics] of subscriptions)
      if (topics.includes("accounts"))
        send({ t: "evt", sub, ev, name: "account.updated", data: { account } });
    return { account };
  };
  const answer = (
    op: string,
    args: { account_id?: string; topics?: string[] },
  ): object | undefined => {
    switch (op) {
      case "core.status":
        return { ...status, limits: frames };
      case "events.subscribe": {
        const sub = subscriptions.size + 1;
        subscriptions.set(sub, args.topics ?? []);
        return {
          sub,
          cursor: { epoch: setup.epoch, ev },
          snapshot: {
            core: status,
            projects: [setup.project],
            terminals: [],
            operations: [],
            worktrees: [],
            accounts: setup.accounts,
          },
        };
      }
      case "terminal.list":
        return { terminals: [] };
      case "worktree.list":
        return { worktrees: [] };
      case "account.list":
        return { accounts: setup.accounts };
      case "account.detect":
        return { clients, candidates: [] };
      case "account.client_icons":
        return { icons: [] };
      case "account.check_sign_in":
        if (!bridge.refusing) return take(args.account_id!);
        bridge.refusing = false;
        return undefined;
      case "usage.limits":
        return setup.limits;
    }
  };
  Object.assign(window, {
    isTauri: true,
    ADE_BRIDGE: bridge,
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
            ) as { t: string; id: number; op: string; args: object };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts", "usage"],
                limits: frames,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t !== "req") return null;
            bridge.calls.push({ op: frame.op, args: frame.args });
            const result = answer(frame.op, frame.args);
            send({
              t: "res",
              id: frame.id,
              ev,
              ...(result
                ? { ok: true, result }
                : {
                    ok: false,
                    error: {
                      code: "unsupported",
                      message: "unsupported",
                      retryable: false,
                      admitted: false,
                      details: {},
                    },
                  }),
            });
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

async function openLimits(page: Page, width: number, height: number) {
  await page.setViewportSize({ width, height });
  await addCoreBridge(page, coreBridge, {
    project,
    accounts,
    limits,
    epoch,
    now,
  });
  await page.goto("/?section=limits");
  await expect(page.locator(".usage")).toBeVisible();
}

const limitsOf = (page: Page, id: string) =>
  page.locator(`.usage [data-account="${id}"]`);
const accountOf = (page: Page, id: string) =>
  page.locator(`li.account#account-${id}`);

const replaced = "Папку аккаунта заменили: лимиты не читаются";

test("a replaced folder is named on both pages and taken by one press", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "one browser checks the behaviour");
  await openLimits(page, 390, 844);
  const row = limitsOf(page, claudeId);
  await expect(row).toContainText(replaced);
  await expect(limitsOf(page, qwenId)).toContainText(
    "Папки аккаунта нет: лимиты не читаются",
  );
  await expect(limitsOf(page, antigravityId)).toContainText("79");
  await row.locator("[data-usage-row]").first().click();
  await expect(row.getByText("Папка аккаунта недоступна")).toBeVisible();
  // The former folder's numbers are nowhere, in the opened row too.
  await expect(row).not.toContainText(/34|66/);
  await row.getByRole("link", { name: "Открыть в «Аккаунтах»" }).click();

  const claude = accountOf(page, claudeId);
  await expect(claude).toBeFocused();
  await expect(claude.locator(".account-chip")).toHaveText("Папка заменена");
  await expect(claude).not.toContainText("Вход выполнен");
  await expect(accountOf(page, qwenId).locator(".account-chip")).toHaveText(
    "Папки нет",
  );
  // Another person is there: removing the entry is offered first.
  const codex = accountOf(page, codexId);
  await expect(codex).toContainText(
    "Сейчас в папке вошёл boris@example.com, а аккаунт записан на anna@example.com.",
  );
  await expect(codex.locator(".accounts-changed button")).toHaveText([
    "Убрать эту запись",
    "Это тот же аккаунт",
  ]);
  await codex.getByRole("button", { name: "Убрать эту запись" }).click();
  await expect(codex.getByRole("button", { name: "Да, убрать" })).toBeVisible();

  // A refused press leaves the offer, and the focus on its button.
  const same = claude.getByRole("button", { name: "Это тот же аккаунт" });
  await page.evaluate(() => {
    (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.refusing = true;
  });
  await same.click();
  await expect(claude.getByRole("alert")).toBeVisible();
  await expect(same).toBeFocused();

  await same.click();
  await expect(claude.locator(".account-chip")).toHaveText("Вход выполнен");
  await expect(claude.locator(".accounts-changed")).toHaveCount(0);
  await expect(claude).toBeFocused();
  const asked = await page.evaluate(() =>
    (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.calls.filter(
      ({ op }) => op === "account.check_sign_in",
    ),
  );
  const press = { account_id: claudeId, same_account: true };
  expect(asked.map(({ args }) => args)).toEqual([press, press]);

  await page.goBack();
  await expect(row).toContainText("66");
  await expect(row).not.toContainText(replaced);
});

test("the looks of a replaced folder, before and after the press", async ({
  page,
  browserName,
}, info) => {
  test.skip(browserName !== "webkit", "one browser draws the looks");
  for (const [width, height] of [
    [390, 844],
    [1440, 1500],
  ] as const) {
    await openLimits(page, width, height);
    const row = limitsOf(page, claudeId);
    await expect(row).toContainText(replaced);
    await row.locator("[data-usage-row]").first().click();
    const link = page.getByRole("link", { name: "Открыть в «Аккаунтах»" });
    await expect(link).toBeVisible();
    await draw(page, info, "limits-refused");
    await link.click();
    const claude = accountOf(page, claudeId);
    await expect(claude).toBeFocused();
    await draw(page, info, "accounts-refused");
    await claude.getByRole("button", { name: "Это тот же аккаунт" }).click();
    await expect(claude.locator(".account-chip")).toHaveText("Вход выполнен");
    await draw(page, info, "accounts-after");
    await page.goBack();
    await expect(row).toContainText("66");
    await draw(page, info, "limits-after");
  }
});

async function draw(page: Page, info: TestInfo, name: string) {
  await expectColumns(page);
  const { width } = page.viewportSize()!;
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
  await page.evaluate(async () => {
    await document.fonts.ready;
    // In a full page shot the sticky bar covers rows unless it is at the top.
    window.scrollTo(0, 0);
  });
  await shot(page, {
    path: info.outputPath(`replaced-folder-${name}-${width}.png`),
    fullPage: true,
    animations: "disabled",
  });
}
