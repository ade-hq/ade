// PROBE, never merged (ADE-721): frames of the limits page with an account whose client gave
// nothing new and one whose client has not answered, beside an ordinary one. The bridge is that of
// usage.spec.ts.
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
  Common_UsageLimitsProject,
  Common_UsageLimitWindow,
} from "../src/ipc/wire.generated";

const projectId = "01a254bc-f780-7001-8001-133000000001";
const codexId = "01a254bc-f780-7004-8004-133000000002";
const qwenId = "01a254bc-f780-7004-8004-133000000003";
const epoch = "01a254bc-f780-7000-8000-133000000000";
const now = "2026-12-25T08:15:00.000Z";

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

type Reading = Common_usage_limits_result["accounts"][number]["reading"];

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
  /** What the reading of an account becomes when the page has asked for it. */
  next: Record<string, Reading>;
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
        const item = setup.limits.accounts.find(
          (known) => known.account_id === args.account_id,
        );
        const next = item && setup.next[item.account_id];
        if (next) item.reading = next;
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

const ordinaryId = "01a254bc-f780-7004-8004-133000000004";
const oldId = "01a254bc-f780-7004-8004-133000000005";
const silentId = "01a254bc-f780-7004-8004-133000000006";

/** `frames` has the two sentences, `control` the same accounts without them. */
type Kind = "frames" | "control";

function usageWindow(
  kind: "five_hour" | "week",
  percent: number,
  end: string,
): Common_UsageLimitWindow {
  return {
    name: kind === "five_hour" ? "five_hour" : "seven_day",
    class: kind,
    used_percent: percent,
    reached: false,
    resets_at: end,
    window_minutes: kind === "five_hour" ? 300 : 10_080,
    ends_at: end,
    ends_by: "reset",
    state: Date.parse(end) <= Date.parse(now) ? "reset" : "current",
  };
}

type Windowed = Extract<Reading, { windows: Common_UsageLimitWindow[] }>;

const ordinary: Windowed = {
  state: "fresh",
  source: "claude_usage_control",
  read_at: "2026-12-25T08:10:00.000Z",
  completeness: "complete",
  headline: "seven_day",
  windows: [
    usageWindow("five_hour", 32, "2026-12-25T11:00:00.000Z"),
    usageWindow("week", 54, "2026-12-29T07:00:00.000Z"),
  ],
};
const old: Windowed = {
  ...ordinary,
  state: "stale",
  read_at: "2026-12-24T02:09:00.000Z",
  windows: [
    usageWindow("five_hour", 71, "2026-12-24T04:00:00.000Z"),
    usageWindow("week", 38, "2026-12-28T10:00:00.000Z"),
  ],
};

const readings = (
  kind: Kind,
): { id: string; label: string; reading: Reading }[] => [
  { id: ordinaryId, label: "Claude рабочий", reading: ordinary },
  {
    id: oldId,
    label: "Claude запасной",
    reading: kind === "frames" ? { ...old, no_new_data: true } : old,
  },
  {
    id: silentId,
    label: "Claude новый",
    reading:
      kind === "frames" ? { state: "none", why: "claude_no_answer" } : ordinary,
  },
];

function fixture(kind: Kind): Omit<Setup, keyof FixtureBuild> {
  const terminalId = "01a254bc-f780-7002-8002-133000000005";
  const role = (
    suffix: string,
    key: string,
    title: string,
    client: Common_AdapterRole["client"],
  ): Common_AdapterRole => ({
    id: `01a254bc-f780-7003-8003-13300000000${suffix}`,
    project_id: projectId,
    key,
    title,
    client,
    model: null,
    effort: null,
    worktree_id: null,
    terminal_id: null,
    session: null,
    history: [],
    state: "never_started",
    created_at: now,
    updated_at: now,
    removed_at: null,
  });
  const pm = role("6", "pm", "ПМ", "claude_code");
  const shown = readings(kind);
  const accounts = shown.map(({ id, label }, index) => ({
    ...account(id, "claude_code", label),
    is_default: index === 0,
  }));
  return {
    project: { ...project, name: "Sample Game" },
    roles: [
      { ...pm, terminal_id: terminalId, state: "ended" },
      role("7", "dev", "Разработка", "claude_code"),
      role("8", "review", "Ревью", "claude_code"),
    ],
    terminals: [
      {
        id: terminalId,
        project_id: projectId,
        worktree_id: null,
        cwd: project.path,
        shell: { program: "claude", args: [] },
        title: pm.title,
        title_user: pm.title,
        title_program: null,
        size: { cols: 80, rows: 24 },
        state: "exited",
        generation: 1,
        process: null,
        exit: null,
        survivors: "none",
        output_epoch: epoch,
        seq_head: 0,
        attached: 0,
        position: 0,
        created_at: now,
        accounts: [
          {
            client: "claude_code",
            account_id: ordinaryId,
            resolved_by: "role",
          },
        ],
        agent: {
          role_id: pm.id,
          client: pm.client,
          session_mode: "new",
          model: null,
          effort: null,
          session: {
            client: pm.client,
            id: null,
            bound_by: null,
            verification: "unverified",
            resumable: false,
          },
          state: "ended",
          state_since: now,
          idle_confirmed_at: null,
          limit: null,
          last_error: null,
          usage: null,
          notes: [],
        },
      },
    ],
    accounts,
    limits: {
      ...limits,
      accounts: shown.map(({ id, label, reading }, index) => ({
        account_id: id,
        client: "claude_code",
        label,
        kind: "subscription",
        is_default: index === 0,
        sign_in: "signed_in",
        place: "saved",
        projects: [],
        reading,
      })),
    },
    spend: { ...spend, rows: [] },
    models,
    features: ["agents", "accounts", "usage", "tasks"],
    spendError: null,
    day: {},
    epoch,
    now,
    // The ordinary account gets nothing new when a person asks for it.
    next: { [ordinaryId]: { ...ordinary, no_new_data: true } },
  };
}

const row = (page: Page, id: string) =>
  page.locator(`[data-account="${id}"]`).first();
const opener = (page: Page, id: string) =>
  row(page, id).locator("[data-usage-row]").first();

async function frame(target: Page | Locator, info: TestInfo, name: string) {
  const page = "page" in target ? target.page() : target;
  const width = String(page.viewportSize()?.width ?? 0);
  await page.evaluate(() => document.fonts.ready);
  await shot(target, {
    path: info.outputPath(`${info.project.name}-${width}-${name}.png`),
    animations: "disabled",
    ...("page" in target ? {} : { fullPage: true }),
  });
}

/** Where the parts stand, for the log of the job: x, y, width and height, and the lines of a text. */
async function tell(page: Page, info: TestInfo, name: string) {
  const parts = await page.evaluate(() => {
    const parts = [
      ".usage-limits-table thead th",
      ".usage-limit-value",
      ".usage-window-value",
      ".usage-limit-text",
      ".usage-chip",
      ".usage-limits-table td.muted",
      ".usage-account-detail",
      ".usage-facts > span",
      ".usage-read > button",
      ".ov-limit-window",
      ".ov-limit-text",
    ];
    const root = document.documentElement;
    return [
      `sideways ${String(root.scrollWidth)} of ${String(root.clientWidth)}`,
      ...parts.flatMap((part) =>
        [...document.querySelectorAll<HTMLElement>(part)]
          .filter((element) => element.getClientRects().length > 0)
          .map((element) => {
            const box = element.getBoundingClientRect();
            const range = document.createRange();
            range.selectNodeContents(element);
            const lines = new Set(
              [...range.getClientRects()].map(({ bottom }) =>
                Math.round(bottom),
              ),
            ).size;
            const at = [box.x, box.y, box.width, box.height]
              .map((side) => side.toFixed(1))
              .join(" ");
            const account = element
              .closest("[data-account]")
              ?.getAttribute("data-account")
              ?.slice(-1);
            const cut = element.scrollWidth > element.clientWidth + 1;
            const said = element.textContent.trim().replace(/\s+/gu, " ");
            return `${part} [${account ?? "-"}] ${at}, lines ${String(lines)}${cut ? ", WIDER THAN ITS BOX" : ""}: ${said.slice(0, 90)}`;
          }),
      ),
    ];
  });
  const width = String(page.viewportSize()?.width ?? 0);
  for (const part of parts)
    process.stdout.write(
      `TELL ${info.project.name} ${width} ${name}: ${part}\n`,
    );
}

const day = "Прочитано 24 дек., 02:09, новых данных нет";
const silent = "Новых данных нет: Claude Code ещё не ответил";

for (const viewport of [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
])
  for (const kind of ["frames", "control"] as const)
    test.describe(`${kind} at ${String(viewport.width)}`, () => {
      test.use({ viewport, timezoneId: "UTC" });
      test.beforeEach(async ({ page }) => {
        await page.clock.setFixedTime(new Date(now));
        await addCoreBridge(page, coreBridge, fixture(kind));
      });

      test("the limits page", async ({ page }, info) => {
        await page.goto("/?section=limits");
        await expect(page.locator(".usage")).toBeVisible();
        await expect(row(page, ordinaryId)).toContainText("54");
        if (kind === "frames")
          await expect(row(page, silentId)).toContainText(silent);
        // The page asks for the old and the silent one by itself.
        await expect(page.locator(".usage")).not.toContainText("читаю…");
        await expectColumns(page);
        await tell(page, info, `${kind} rows`);
        await frame(page, info, `limits-${kind}-1-rows`);
        const detail = page.locator(".usage-account-detail");
        for (const [id, name, said] of [
          [ordinaryId, "2-ordinary", "Прочитано 08:10"],
          [
            oldId,
            "3-old",
            kind === "frames" ? day : "Прочитано 24 дек., 02:09",
          ],
          [
            silentId,
            "4-silent",
            kind === "frames" ? silent : "Прочитано 08:10",
          ],
        ] as const) {
          await opener(page, id).click();
          await expect(detail).toHaveCount(1);
          await expect(detail).toContainText(said);
          await tell(page, info, `${kind} ${name}`);
          await frame(page, info, `limits-${kind}-${name}`);
          await opener(page, id).click();
          await expect(detail).toHaveCount(0);
        }
        if (kind === "control") return;
        // A person asks, and nothing new comes.
        await opener(page, ordinaryId).click();
        await tell(page, info, "before the press");
        await detail.getByRole("button", { name: /^Обновить/ }).click();
        await expect(detail).toContainText("Прочитано 08:10, новых данных нет");
        await tell(page, info, "after the press");
        await frame(page, info, "limits-frames-5-after-the-press");
      });

      test("the card with the rings", async ({ page }, info) => {
        await page.goto(`/?project=${projectId}`);
        const card = page.getByRole("region", { name: "Лимиты проекта" });
        await expect(card.locator("[data-account]")).toHaveCount(3);
        if (kind === "frames") await expect(card).toContainText(silent);
        await expect(card).not.toContainText("читаю…");
        await tell(page, info, `${kind} card`);
        await frame(card, info, `overview-${kind}-card`);
        await frame(page, info, `overview-${kind}-page`);
      });
    });
