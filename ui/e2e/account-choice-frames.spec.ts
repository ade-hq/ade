// ADE-946: «На каких аккаунтах работает проект», the one block of a project's settings that says
// which accounts its agents work on. The core is a bridge in the page.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import type { Args, ClientFrame, Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AccountPlan as Plan,
  Common_AdapterRole,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  accounts as fixtureAccounts,
  roles,
  teamProject,
  terminals,
} from "./support/control-core";
import { addCoreBridge, type FixtureBuild } from "./support/core-build";

const words = ru.accounts.choice;
const now = "2026-12-20T09:00:00.000Z";
const later = (hours: number) =>
  new Date(Date.parse(now) + hours * 3_600_000).toISOString();

const accountId = (index: number) =>
  `01a254bc-f780-7004-8004-94600000000${index}`;
function subscription(
  index: number,
  label: string,
  client: Common_Account["client"],
  overage: Common_Account["overage"] = "none",
): Common_Account {
  return {
    ...fixtureAccounts[0]!,
    id: accountId(index),
    label,
    client,
    overage,
    kind: "subscription",
    is_default: index < 3,
  };
}
const work = subscription(1, "Claude рабочий", "claude_code");
const studio = subscription(2, "Codex студия", "codex");
const home = subscription(3, "Claude домашний", "claude_code", "unknown");
const night = subscription(4, "Codex ночной", "codex", "possible");
const key: Common_Account = {
  ...subscription(5, "Codex по ключу", "codex"),
  kind: "api_key",
  is_default: false,
};
const few = [work, studio, home, night, key];
const many = [
  ...few.slice(0, 4),
  ...[6, 7, 8, 9].map((index) =>
    subscription(index, `Claude ${index}`, "claude_code", "unknown"),
  ),
  key,
];

type Read = Result<"account.plan.get">;
type Saved = Args<"account.plan.set">;
type Setup = FixtureBuild & {
  now: string;
  project: Common_Project;
  accounts: Common_Account[];
  roles: Common_AdapterRole[];
  terminals: Common_Terminal[];
  usage: Result<"usage.limits">;
  read: Read;
  /** What both reads answer once a limit was reset. Until then the rings are read by the clock. */
  afterReset: {
    usage: Result<"usage.limits">;
    limits: Read["limits"];
  } | null;
  oldLimit: number | null;
  /** The accounts that a project without a plan had listed. */
  oldList: Common_Account[];
  /** Agents whose account a person named. */
  byPerson: string[];
  /** The first save is done, and its answer never comes: the connection ends. */
  loseReply: boolean;
  /** Reading the choice is refused with this code, or gets no answer at all. */
  unread: { code: string; retryable: boolean } | "silent" | null;
  features: string[];
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", "ru");
  const epoch = "01a254bc-f780-7008-8006-946000000001";
  const core = {
    build: setup.build,
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.now,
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
    limits,
    store: { state: "ok" },
    git: { available: true, version: null },
    environment: { source: "inherited", warning: null, read_at: setup.now },
    projects_root: "/projects",
  };
  let read = setup.read;
  let lose = setup.loseReply;
  let accounts = setup.accounts;
  let usage = setup.usage;
  let reads = 0;
  const saves: unknown[] = [];
  Object.assign(window, { ADE_SAVED_CHOICES: saves });
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let conn = 0;
  let ev = 1;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  function send(frame: object) {
    const bytes = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(bytes.length + 1);
    message.set(bytes, 1);
    channel?.({ index: index++, message });
  }
  /** The connection ends as a dropped socket would. */
  function drop() {
    const end = encoder.encode(
      JSON.stringify({ reason: "io", detail: "dropped by the test" }),
    );
    const message = new Uint8Array(end.length + 1);
    message[0] = 0xff;
    message.set(end, 1);
    channel?.({ index: index++, message });
    channel = undefined;
  }
  // A reset is no event: the core says only when the numbers change by the clock.
  document.addEventListener("limit-resets", () => {
    usage = setup.afterReset!.usage;
    read = { ...read, limits: setup.afterReset!.limits };
  });
  document.addEventListener("other-window-saves", () => {
    read = {
      ...read,
      mode: "managed",
      revision: read.revision + 1,
      plan: { accounts: "all", auto_move: true, allowed: [], overflow: [] },
    };
    send({
      t: "evt",
      sub: 1,
      ev: ++ev,
      name: "account.updated",
      data: { account: accounts[0] },
    });
  });

  function answer({ id, op, args }: Extract<ClientFrame, { t: "req" }>) {
    const result = (value: object) =>
      send({ t: "res", id, ev, ok: true, result: value });
    switch (op) {
      case "core.status":
        return result(status);
      case "events.subscribe":
        return result({
          sub: 1,
          cursor: { epoch, ev },
          snapshot: {
            core: status,
            projects: [setup.project],
            accounts,
            operations: [],
            terminals: setup.terminals,
            worktrees: [],
            roles: setup.roles,
          },
        });
      case "project.list":
        return result({ root: "/projects", projects: [setup.project] });
      case "account.list":
        return result({ accounts });
      case "terminal.list":
        return result({ terminals: setup.terminals });
      case "role.list":
        return result({ roles: setup.roles });
      case "account.detect":
        return result({ clients: [], candidates: [] });
      case "usage.limits":
        return result({
          ...usage,
          as_of: new Date(Date.parse(usage.as_of) + reads++).toISOString(),
        });
      case "account.project.get":
        return result({
          settings: {
            project_id: setup.project.id,
            allowed: setup.oldList.map(({ id, client }) => ({
              account_id: id,
              client,
              spend_cap: null,
            })),
            auto_move: false,
            ...(setup.oldLimit === null
              ? {}
              : { limit_share_percent: setup.oldLimit }),
          },
        });
      case "account.update": {
        const change = args as Args<"account.update">;
        accounts = accounts.map((account) =>
          account.id === change.account_id
            ? { ...account, overage: change.overage ?? account.overage }
            : account,
        );
        const account = accounts.find((one) => one.id === change.account_id)!;
        send({
          t: "evt",
          sub: 1,
          ev: ++ev,
          name: "account.updated",
          data: { account },
        });
        return result({ account });
      }
      case "account.plan.get":
        if (setup.unread === "silent") return;
        if (setup.unread)
          return send({
            t: "res",
            id,
            ev,
            ok: false,
            error: {
              ...setup.unread,
              message: "Refused",
              admitted: false,
              details: {},
            },
          });
        return result(read);
      case "account.plan.preview": {
        const { role_id } = args as { role_id: string };
        const terminal = setup.terminals.find(
          (one) => one.agent?.role_id === role_id,
        );
        const bound = terminal?.accounts?.[0];
        return result({
          outcome: null,
          active: bound
            ? {
                account_id: bound.account_id,
                client: bound.client,
                chosen_by: setup.byPerson.includes(role_id) ? "person" : "plan",
              }
            : null,
          next: null,
          reason: null,
          retry_at: null,
          limits: [],
          auto_move: true,
          skipped: [],
        });
      }
      case "account.plan.set": {
        const change = args as Args<"account.plan.set">;
        saves.push(change);
        if (change.revision !== read.revision)
          return send({
            t: "res",
            id,
            ev,
            ok: false,
            error: {
              code: "conflict",
              message: "Conflict",
              retryable: true,
              admitted: false,
              details: { revision: read.revision },
            },
          });
        const plan = change.plan!;
        read = {
          ...read,
          mode: "managed",
          revision: read.revision + 1,
          // The core names the accounts of now beside «all».
          plan:
            plan.accounts === "all"
              ? {
                  ...plan,
                  allowed: accounts
                    .filter(({ kind }) => kind === "subscription")
                    .map((account) => ({
                      account_id: account.id,
                      client: account.client,
                      spend_cap: null,
                      limit_share_percent: null,
                      five_hour_share_percent: null,
                    })),
                }
              : plan,
        };
        if (lose) {
          lose = false;
          return drop();
        }
        return result(read);
      }
      default:
        return result({});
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
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "desktop_build":
            return setup.desktop;
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: ++conn };
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as ClientFrame;
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: setup.features,
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            if (frame.t === "req") answer(frame);
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

const row = (account: Common_Account, limit: number | null = null) => ({
  account_id: account.id,
  client: account.client,
  spend_cap: null,
  limit_share_percent: limit,
  five_hour_share_percent: null,
});
const list = (rows: Plan["allowed"], more: Partial<Plan> = {}): Plan => ({
  auto_move: true,
  allowed: rows,
  overflow: [],
  ...more,
});
const all: Plan = {
  accounts: "all",
  auto_move: true,
  allowed: [],
  overflow: [],
};

interface Scene {
  /** Absent: the project has no choice yet. */
  plan?: Plan;
  accounts?: Common_Account[];
  oldLimit?: number;
  oldList?: Common_Account[];
  /** The accounts of the two agents that work now. */
  working?: [Common_Account, Common_Account];
  byPerson?: boolean;
  loseReply?: boolean;
  limits?: Read["limits"];
  /** What the accounts used of their week, by id; the others have a number of their own. */
  used?: Record<string, number>;
  /** The same after a reset that no event tells of. */
  afterReset?: { used: Record<string, number>; limits: Read["limits"] };
  unread?: Setup["unread"];
  size?: { width: number; height: number };
}

const names = ["ПМ", "Разработка"] as const;
const team = roles
  .filter((role) => role.project_id === teamProject.id)
  .slice(0, 2)
  .map((role, index) => ({ ...role, title: names[index]! }));

async function prepare(page: Page, scene: Scene) {
  const accounts = scene.accounts ?? few;
  const working = scene.working ?? [work, studio];
  const source = terminals.find((one) => one.project_id === teamProject.id)!;
  const usage = (
    used: Record<string, number> = {},
    next_change_at: string | null = null,
  ) =>
    ({
      as_of: now,
      fresh_ms: 600_000,
      next_change_at,
      accounts: accounts.map(({ id, client, label, kind }, index) => ({
        account_id: id,
        client,
        label,
        kind,
        is_default: false,
        sign_in: "signed_in",
        place: "saved",
        projects: [
          {
            project_id: teamProject.id,
            name: teamProject.name,
            relations: working.some((one) => one.id === id)
              ? ["bound", "used"]
              : ["saved"],
            share: {
              attributed_percent: 17,
              limit_percent: null,
              gate: {
                state: "none",
                percent: 17,
                window: "seven_day",
                resets_at: null,
              },
            },
          },
        ],
        reading:
          kind === "api_key"
            ? { state: "none", why: "no_reading" }
            : {
                state: "fresh",
                source: "codex_app_server",
                read_at: now,
                completeness: "complete",
                headline: "seven_day",
                windows: [
                  {
                    name: "seven_day",
                    class: "week",
                    used_percent: used[id] ?? 10 + index * 7,
                    reached: false,
                    resets_at: later(90),
                    window_minutes: 10_080,
                    ends_at: later(90),
                    ends_by: "reset",
                    state: "current",
                  },
                ],
              },
      })),
    }) as Result<"usage.limits">;
  await page.setViewportSize(scene.size ?? { width: 1200, height: 900 });
  await addCoreBridge<Setup>(page, bridge, {
    now,
    project: teamProject,
    accounts,
    roles: team,
    terminals: team.map((role, index) => ({
      ...source,
      id: `01a254bc-f780-7002-8002-94600000000${index}`,
      title: role.title,
      title_user: role.title,
      state: "running",
      generation: 1,
      accounts: [
        {
          client: working[index]!.client,
          account_id: working[index]!.id,
          resolved_by: "role",
        },
      ],
      agent: {
        ...source.agent!,
        role_id: role.id,
        client: working[index]!.client,
        state: "running",
      },
    })),
    usage: usage(
      scene.used,
      scene.afterReset ? new Date(Date.parse(now) + 500).toISOString() : null,
    ),
    afterReset: scene.afterReset
      ? {
          usage: usage(scene.afterReset.used),
          limits: scene.afterReset.limits,
        }
      : null,
    read: {
      revision: scene.plan ? 3 : 0,
      mode: scene.plan ? "managed" : "legacy",
      // The core names the accounts of now beside «all».
      plan:
        scene.plan?.accounts === "all"
          ? {
              ...scene.plan,
              allowed: accounts
                .filter(({ kind }) => kind === "subscription")
                .map((account) => row(account)),
            }
          : (scene.plan ?? null),
      roles: team.map(({ id, title }) => ({ id, title })),
      limits: scene.limits ?? [],
    },
    oldLimit: scene.oldLimit ?? null,
    oldList: scene.oldList ?? [],
    byPerson: scene.byPerson ? team.map(({ id }) => id) : [],
    loseReply: scene.loseReply ?? false,
    unread: scene.unread ?? null,
    features: [
      "agents",
      "accounts",
      "account_plan",
      "account_plan_all",
      "usage",
    ],
  });
  await page.clock.setFixedTime(now);
}

async function open(page: Page, scene: Scene): Promise<Locator> {
  await prepare(page, scene);
  await page.goto(`/?project=${teamProject.id}&tab=settings`);
  const block = page.locator("#project-account-plan");
  await expect(
    block.getByRole("heading", { name: words.title, exact: true }),
  ).toBeVisible();
  await expect(block.locator("li[data-account]").first()).toBeVisible();
  return block;
}

const saves = (page: Page) =>
  page.evaluate(
    () =>
      (window as unknown as { ADE_SAVED_CHOICES: Saved[] }).ADE_SAVED_CHOICES,
  );
const tick = (block: Locator, account: Common_Account) =>
  block.getByRole("checkbox", { name: account.label, exact: true });
const save = (block: Locator) =>
  block.getByRole("button", { name: words.save, exact: true });
const mode = (block: Locator, name: string) =>
  block.getByRole("radio", { name: new RegExp(`^${name}`) });

const spareOf = (percent: number): Partial<Plan> => ({
  overflow: [
    {
      account_id: home.id,
      client: home.client,
      maximum: { window: "seven_day", max_percent: percent },
    },
  ],
});
const spareGate = (
  limit: number,
  state: "at" | "under",
  percent: number,
): Read["limits"] => [
  {
    account_id: home.id,
    gates: [
      {
        kind: "overflow_maximum",
        limit_percent: limit,
        gate: {
          state,
          percent,
          window: "seven_day",
          resets_at: later(90),
        },
        vendor_percent: null,
      },
    ],
  },
];

for (const size of [
  { width: 390, height: 844 },
  { width: 1200, height: 900 },
]) {
  const shoot = async (page: Page, path: string) => {
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await page.screenshot({ path, animations: "disabled" });
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(size.width);
  };

  test(`frames946 10-spare-over-checked ${size.width}`, async ({ page }, info) => {
    const block = await open(page, {
      accounts: [work, studio, { ...home, overage: "none" }, night, key],
      plan: list([row(work), row(studio)], spareOf(60)),
      limits: spareGate(60, "at", 84),
      used: { [home.id]: 84 },
      size,
    });
    const spare = block.locator(`li[data-account="${home.id}"]`);
    await expect(spare).toContainText(words.spareOver(60, "неделя", later(90)));
    await spare.evaluate((node) => node.scrollIntoView({ block: "center" }));
    await shoot(page, info.outputPath(`10-spare-over-checked-${size.width}.png`));
  });
}
