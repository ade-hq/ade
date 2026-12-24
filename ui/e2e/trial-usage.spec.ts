// ADE-663, a trial: the same checks with a page of their own for each width,
// and with one page that is resized.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_Project,
  Common_Terminal,
  Common_usage_limits_result,
  Common_usage_models_result,
  Common_usage_spend_result,
  Common_UsageLimitWindow,
  Common_UsageLimitsProject,
} from "../src/ipc/wire.generated";
import { atEachWidth } from "./support/widths";

const sizes = [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
] as const;

async function open(page: Page, query: string) {
  await page.goto(`/?${query}`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(page.locator(".usage")).toBeVisible();
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    // In a full page shot the sticky bar covers rows unless it is at the top.
    window.scrollTo(0, 0);
  });
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(
      `${info.project.name}-${String(width)}-usage-${name}.png`,
    ),
    fullPage: true,
    animations: "disabled",
  });
}

/** One screen of the page with `target` at its end; the wide page scrolls inside
 * the shell, so a full page shot of it stops at the first screen. */
async function captureAt(target: Locator, info: TestInfo, name: string) {
  const page = target.page();
  await page.evaluate(() => document.fonts.ready);
  await target.evaluate((element) => element.scrollIntoView({ block: "end" }));
  await expectColumns(page);
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(
      `${info.project.name}-${String(width)}-usage-${name}.png`,
    ),
    animations: "disabled",
  });
}

const opener = (row: Locator) => row.locator("[data-usage-row]").first();

// ------------------------------------------------- what the views ask for

const projectId = "01a254bc-f780-7001-8001-133000000001";

const codexId = "01a254bc-f780-7004-8004-133000000002";

const qwenId = "01a254bc-f780-7004-8004-133000000003";

const epoch = "01a254bc-f780-7000-8000-133000000000";

const now = new Date().toISOString();

const project: Common_Project = {
  id: projectId,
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

const account = (
  id: string,
  client: Common_Account["client"],
  label: string,
): Common_Account => ({
  id,
  client,
  label,
  kind: "subscription",
  overage: "none",
  home: {
    path: `/fixture/${label}`,
    canonical_path: `/fixture/${label}`,
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "configured",
    source: "credential_present",
    method: null,
    identity: null,
    plan: null,
    expires_at: null,
    checked_at: now,
  },
  limits: null,
  projection: "none",
  created_at: now,
  updated_at: now,
});

const limits: Common_usage_limits_result = {
  as_of: now,
  fresh_ms: 600_000,
  next_change_at: null,
  accounts: [
    {
      account_id: codexId,
      client: "codex",
      label: "Codex рабочий",
      kind: "subscription",
      is_default: true,
      sign_in: "configured",
      reading: { state: "none", why: "no_reading" },
      projects: [],
    },
    {
      account_id: qwenId,
      client: "qwen_code",
      label: "Qwen рабочий",
      kind: "subscription",
      is_default: true,
      sign_in: "configured",
      reading: { state: "none", why: "quota_only" },
      projects: [],
    },
  ],
};

const measures = {
  tokens: {
    input_tokens: 1200,
    cache_write_tokens: 0,
    cache_read_tokens: 0,
    output_tokens: 34,
    reasoning_tokens: 0,
  },
  counted_tokens: 1234,
  sessions: 1,
  equivalent: {
    state: "none" as const,
    amount_micros: 0,
    currency: "USD" as const,
    unpriced_tokens: 1234,
    lower_bound: false,
  },
};

const period = {
  as_of: now,
  from: new Date(Date.parse(now) - 7 * 24 * 3_600_000).toISOString(),
  to: new Date(Date.parse(now) + 3_600_000).toISOString(),
};

const coverage = { model_filter_ignored: false, clients: [] };

const spend: Omit<Common_usage_spend_result, "by" | "period"> = {
  ...period,
  total: measures,
  rows: [
    {
      ...measures,
      key: { kind: "model", client: "claude_code", model: "claude-fake" },
      rate_ids: [],
    },
  ],
  unallocated: [],
  coverage,
  rates: [],
};

const models: Omit<Common_usage_models_result, "period"> = {
  ...period,
  models: [],
  coverage,
  outcomes: { state: "unavailable", reason: "no_task_journal" },
  rates: [],
};

type Setup = {
  project: Common_Project;
  roles?: Common_AdapterRole[];
  terminals?: Common_Terminal[];
  accounts: Common_Account[];
  limits: Common_usage_limits_result;
  spend: typeof spend;
  models: typeof models;
  features: string[];
  /** The error code `usage.spend` answers with instead of a result. */
  spendError: string | null;
  /** What `usage.spend` answers for 24 hours instead. */
  day: Partial<typeof spend>;
  epoch: string;
  now: string;
} & FixtureBuild;

type Asked = { op: string; args: Record<string, unknown> };

type Bridge = {
  asked: Asked[];
  /** While true, the answers to `usage.*` wait for `release`. */
  holding: boolean;
  release: () => void;
  /** The operation whose next request is refused. */
  failing: string | null;
  emit: (topic: string, name: string, data: object) => void;
  limitsProjects: (
    accountIds: string[],
    projects: Common_UsageLimitsProject[],
  ) => void;
  qwenReading: (
    reading: Common_usage_limits_result["accounts"][number]["reading"],
    why?: Common_usage_limits_result["accounts"][number]["qwen_console_why"],
  ) => void;
};

/** The core's side of the desktop bridge, in the page before the app loads. */
function coreBridge(setup: Setup) {
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.now,
    build: setup.build,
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
    environment: { source: "inherited", warning: null, read_at: setup.now },
    git: { available: true, version: null },
    projects_root: "/projects",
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
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const refuse = (id: number, code: string) =>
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
        details: {},
      },
    });
  let held: (() => void)[] = [];
  const bridge: Bridge = {
    asked: [],
    holding: false,
    release() {
      bridge.holding = false;
      const answers = held;
      held = [];
      for (const give of answers) give();
    },
    failing: null,
    emit(topic, name, data) {
      ev += 1;
      for (const [sub, topics] of subscriptions)
        if (topics.includes(topic)) send({ t: "evt", sub, ev, name, data });
    },
    limitsProjects(accountIds, projects) {
      for (const row of setup.limits.accounts) {
        if (accountIds.includes(row.account_id)) row.projects = projects;
      }
      const hour = `${setup.limits.as_of.slice(0, 13)}:00:00.000Z`;
      bridge.emit("usage", "usage.changed", {
        first_hour: hour,
        last_hour: hour,
        account_ids: accountIds,
      });
    },
    qwenReading(reading, why) {
      const row = setup.limits.accounts.find(
        (item) => item.client === "qwen_code",
      );
      if (!row) throw new Error("Missing Qwen fixture");
      row.reading = reading;
      if (why === undefined) delete row.qwen_console_why;
      else row.qwen_console_why = why;
      bridge.emit("accounts", "account.updated", {
        account: setup.accounts.find(({ id }) => id === row.account_id),
      });
    },
  };
  type Frame = { t: string; id: number; op: string } & Pick<Asked, "args">;
  const receive = (frame: Frame) => {
    const { op, args } = frame;
    if (op.startsWith("usage.") || op === "account.read_limits")
      bridge.asked.push({ op, args });
    if (bridge.holding && op.startsWith("usage."))
      held.push(() => {
        answer(frame);
      });
    else answer(frame);
  };
  const answer = ({ id, op, args }: Frame) => {
    if (bridge.failing === op) {
      bridge.failing = null;
      return refuse(id, "internal");
    }
    switch (op) {
      case "core.status":
        return reply(id, { ...status, limits: frames });
      case "events.subscribe": {
        const sub = subscriptions.size + 1;
        subscriptions.set(sub, (args.topics as string[] | undefined) ?? []);
        return reply(id, {
          sub,
          cursor: { epoch: setup.epoch, ev },
          snapshot: {
            core: status,
            projects: [setup.project],
            terminals: setup.terminals ?? [],
            operations: [],
            worktrees: [],
            accounts: setup.accounts,
            ...(setup.roles ? { roles: setup.roles } : {}),
          },
        });
      }
      case "events.unsubscribe":
        subscriptions.set(args.sub as number, []);
        return reply(id, {});
      case "terminal.list":
        return reply(id, { terminals: setup.terminals ?? [] });
      case "worktree.list":
        return reply(id, { worktrees: [] });
      case "role.list":
        return setup.roles
          ? reply(id, { roles: setup.roles })
          : refuse(id, "unsupported");
      case "task.list":
        return reply(id, { tasks: [], next: null });
      case "mail.list":
        return reply(id, { messages: [], next: null });
      case "account.list":
        return reply(id, { accounts: setup.accounts });
      case "account.detect":
        return reply(id, { clients: [], candidates: [] });
      case "account.client_icons":
        return reply(id, { icons: [] });
      case "account.read_limits": {
        // The read brought no windows: the reading is `empty` from now on.
        const item = setup.limits.accounts.find(
          (known) => known.account_id === args.account_id,
        );
        if (
          item?.client === "codex" &&
          item.reading.state === "none" &&
          item.reading.why === "no_reading"
        )
          item.reading = {
            state: "empty",
            source: "codex_app_server",
            read_at: setup.now,
            why: "codex_no_windows",
          };
        bridge.emit("accounts", "account.updated", {
          account: setup.accounts.find((known) => known.id === args.account_id),
        });
        return reply(id, { account_id: args.account_id, limits: null });
      }
      case "usage.limits":
        return reply(id, setup.limits);
      case "usage.spend":
        return setup.spendError
          ? refuse(id, setup.spendError)
          : reply(id, {
              ...setup.spend,
              ...(args.period === "24h" ? setup.day : {}),
              by: args.by,
              period: args.period,
            });
      case "usage.models":
        return reply(id, { ...setup.models, period: args.period });
      default:
        return refuse(id, "unsupported");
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
          case "open_qwen_console":
            bridge.asked.push({ op: command, args: args as Asked["args"] });
            return null;
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as Frame;
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: setup.features,
                limits: frames,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            else if (frame.t === "req") receive(frame);
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

async function openCore(
  page: Page,
  query: string,
  setup: Partial<Omit<Setup, keyof FixtureBuild>> = {},
) {
  await addCoreBridge(page, coreBridge, {
    project,
    accounts: [
      account(codexId, "codex", "Codex рабочий"),
      account(qwenId, "qwen_code", "Qwen рабочий"),
    ],
    limits,
    spend,
    models,
    features: ["agents", "accounts", "usage"],
    spendError: null,
    day: {},
    epoch,
    now,
    ...setup,
  });
  await open(page, query);
}

function overviewWindow(
  kind: "five_hour" | "week",
  percent: number,
): Common_UsageLimitWindow {
  const minutes = kind === "five_hour" ? 300 : 10_080;
  const reset = new Date(Date.parse(now) + minutes * 30_000).toISOString();
  return {
    name: kind === "five_hour" ? "five_hour" : "seven_day",
    class: kind,
    used_percent: percent,
    reached: percent === 100,
    resets_at: reset,
    window_minutes: minutes,
    ends_at: reset,
    ends_by: "reset",
    state: "current",
  };
}

const forecastSizes = [
  ...sizes,
  { width: 1024, height: 900 },
  { width: 1200, height: 900 },
] as const;

async function expectWholeForecastWords(forecasts: Locator) {
  await expect(
    await forecasts.evaluateAll((items) =>
      items.flatMap((item) => {
        const walker = document.createTreeWalker(item, NodeFilter.SHOW_TEXT);
        const broken: string[] = [];
        const range = document.createRange();
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
          if (node.parentElement?.closest(".visually-hidden")) continue;
          for (const word of (node.textContent ?? "").matchAll(/\S+/gu)) {
            range.setStart(node, word.index);
            range.setEnd(node, word.index + word[0].length);
            if (range.getClientRects().length > 1) broken.push(word[0]);
          }
        }
        return broken;
      }),
    ),
  ).toEqual([]);
}

const parityClaudeId = "01a254bc-f780-7000-8000-133000000006";

const parityApiId = "01a254bc-f780-7000-8000-133000000004";

const unknownCodexId = "01a254bc-f780-7000-8000-133000000007";

const unknownApiId = "01a254bc-f780-7000-8000-133000000008";

const parityShotTime = "2026-12-18T13:24:17.987Z";

const parityWeekEnd = "2026-12-22T00:00:00.000Z";

function parityAccounts(): Common_usage_limits_result["accounts"] {
  const week = (percent: number) => ({
    ...overviewWindow("week", percent),
    resets_at: parityWeekEnd,
    ends_at: parityWeekEnd,
  });
  const fable = {
    ...week(0),
    name: "seven_day_scoped.1",
    model: "Fable",
  };
  return [
    {
      ...limits.accounts[0]!,
      account_id: parityClaudeId,
      client: "claude_code",
      label: "Claude",
      reading: {
        state: "fresh",
        source: "claude_usage_control",
        read_at: parityShotTime,
        completeness: "complete",
        headline: fable.name,
        windows: [fable],
      },
    },
    {
      ...limits.accounts[0]!,
      label: "Codex",
      reading: {
        state: "fresh",
        source: "codex_app_server",
        read_at: parityShotTime,
        completeness: "complete",
        headline: "seven_day",
        windows: [week(80)],
      },
      codex_credits: { balance: 635.711103, unlimited: false },
      codex_reset_grants: {
        available_count: 1,
        earliest_reported_expires_at: "2026-12-26T06:16:39.000Z",
      },
    },
    {
      ...limits.accounts[0]!,
      account_id: parityApiId,
      client: "claude_code",
      label: "API",
      kind: "api_key",
      reading: { state: "none", why: "probe_not_eligible" },
      api_grant: {
        observed_at: parityShotTime,
        expires_at: "2026-12-19T00:00:00.000Z",
        remaining_usd: 15.85,
        spent_usd: 184.14397,
        spend_usd_per_day: 8.66,
      },
    },
    {
      ...limits.accounts[0]!,
      account_id: unknownApiId,
      client: "claude_code",
      label: "API 2",
      kind: "api_key",
      is_default: false,
      reading: { state: "none", why: "probe_not_eligible" },
    },
    {
      ...limits.accounts[0]!,
      account_id: unknownCodexId,
      label: "Codex 2",
      is_default: false,
      reading: { state: "none", why: "signed_out" },
    },
  ];
}

function observation(panel: Locator, label: string) {
  return panel
    .locator(".usage-observation")
    .filter({ has: panel.page().getByText(label, { exact: true }) })
    .locator("dd");
}

const parityLabels = {
  en: {
    week: "Week (Fable)",
    credits: "Codex credits",
    resets: "Full resets",
    resetExpiry: "Full resets expire",
    budget: "Budget:",
    noData: "No data",
    remaining: "Remaining",
    spent: "Spent",
    grantExpiry: "Credits expire",
    pace: "Daily spend",
    updated: "Updated",
    other: "Other windows",
    projects: "Projects",
    signedOut: "Not signed in: limits will appear after sign-in",
  },
  ru: {
    week: "Неделя (Fable)",
    credits: "Кредиты Codex",
    resets: "Полные сбросы",
    resetExpiry: "Сбросы действуют до",
    budget: "Бюджет:",
    noData: "нет данных",
    remaining: "Осталось",
    spent: "Потрачено",
    grantExpiry: "Кредиты действуют до",
    pace: "Расход в день",
    updated: "Обновлено",
    other: "Другие окна",
    projects: "Проекты",
    signedOut: "Аккаунт не вошёл: лимиты появятся после входа",
  },
} as const;

async function openParity(
  page: Page,
  locale: keyof typeof parityLabels,
  accounts = parityAccounts(),
) {
  await page.clock.setFixedTime(new Date(parityShotTime));
  await page.addInitScript((language) => {
    localStorage.setItem("ade.ui.language.v1", language);
  }, locale);
  await openCore(page, "section=limits", {
    accounts: accounts.map((item) => ({
      ...account(item.account_id, item.client, item.label),
      kind: item.kind,
      is_default: item.is_default,
    })),
    limits: { ...limits, as_of: parityShotTime, accounts },
  });
}

async function addParityBudgets(page: Page, accountIds: string[]) {
  const projects: Common_UsageLimitsProject[] = [
    {
      project_id: projectId,
      name: project.name,
      relations: ["saved"],
      spend_cap: { amount_minor: 2500, currency: "USD", period: "week" },
    },
  ];
  await page.evaluate(
    ({ accountIds, projects }) => {
      const { ADE_BRIDGE } = window as unknown as { ADE_BRIDGE: Bridge };
      ADE_BRIDGE.limitsProjects(accountIds, projects);
    },
    { accountIds, projects },
  );
  for (const id of accountIds) {
    await expect(
      opener(page.locator(`[data-account="${id}"]`)),
    ).toHaveAttribute("aria-expanded", "false");
  }
}

test.describe("apart", () => {
  for (const viewport of forecastSizes) {
    test.describe(`at ${String(viewport.width)}px`, () => {
      test.use({ viewport, timezoneId: "UTC" });
      for (const locale of ["ru", "en"] as const) {
        test(`shows captured provider observations in ${locale}`, async ({
          page,
        }, info) => {
          const labels = parityLabels[locale];
          const shortDate = (value: string) =>
            new Intl.DateTimeFormat(locale, {
              day: "numeric",
              month: "short",
              hour: "2-digit",
              minute: "2-digit",
              hourCycle: "h23",
              timeZone: "UTC",
            }).format(new Date(value));
          const money = (value: number) =>
            new Intl.NumberFormat(locale, {
              style: "currency",
              currency: "USD",
            }).format(value);
          await openParity(page, locale);
          await expectColumns(page);
          const row = (id: string) => page.locator(`[data-account="${id}"]`);
          const codex = row(codexId);
          const claude = row(parityClaudeId);
          const api = row(parityApiId);
          const unknownApi = row(unknownApiId);
          const signedOut = row(unknownCodexId);
          await expect(claude).toContainText(labels.week);
          await expect(claude).toContainText(shortDate(parityWeekEnd));
          await expect(observation(codex, labels.credits)).toHaveText(
            /635[.,]71$/u,
          );
          await expect(observation(codex, labels.resets)).toHaveText("1");
          await expect(observation(codex, labels.resetExpiry)).toHaveText(
            shortDate("2026-12-26T06:16:39.000Z"),
          );
          await expect(observation(api, labels.remaining)).toHaveText(
            money(15.85),
          );
          await expect(observation(api, labels.spent)).toHaveText(
            money(184.14397),
          );
          await expect(observation(api, labels.grantExpiry)).toHaveText(
            shortDate("2026-12-19T00:00:00.000Z"),
          );
          await expect(observation(api, labels.pace)).toHaveText(money(8.66));
          await expect(api.locator(".usage-observation")).toHaveCount(4);
          await expect(api).toContainText(`${labels.updated} 13:24`);
          for (const staticRow of [api, unknownApi]) {
            await expect(staticRow.getByRole("button")).toHaveCount(0);
            await opener(staticRow).click();
            await expect(page.locator(".usage-account-detail")).toHaveCount(0);
          }
          await expect(observation(unknownApi, labels.budget)).toHaveText(
            labels.noData,
          );
          await expect(unknownApi.locator(".usage-observation")).toHaveCount(1);
          await expect(unknownApi).not.toContainText(
            /запустите сессию|start a session/iu,
          );
          await expect(signedOut).toContainText(labels.signedOut);
          await expect(signedOut.locator(".usage-observations")).toHaveCount(0);

          if (viewport.width === 390) {
            const list = page.locator(".usage-list");
            await expect(list.locator("h3.usage-group-line")).toHaveText([
              "Claude Code",
              "Codex",
            ]);
            const groups = list.getByRole("list");
            await expect(groups.nth(0).locator("[data-account]")).toHaveCount(
              3,
            );
            await expect(
              groups.nth(0).locator(`[data-account="${parityApiId}"]`),
            ).toHaveCount(1);
            await expect(groups.nth(1).locator("[data-account]")).toHaveCount(
              2,
            );
            await expect(
              groups.nth(1).locator(`[data-account="${codexId}"]`),
            ).toHaveCount(1);
            const status = signedOut.locator(".usage-limit-text");
            await expect(status).toHaveCSS("white-space", "normal");
            await expect(status).toHaveCSS("text-overflow", "clip");
            await expectWholeForecastWords(page.locator(".usage-limit-text"));
          } else {
            const table = page.locator(".usage-limits-table");
            await expect(table.locator(".usage-group-line th")).toHaveText([
              "Claude Code",
              "Codex",
            ]);
            const rows = table.locator("[data-account]");
            await expect(rows.nth(0)).toHaveAttribute(
              "data-account",
              parityClaudeId,
            );
            await expect(rows.nth(1)).toHaveAttribute(
              "data-account",
              parityApiId,
            );
            await expect(rows.nth(2)).toHaveAttribute(
              "data-account",
              unknownApiId,
            );
            await expect(rows.nth(3)).toHaveAttribute("data-account", codexId);
            await expect(table.getByRole("columnheader")).toHaveCount(4);
            await expect(
              table.getByRole("columnheader", { name: labels.other }),
            ).toHaveCount(0);
            await expect(
              table.getByRole("columnheader", { name: labels.projects }),
            ).toHaveCount(0);
            await expect(claude.getByRole("cell").first()).toHaveText("—");
          }
          await expectWholeForecastWords(page.locator(".usage-observations"));
          await capture(page, info, `parity-${locale}-rows`);

          const detail = page.locator(".usage-account-detail");
          await opener(claude).click();
          await expect(
            detail.locator('[data-window="seven_day_scoped.1"]'),
          ).toContainText(labels.week);
          await expectWholeForecastWords(detail.locator(".usage-window-name"));
          await captureAt(detail, info, `parity-${locale}-claude`);
          await opener(codex).click();
          await expect(detail.locator(".usage-observations")).toHaveCount(0);
          await captureAt(detail, info, `parity-${locale}-codex`);
          await addParityBudgets(page, [parityApiId, unknownApiId]);
          await opener(api).click();
          await expect(detail.locator("[data-spend-cap]")).toContainText(
            money(25),
          );
          await expect(detail).toContainText(`${labels.updated} 13:24`);
          await expect(
            detail.locator(".usage-observations, .usage-budget"),
          ).toHaveCount(0);
          await expect(detail.getByRole("button")).toHaveCount(0);
          await expect(detail).not.toContainText(
            /запустите сессию|start a session/iu,
          );
          await captureAt(detail, info, `parity-${locale}-api`);
          await opener(unknownApi).click();
          await expect(detail.locator("[data-spend-cap]")).toContainText(
            money(25),
          );
          await expect(detail).not.toContainText(labels.noData);
          await expect(detail).not.toContainText(labels.updated);
          await expect(detail.getByRole("button")).toHaveCount(0);
        });
      }
    });
  }
});

/** The widths of one page, in the order in which it takes them. */
const orders = {
  "one page from 390": [[390, 1024, 1200, 1440]],
  "one page from 1440": [[1440, 1200, 1024, 390]],
  "two pages": [[390], [1440, 1200, 1024]],
} as const;

for (const [name, pages] of Object.entries(orders))
  test.describe(name, () => {
    for (const each of pages)
      for (const locale of ["ru", "en"] as const) {
        const [width] = each;
        test.describe(`${locale} from ${String(width)}`, () => {
          test.use({
            viewport: { width, height: width === 390 ? 844 : 900 },
            timezoneId: "UTC",
          });
          test("shows captured provider observations", async ({
            page,
          }, info) => {
            const labels = parityLabels[locale];
            const shortDate = (value: string) =>
              new Intl.DateTimeFormat(locale, {
                day: "numeric",
                month: "short",
                hour: "2-digit",
                minute: "2-digit",
                hourCycle: "h23",
                timeZone: "UTC",
              }).format(new Date(value));
            const money = (value: number) =>
              new Intl.NumberFormat(locale, {
                style: "currency",
                currency: "USD",
              }).format(value);
            await openParity(page, locale);
            const row = (id: string) => page.locator(`[data-account="${id}"]`);
            const codex = row(codexId);
            const claude = row(parityClaudeId);
            const api = row(parityApiId);
            const unknownApi = row(unknownApiId);
            const signedOut = row(unknownCodexId);
            await expect(claude).toContainText(labels.week);
            await expect(claude).toContainText(shortDate(parityWeekEnd));
            await expect(observation(codex, labels.credits)).toHaveText(
              /635[.,]71$/u,
            );
            await expect(observation(codex, labels.resets)).toHaveText("1");
            await expect(observation(codex, labels.resetExpiry)).toHaveText(
              shortDate("2026-12-26T06:16:39.000Z"),
            );
            await expect(observation(api, labels.remaining)).toHaveText(
              money(15.85),
            );
            await expect(observation(api, labels.spent)).toHaveText(
              money(184.14397),
            );
            await expect(observation(api, labels.grantExpiry)).toHaveText(
              shortDate("2026-12-19T00:00:00.000Z"),
            );
            await expect(observation(api, labels.pace)).toHaveText(money(8.66));
            await expect(api.locator(".usage-observation")).toHaveCount(4);
            await expect(api).toContainText(`${labels.updated} 13:24`);
            for (const staticRow of [api, unknownApi]) {
              await expect(staticRow.getByRole("button")).toHaveCount(0);
              await opener(staticRow).click();
              await expect(page.locator(".usage-account-detail")).toHaveCount(
                0,
              );
            }
            await expect(observation(unknownApi, labels.budget)).toHaveText(
              labels.noData,
            );
            await expect(unknownApi.locator(".usage-observation")).toHaveCount(
              1,
            );
            await expect(unknownApi).not.toContainText(
              /запустите сессию|start a session/iu,
            );
            await expect(signedOut).toContainText(labels.signedOut);
            await expect(signedOut.locator(".usage-observations")).toHaveCount(
              0,
            );

            await atEachWidth(page, each, async (width) => {
              await expectColumns(page);
              if (width === 390) {
                const list = page.locator(".usage-list");
                await expect(list.locator("h3.usage-group-line")).toHaveText([
                  "Claude Code",
                  "Codex",
                ]);
                const groups = list.getByRole("list");
                await expect(
                  groups.nth(0).locator("[data-account]"),
                ).toHaveCount(3);
                await expect(
                  groups.nth(0).locator(`[data-account="${parityApiId}"]`),
                ).toHaveCount(1);
                await expect(
                  groups.nth(1).locator("[data-account]"),
                ).toHaveCount(2);
                await expect(
                  groups.nth(1).locator(`[data-account="${codexId}"]`),
                ).toHaveCount(1);
                const status = signedOut.locator(".usage-limit-text");
                await expect(status).toHaveCSS("white-space", "normal");
                await expect(status).toHaveCSS("text-overflow", "clip");
                await expectWholeForecastWords(
                  page.locator(".usage-limit-text"),
                );
              } else {
                const table = page.locator(".usage-limits-table");
                await expect(table.locator(".usage-group-line th")).toHaveText([
                  "Claude Code",
                  "Codex",
                ]);
                const rows = table.locator("[data-account]");
                await expect(rows.nth(0)).toHaveAttribute(
                  "data-account",
                  parityClaudeId,
                );
                await expect(rows.nth(1)).toHaveAttribute(
                  "data-account",
                  parityApiId,
                );
                await expect(rows.nth(2)).toHaveAttribute(
                  "data-account",
                  unknownApiId,
                );
                await expect(rows.nth(3)).toHaveAttribute(
                  "data-account",
                  codexId,
                );
                await expect(table.getByRole("columnheader")).toHaveCount(4);
                await expect(
                  table.getByRole("columnheader", { name: labels.other }),
                ).toHaveCount(0);
                await expect(
                  table.getByRole("columnheader", { name: labels.projects }),
                ).toHaveCount(0);
                await expect(claude.getByRole("cell").first()).toHaveText("—");
              }
              await expectWholeForecastWords(
                page.locator(".usage-observations"),
              );
              await capture(page, info, `parity-${locale}-rows`);
            });
            const detail = page.locator(".usage-account-detail");
            await opener(claude).click();
            await expect(
              detail.locator('[data-window="seven_day_scoped.1"]'),
            ).toContainText(labels.week);
            await atEachWidth(page, each, async () => {
              await expectWholeForecastWords(
                detail.locator(".usage-window-name"),
              );
              await captureAt(detail, info, `parity-${locale}-claude`);
            });
            await opener(codex).click();
            await expect(detail.locator(".usage-observations")).toHaveCount(0);
            await atEachWidth(page, each, async () => {
              await captureAt(detail, info, `parity-${locale}-codex`);
            });
            await addParityBudgets(page, [parityApiId, unknownApiId]);
            await opener(api).click();
            await expect(detail.locator("[data-spend-cap]")).toContainText(
              money(25),
            );
            await expect(detail).toContainText(`${labels.updated} 13:24`);
            await expect(
              detail.locator(".usage-observations, .usage-budget"),
            ).toHaveCount(0);
            await expect(detail.getByRole("button")).toHaveCount(0);
            await expect(detail).not.toContainText(
              /запустите сессию|start a session/iu,
            );
            await atEachWidth(page, each, async () => {
              await captureAt(detail, info, `parity-${locale}-api`);
            });
            await opener(unknownApi).click();
            await expect(detail.locator("[data-spend-cap]")).toContainText(
              money(25),
            );
            await expect(detail).not.toContainText(labels.noData);
            await expect(detail).not.toContainText(labels.updated);
            await expect(detail.getByRole("button")).toHaveCount(0);
          });
        });
      }
  });

/**
 * A window whose width a script reads wrong until the width changes: what a
 * component gets that takes a fixed first value and then waits for a change.
 */
function firstReading(matches: boolean) {
  const real = window.matchMedia.bind(window);
  window.matchMedia = (query) => {
    const media = real(query);
    if (query !== "(min-width: 60rem)") return media;
    let changed = false;
    media.addEventListener("change", () => (changed = true));
    return new Proxy(media, {
      get(target, name) {
        if (name === "matches" && !changed) return matches;
        const value: unknown = Reflect.get(target, name);
        return typeof value === "function" ? value.bind(target) : value;
      },
    });
  };
}

for (const [fault, matches] of [
  ["narrow", false],
  ["wide", true],
] as const)
  test.describe(`the first drawing takes the window for ${fault}`, () => {
    const check = async (page: Page, width: number) => {
      const [shown, absent] =
        width === 390
          ? [".usage-list", ".usage-limits-table"]
          : [".usage-limits-table", ".usage-list"];
      await expect(page.locator(shown!)).toBeVisible();
      await expect(page.locator(absent!)).toHaveCount(0);
    };
    const start = async (page: Page, width: number) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.addInitScript(firstReading, matches);
      await openParity(page, "ru");
      await expect(page.locator(`[data-account="${codexId}"]`)).toBeVisible();
    };
    for (const { width } of forecastSizes)
      test(`apart, ${String(width)}`, async ({ page }) => {
        await start(page, width);
        await check(page, width);
      });
    for (const [name, pages] of Object.entries(orders))
      for (const each of pages)
        test(`${name}, ${each.join(", ")}`, async ({ page }) => {
          await start(page, each[0]);
          await atEachWidth(page, each, (width) => check(page, width));
        });
  });
