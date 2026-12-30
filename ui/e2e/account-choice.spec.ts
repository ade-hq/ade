// ADE-946: «На каких аккаунтах работает проект», the one block of a project's settings that says
// which accounts its agents work on. The core is a bridge in the page.
import { writeFile } from "node:fs/promises";
import { expect, test, type Locator, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Args, ClientFrame, Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AccountPlanAutomaticAccount,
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
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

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
    sign_in: {
      ...fixtureAccounts[0]!.sign_in,
      method: client === "codex" ? "chatgpt" : "claude.ai",
    },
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
type LimitReading = Result<"account.limit_policy.get">;
type LimitWrite = Args<"account.limit_policy.set">;
type LegacyWrite = Args<"account.project.set">;
type LimitState = {
  common: LimitReading["effective"];
  commonRevision: number;
  project: LimitReading["override"];
  projectRevision: number;
};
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
  /** The old settings moved agents at a limit. */
  oldMoves: boolean;
  /** The check of a draft is answered on the event «preview-answers», with the limits it brings. */
  holdPreviews: boolean;
  /** Who chose an agent's account is answered on the event «question-answer», for one agent each. */
  holdQuestions: boolean;
  /** The save is done and told of, and its own answer is an error on the event «save-fails». */
  saveFails: boolean;
  /** Connected on the event «connects». */
  later: { account: Common_Account; usage: Result<"usage.limits"> } | null;
  /** The accounts that a project without a plan had listed. */
  oldList: Common_Account[];
  /** Agents whose account a person named. */
  byPerson: string[];
  /** The first save is done, and its answer never comes: the connection ends. */
  loseReply: boolean;
  draftReconnect?: true;
  /** Reading the choice is refused with this code, or gets no answer at all. */
  unread: { code: string; retryable: boolean } | "silent" | null;
  features: string[];
  limitPolicy?: true;
  language?: "en" | "ru";
  automaticRefusals?: Record<string, string | null>;
  cataloguePending?: string;
};

function bridge(setup: Setup) {
  localStorage.setItem("ade.ui.language.v1", setup.language ?? "ru");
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
  let cataloguePending = setup.cataloguePending;
  const saves: unknown[] = [];
  const previews: ((limits: Read["limits"]) => void)[] = [];
  const questions: (() => void)[] = [];
  let failSave = () => {};
  const seen = {
    previews,
    planReads: 0,
    ...(setup.holdQuestions ? { roleQuestions: 0 } : {}),
  };
  Object.assign(window, { ADE_SAVED_CHOICES: saves, ADE_CHOICE_SEEN: seen });
  document.addEventListener("preview-answers", (event) =>
    previews.shift()?.((event as CustomEvent<Read["limits"]>).detail),
  );
  document.addEventListener("question-answer", () => questions.shift()?.());
  document.addEventListener("save-fails", () => failSave());
  const tell = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
  const limit: LimitState = {
    common: { used_percent: 99, action: "move" },
    commonRevision: 1,
    project: null,
    projectRevision: 3,
  };
  const limitSeen = {
    offered: false,
    saves: [] as LimitWrite[],
    legacySaves: [] as LegacyWrite[],
  };
  Object.assign(window, { ADE_LIMIT_SEEN: limitSeen });

  function limitReading(project: boolean): LimitReading {
    return {
      revision: project ? limit.projectRevision : limit.commonRevision,
      default_revision: limit.commonRevision,
      override: project ? limit.project : limit.common,
      effective: project ? (limit.project ?? limit.common) : limit.common,
    };
  }

  function tellLimit(project: boolean, revision: number) {
    tell("account.limit_policy.updated", {
      project_id: project ? setup.project.id : null,
      revision,
    });
  }

  if (setup.limitPolicy)
    document.addEventListener("limit-policy-other-window", (event) => {
      const change = (
        event as CustomEvent<{
          project: boolean;
          policy: LimitReading["effective"];
          silent?: boolean;
        }>
      ).detail;
      if (change.project) {
        limit.project = change.policy;
        limit.projectRevision++;
      } else {
        limit.common = change.policy;
        limit.commonRevision++;
      }
      if (!change.silent)
        tellLimit(
          change.project,
          change.project ? limit.projectRevision : limit.commonRevision,
        );
    });

  document.addEventListener("catalogue-observed", () => {
    cataloguePending = undefined;
    tell("account.client_version.updated", {
      client: "codex",
      program: "/usr/bin/codex",
      version: "0.177.0",
    });
  });
  document.addEventListener("automatic-refusals", (event) => {
    setup.automaticRefusals = (
      event as CustomEvent<Record<string, string | null>>
    ).detail;
    tell("account.updated", { account: accounts[0] });
  });
  document.addEventListener("account-changes", () => {
    accounts = accounts.map((account, at) =>
      at === 0 ? { ...account, label: `${account.label}.` } : account,
    );
    tell("account.updated", { account: accounts[0] });
  });
  document.addEventListener("charge-reading", (event) => {
    const account = (event as CustomEvent<Common_Account>).detail;
    accounts = accounts.map((current) =>
      current.id === account.id ? account : current,
    );
    tell("account.updated", { account });
  });
  document.addEventListener("connects", () => {
    accounts = [...accounts, setup.later!.account];
    usage = setup.later!.usage;
    tell("account.added", { account: setup.later!.account });
  });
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
  let draftLinkDown = false;
  if (setup.draftReconnect) {
    document.addEventListener("settings-link-down", () => {
      draftLinkDown = true;
      drop();
    });
    document.addEventListener("settings-link-up", () => {
      draftLinkDown = false;
    });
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
      case "account.limit_policy.get":
        if (!setup.limitPolicy) throw new Error("Limit policy was not offered");
        return result(
          limitReading(
            Boolean((args as Args<"account.limit_policy.get">).project_id),
          ),
        );
      case "account.limit_policy.set": {
        if (!setup.limitPolicy) throw new Error("Limit policy was not offered");
        const change = args as LimitWrite;
        limitSeen.saves.push(change);
        const project = Boolean(change.project_id);
        const current = limitReading(project);
        if (change.expected_revision !== current.revision)
          return send({
            t: "res",
            id,
            ev,
            ok: false,
            error: {
              code: "conflict",
              message: "The subscription limit setting changed.",
              retryable: true,
              admitted: false,
              details: {
                reason: "account_limit_policy_changed",
                revision: current.revision,
              },
            },
          });
        if (project) {
          limit.project = change.policy;
          limit.projectRevision++;
        } else {
          if (!change.policy) throw new Error("The common policy is required");
          limit.common = change.policy;
          limit.commonRevision++;
        }
        const saved = limitReading(project);
        tellLimit(project, saved.revision);
        return result(saved);
      }
      case "account.project.set": {
        if (!setup.limitPolicy) return result({});
        const change = args as LegacyWrite;
        limitSeen.legacySaves.push(change);
        if (
          change.auto_move !==
          (limitReading(true).effective.action === "move")
        )
          return send({
            t: "res",
            id,
            ev,
            ok: false,
            error: {
              code: "invalid_argument",
              message: "Change switching in the subscription limit settings.",
              retryable: false,
              admitted: false,
              details: {
                pointer: "/args/auto_move",
                reason: "project_threshold_settings",
              },
            },
          });
        const settings = {
          ...change,
          limit_share_percent: change.limit_share_percent ?? undefined,
        };
        return result({ settings });
      }
      case "account.project.get":
        return result({
          settings: {
            project_id: setup.project.id,
            allowed: setup.oldList.map(({ id, client }) => ({
              account_id: id,
              client,
              spend_cap: null,
            })),
            auto_move: setup.limitPolicy
              ? limitReading(true).effective.action === "move"
              : setup.oldMoves,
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
      // The overview takes a refusal as «no numbers», while an empty answer is none of the core's.
      case "usage.spend":
      case "usage.models":
        return send({
          t: "res",
          id,
          ev,
          ok: false,
          error: {
            code: "unsupported",
            message: "Refused",
            retryable: false,
            admitted: false,
            details: {},
          },
        });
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
        seen.planReads++;
        return result(
          setup.limitPolicy && read.plan
            ? {
                ...read,
                plan: {
                  ...read.plan,
                  auto_move: limitReading(true).effective.action === "move",
                },
              }
            : read,
        );
      case "account.plan.preview": {
        const requested = args as Args<"account.plan.preview">;
        if (
          "target" in requested &&
          requested.target === "automatic_accounts"
        ) {
          const plan = requested.plan ?? read.plan;
          const ids = new Set([
            ...(plan?.allowed ?? []).map(({ account_id }) => account_id),
            ...(plan?.overflow ?? []).map(({ account_id }) => account_id),
          ]);
          const rows = accounts.flatMap(
            (account): Common_AccountPlanAutomaticAccount[] => {
              if (
                account.kind !== "subscription" ||
                account.sign_in.method === "api_key" ||
                (plan?.accounts !== "all" && !ids.has(account.id))
              )
                return [];
              const charge_note =
                account.overage === "possible"
                  ? "possible"
                  : account.sign_in.method === "oauth_token"
                    ? "token"
                    : account.client === "antigravity"
                      ? "payer_unseen"
                      : account.overage === "unknown"
                        ? "unchecked"
                        : null;
              const override = setup.automaticRefusals?.[account.id];
              const reason =
                override !== undefined
                  ? override
                  : charge_note === "payer_unseen" || charge_note === "token"
                    ? "billing_unverified"
                    : charge_note
                      ? "metered"
                      : null;
              if (account.id === cataloguePending)
                return [
                  {
                    account_id: account.id,
                    reason: null,
                    charge_note: null,
                    catalogue_pending: true,
                  },
                ];
              return [
                {
                  account_id: account.id,
                  reason,
                  charge_note: reason === null ? null : charge_note,
                },
              ];
            },
          );
          return result({
            outcome: null,
            active: null,
            next: null,
            reason: null,
            retry_at: null,
            limits: [],
            auto_move: true,
            skipped: [],
            automatic_accounts: rows,
          });
        }
        const { role_id, plan } = args as { role_id: string; plan?: Plan };
        const terminal = setup.terminals.find(
          (one) => one.agent?.role_id === role_id,
        );
        const bound = terminal?.accounts?.[0];
        const reply = (limits: Read["limits"]) =>
          result({
            outcome: null,
            active: bound
              ? {
                  account_id: bound.account_id,
                  client: bound.client,
                  chosen_by: setup.byPerson.includes(role_id)
                    ? "person"
                    : "plan",
                }
              : null,
            next: null,
            reason: null,
            retry_at: null,
            limits,
            auto_move: true,
            skipped: [],
          });
        if (plan && setup.holdPreviews) return void previews.push(reply);
        if (!plan && seen.roleQuestions !== undefined) {
          seen.roleQuestions++;
          return void questions.push(() => reply([]));
        }
        return reply([]);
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
        if (
          setup.limitPolicy &&
          change.project_id &&
          plan.auto_move !== (limitReading(true).effective.action === "move")
        )
          return send({
            t: "res",
            id,
            ev,
            ok: false,
            error: {
              code: "invalid_argument",
              message: "Change switching in the subscription limit settings.",
              retryable: false,
              admitted: false,
              details: {
                pointer: "/args/plan/auto_move",
                reason: "project_threshold_settings",
              },
            },
          });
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
        if (setup.saveFails) {
          failSave = () =>
            send({
              t: "res",
              id,
              ev,
              ok: false,
              error: {
                code: "internal",
                message: "Refused",
                retryable: true,
                admitted: true,
                details: {},
              },
            });
          return tell("account.project.updated", {
            settings: {
              project_id: setup.project.id,
              allowed: plan.allowed,
              auto_move: plan.auto_move,
            },
          });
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
            if (draftLinkDown) throw new Error("Settings fixture link is down");
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: ++conn };
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as ClientFrame;
            if (frame.t === "hello") {
              limitSeen.offered =
                frame.features?.includes("account_limit_policy") ?? false;
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: setup.features.filter(
                  (feature) =>
                    feature !== "account_limit_policy" || limitSeen.offered,
                ),
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            }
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
  oldMoves?: boolean;
  holdPreviews?: boolean;
  holdQuestions?: boolean;
  saveFails?: boolean;
  later?: Common_Account;
  oldList?: Common_Account[];
  /** The accounts of the two agents that work now. */
  working?: [Common_Account, Common_Account];
  byPerson?: boolean;
  loseReply?: boolean;
  limits?: Read["limits"];
  /** What the accounts used of their week, by id; the others have a number of their own. */
  used?: Record<string, number>;
  /** Codex accounts, by id, whose reading has the five hours by the client's own name. */
  fiveHours?: string[];
  /** The same after a reset that no event tells of. */
  afterReset?: { used: Record<string, number>; limits: Read["limits"] };
  unread?: Setup["unread"];
  automaticRefusals?: Setup["automaticRefusals"];
  cataloguePending?: string;
  size?: { width: number; height: number };
  limitPolicy?: true;
  language?: "en" | "ru";
  legacyEditor?: true;
  draftReconnect?: true;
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
    connected = accounts,
  ) =>
    ({
      as_of: now,
      fresh_ms: 600_000,
      next_change_at,
      accounts: connected.map(({ id, client, label, kind }, index) => ({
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
                  ...(scene.fiveHours?.includes(id)
                    ? [
                        {
                          name: "codex.primary",
                          class: "five_hour",
                          used_percent: 84,
                          reached: false,
                          resets_at: later(3),
                          window_minutes: 300,
                          ends_at: later(3),
                          ends_by: "reset",
                          state: "current",
                        },
                      ]
                    : []),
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
          : // For a project without a choice the core answers with its old list as a plan.
            (scene.plan ?? {
              auto_move: scene.oldMoves ?? false,
              allowed: (scene.oldList ?? []).map((account) =>
                row(account, scene.oldLimit ?? null),
              ),
              overflow: [],
            }),
      roles: team.map(({ id, title }) => ({ id, title })),
      limits: scene.limits ?? [],
    },
    oldLimit: scene.oldLimit ?? null,
    oldMoves: scene.oldMoves ?? false,
    holdPreviews: scene.holdPreviews ?? false,
    holdQuestions: scene.holdQuestions ?? false,
    saveFails: scene.saveFails ?? false,
    later: scene.later
      ? {
          account: scene.later,
          usage: usage(scene.used, null, [...accounts, scene.later]),
        }
      : null,
    oldList: scene.oldList ?? [],
    byPerson: scene.byPerson ? team.map(({ id }) => id) : [],
    loseReply: scene.loseReply ?? false,
    unread: scene.unread ?? null,
    ...(scene.automaticRefusals
      ? { automaticRefusals: scene.automaticRefusals }
      : {}),
    ...(scene.cataloguePending
      ? { cataloguePending: scene.cataloguePending }
      : {}),
    features: [
      "agents",
      "accounts",
      ...(scene.legacyEditor ? [] : ["account_plan", "account_plan_all"]),
      ...(scene.limitPolicy ? ["account_limit_policy"] : []),
      "usage",
    ],
    ...(scene.limitPolicy ? { limitPolicy: scene.limitPolicy } : {}),
    ...(scene.language ? { language: scene.language } : {}),
    ...(scene.draftReconnect ? { draftReconnect: scene.draftReconnect } : {}),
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

test("@chromium a project without a choice shows the new block alone, and its old limit goes on", async ({
  page,
}) => {
  const block = await open(page, { oldLimit: 40 });
  await expect(page.locator(".project-accounts")).toHaveCount(0);
  await expect(page.locator(".account-plan")).toHaveCount(1);
  await expect(block.getByRole("spinbutton")).toHaveCount(0);
  await expect(block).toContainText(words.now);
  await expect(block).toContainText(words.nowLimit(40));
  await expect(block.getByRole("radio")).toHaveCount(0);
  await expect(save(block)).toHaveCount(0);

  await block.getByRole("button", { name: words.toChosen }).click();
  await expect(mode(block, words.chosen)).toBeChecked();
  await expect(mode(block, words.chosen)).toBeFocused();
  // Agents do not move yet; the switch is on for what the save will bring.
  await expect(block.getByRole("switch")).toBeChecked();
  // What the switch does now stands before what it will do.
  await expect(
    block.locator(".settings-switch-text .muted").first(),
  ).toHaveText(words.moveUnsaved);
  // The list starts with the accounts where the agents work, so nobody stops.
  await expect(block.getByRole("checkbox", { checked: true })).toHaveCount(2);
  await expect(tick(block, work)).toBeChecked();
  await expect(tick(block, studio)).toBeChecked();
  await expect(block).not.toContainText(
    /остановятся|законч[аи]т ход|в конце хода/i,
  );
  await tick(block, home).check();
  await expect(
    block.getByText(words.limitIs(40, "неделя"), { exact: true }),
  ).toHaveCount(3);
  await save(block).click();
  await expect(block.getByText(words.saved, { exact: true })).toBeVisible();
  await expect(block.getByText(words.moveUnsaved)).toHaveCount(0);
  expect(await saves(page)).toEqual([
    {
      project_id: teamProject.id,
      revision: 0,
      plan: list([row(work, 40), row(studio, 40), row(home, 40)]),
    },
  ]);
});

test("@chromium the accounts and the order of the old list stand in the new block and go into the choice", async ({
  page,
}) => {
  const block = await open(page, {
    oldList: [night, key, work],
    oldLimit: 40,
  });
  await expect(page.locator(".project-accounts")).toHaveCount(0);
  await expect(block).toContainText(
    words.nowListed([night.label, key.label, work.label], false),
  );
  const ids = () =>
    block
      .locator("li[data-account]")
      .evaluateAll((rows) =>
        rows.map((row) => (row as HTMLElement).dataset.account),
      );
  expect((await ids()).slice(0, 2)).toEqual([night.id, work.id]);
  await block.getByRole("button", { name: words.toChosen }).click();
  // The other agent works on an account that the list did not name.
  const chosen = [night, key, work, studio];
  await expect(block.getByRole("checkbox", { checked: true })).toHaveCount(4);
  expect((await ids()).slice(0, 4)).toEqual(chosen.map(({ id }) => id));
  await save(block).click();
  await expect(block.getByText(words.saved, { exact: true })).toBeVisible();
  expect(await saves(page)).toEqual([
    {
      project_id: teamProject.id,
      revision: 0,
      plan: list([row(night, 40), row(key), row(work, 40), row(studio, 40)]),
    },
  ]);
});

test("@chromium all subscriptions are saved without lists, after the old limit is named", async ({
  page,
}) => {
  const block = await open(page, { oldLimit: 40, accounts: many });
  await block.getByRole("button", { name: words.toAll }).click();
  await expect(block).toContainText(words.limitEnds(40));
  await expect(block.getByRole("checkbox")).toHaveCount(0);
  // Two agents work, so their accounts are in sight and the others behind the button.
  await expect(block.locator("li[data-account]:visible")).toHaveCount(3);
  const more = block.getByRole("button", { name: words.showAll(8) });
  await more.click();
  await expect(block.locator("li[data-account]:visible")).toHaveCount(9);
  await expect(block.getByRole("heading", { name: words.keys })).toBeVisible();
  await save(block).click();
  await expect(block.getByText(words.savedAll, { exact: true })).toBeVisible();
  expect(await saves(page)).toEqual([
    { project_id: teamProject.id, revision: 0, plan: all },
  ]);
  // What the core sends back with the accounts of now is the same choice.
  await expect(save(block)).toHaveCount(0);
  await expect(mode(block, words.all)).toBeChecked();
});

test("@webkit who loses the account stays in sight beside «Сохранить» in a small window", async ({
  page,
}) => {
  const block = await open(page, {
    plan: list([row(work), row(studio)]),
    accounts: many,
    size: { width: 800, height: 600 },
  });
  await tick(block, studio).uncheck();
  await expect(tick(block, studio)).toBeInViewport();
  // The other ticked account has room for the agent, by its own state.
  const warning = block.getByText(words.moves(["Разработка"]), { exact: true });
  await expect(warning).toBeInViewport({ ratio: 1 });
  await expect(block.getByText(words.unticked([studio.label]))).toBeInViewport({
    ratio: 1,
  });
  await expect(save(block)).toBeInViewport({ ratio: 1 });
  await block.getByRole("switch").uncheck();
  await expect(
    block.getByText(words.stops(["Разработка"]), { exact: true }),
  ).toBeInViewport({ ratio: 1 });
  await tick(block, work).uncheck();
  await expect(block.getByText(words.nobody)).toBeInViewport({ ratio: 1 });
  await expect(save(block)).toBeDisabled();
  await block.getByRole("button", { name: words.cancel, exact: true }).click();
  await expect(tick(block, work)).toBeChecked();
  await expect(save(block)).toHaveCount(0);
});

test("@chromium an agent on a paid key keeps it only where a person named it", async ({
  page,
}) => {
  const byPerson = await open(page, {
    plan: list([row(work)]),
    working: [work, key],
    byPerson: true,
  });
  await mode(byPerson, words.all).check();
  await expect(save(byPerson)).toBeEnabled();
  await expect(byPerson).not.toContainText(
    /остановятся|законч[аи]т ход|в конце хода/i,
  );
  await byPerson
    .getByRole("button", { name: words.cancel, exact: true })
    .click();
  // The list held the key, and «все подписки» does not.
  await tick(byPerson, key).check();
  await save(byPerson).click();
  await expect(byPerson.getByText(words.saved, { exact: true })).toBeVisible();
  await mode(byPerson, words.all).check();
  await expect(byPerson).toContainText(words.movesAll(["Разработка"]));
  await expect(byPerson).toContainText(words.keyLeft([key.label]));
});

test("@chromium one line over the list asks about extra charges, and the answers end it", async ({
  page,
}) => {
  const block = await open(page, { plan: all, accounts: [work, studio, home] });
  const line = block.getByText(words.few(2, 3), { exact: true });
  await expect(line).toBeVisible();
  await block
    .getByRole("button", { name: ru.accounts.extraCharges.check, exact: true })
    .click();
  const dialog = page.getByRole("dialog");
  await dialog
    .getByRole("group", { name: home.label })
    .getByRole("radio", { name: ru.accounts.extraCharges.answers.none })
    .check();
  await dialog
    .getByRole("button", { name: ru.accounts.extraCharges.save })
    .click();
  await expect(dialog).toBeHidden();
  await expect(line).toHaveCount(0);
  await expect(block).not.toContainText(words.unchecked);
});

// ADE-946: an answer about extra charges does not make adehq take a token, so it has its own reason.
test("@chromium the line over the list tells a token from an account that nobody checked", async ({
  page,
}, info) => {
  const token: Common_Account = {
    ...home,
    id: accountId(6),
    label: "Claude по токену",
    sign_in: { ...home.sign_in, method: "oauth_token" },
  };
  const block = await open(page, {
    plan: all,
    accounts: [studio, home, token],
    working: [studio, home],
  });
  const line = block.locator(".account-choice-few");
  const check = line.getByRole("button", {
    name: ru.accounts.extraCharges.check,
    exact: true,
  });
  const why =
    "Аккаунт «Claude по токену» подключён по токену, и adehq не видит, чья это подписка.";
  await expect(line.locator("p")).toHaveText(
    `adehq сам выбирает только 1 из 3 аккаунтов. Ещё на одном не проверено, возможна ли доплата после лимита. ${why}`,
  );
  const row = block.locator(`li[data-account="${token.id}"]`);
  await expect(row).toContainText(words.byToken);
  await expect(row).not.toContainText(words.unchecked);
  await line.scrollIntoViewIfNeeded();
  await shot(page, { path: info.outputPath("token-line-each.png") });

  await check.click();
  const dialog = page.getByRole("dialog");
  for (const { label } of [home, token])
    await dialog
      .getByRole("group", { name: label })
      .getByRole("radio", { name: ru.accounts.extraCharges.answers.none })
      .check();
  await dialog
    .getByRole("button", { name: ru.accounts.extraCharges.save })
    .click();
  await expect(dialog).toBeHidden();
  await expect(line.locator("p")).toHaveText(
    `adehq сам выбирает только 2 из 3 аккаунтов. ${why}`,
  );
  await expect(check).toHaveCount(0);
  await expect(block).not.toContainText("не проверено");
  await expect(row).toContainText(words.byToken);
  await line.scrollIntoViewIfNeeded();
  await shot(page, { path: info.outputPath("token-line-two.png") });
});

// ADE-946: Antigravity never shows who pays, so an answer about extra charges changes nothing there.
test("@chromium the choice tells of a program that never shows who pays, and of a sign-in with a key", async ({
  page,
}, info) => {
  const free = subscription(6, "Google", "antigravity");
  const byKey: Common_Account = {
    ...subscription(7, "Claude с ключом", "claude_code"),
    sign_in: { ...work.sign_in, method: "api_key" },
  };
  const block = await open(page, {
    plan: all,
    accounts: [studio, home, free, byKey],
    working: [studio, home],
  });
  const line = block.locator(".account-choice-few");
  const why = "Не удалось подтвердить подписку Antigravity.";
  await expect(line.locator("p")).toHaveText(
    `adehq сам выбирает только 1 из 3 аккаунтов. Ещё на одном не проверено, возможна ли доплата после лимита. ${why}`,
  );
  await expect(block.locator(`li[data-account="${free.id}"]`)).toContainText(
    "Не удалось подтвердить подписку Antigravity.",
  );
  await expect(block.locator(`li[data-account="${byKey.id}"]`)).toContainText(
    "adehq не берёт его сам: вход выполнен по платному ключу.",
  );
  await line.scrollIntoViewIfNeeded();
  await shot(page, { path: info.outputPath("unseen-payer-line.png") });
  await block
    .locator(`li[data-account="${byKey.id}"]`)
    .scrollIntoViewIfNeeded();
  await shot(page, { path: info.outputPath("unseen-payer-rows.png") });

  const check = line.getByRole("button", {
    name: ru.accounts.extraCharges.check,
    exact: true,
  });
  await check.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText(why);
  await expect(dialog).toContainText(ru.accounts.extraCharges.promise);
  await shot(page, { path: info.outputPath("unseen-payer-dialog.png") });
  await dialog
    .getByRole("group", { name: home.label })
    .getByRole("radio", { name: ru.accounts.extraCharges.answers.none })
    .check();
  await dialog
    .getByRole("button", { name: ru.accounts.extraCharges.save })
    .click();
  await expect(dialog).toBeHidden();
  await expect(line.locator("p")).toHaveText(
    `adehq сам выбирает только 2 из 3 аккаунтов. ${why}`,
  );
  await expect(check).toHaveCount(0);
});

test("@chromium the account count and the refused row use the core decision", async ({
  page,
}) => {
  const block = await open(page, {
    plan: all,
    accounts: [work, studio],
    automaticRefusals: { [studio.id]: "billing_unverified" },
  });
  await expect(block.locator(".account-choice-few p")).toHaveText(
    "adehq сам выбирает только 1 из 2 аккаунтов.",
  );
  await expect(block.locator(`li[data-account="${studio.id}"]`)).toContainText(
    ru.accounts.plan.billing,
  );
});

test("ADE-1022 r3 waits to count a cold Codex catalogue until the core observes its version", async ({
  page,
}, info) => {
  const block = await open(page, {
    size: { width: 1200, height: 900 },
    plan: list([row(work), row(studio), row(home)]),
    accounts: [work, studio, home],
    cataloguePending: studio.id,
    automaticRefusals: { [home.id]: "billing_unverified" },
  });
  const studioRow = block.locator(`li[data-account="${studio.id}"]`);
  const summary = block.locator(".account-choice-few p");
  await expect(
    block.getByRole("button", { name: ru.accounts.extraCharges.check }),
  ).toBeVisible();
  await expect(
    block.getByText(ru.accounts.extraCharges.title, { exact: true }),
  ).toBeVisible();
  await expect(
    summary,
    "the count must wait for the cold catalogue",
  ).toHaveCount(0);
  await expect(studioRow).not.toContainText(ru.accounts.plan.noModel);
  await expect(block).not.toContainText(words.nowhere);
  await expect(block).not.toContainText(words.moveHint);
  if (info.project.name === "chromium")
    await shot(block, {
      path: info.outputPath("ade-1022-ru-cold-catalogue.png"),
    });

  await event(page, "catalogue-observed");
  await expect(summary).toContainText(
    "adehq сам выбирает только 2 из 3 аккаунтов.",
  );
  await expect(block).toContainText(words.moveHint);
  await expect(studioRow).not.toContainText(ru.accounts.plan.noModel);
});

test("ADE-1022 r3 keeps the spare line and counts the spare for moves", async ({
  page,
}, info) => {
  const block = await open(page, {
    size: { width: 1200, height: 900 },
    plan: list([row(work)], {
      overflow: [
        { account_id: studio.id, client: studio.client, maximum: null },
      ],
    }),
    accounts: [work, studio],
  });
  const spare = block.locator(`li[data-account="${studio.id}"]`);
  await expect(spare).toContainText(words.spareNote);
  await expect(block).toContainText(words.moveHint);
  await expect(block.locator(".account-choice-few p")).toHaveCount(0);
  if (info.project.name === "chromium")
    await shot(block, {
      path: info.outputPath("ade-1022-ru-main-and-spare.png"),
    });

  await page.evaluate(
    (accountId) =>
      document.dispatchEvent(
        new CustomEvent("automatic-refusals", {
          detail: { [accountId]: "billing_unverified" },
        }),
      ),
    studio.id,
  );
  await expect(spare).toContainText(ru.accounts.plan.billing);
  await expect(
    block,
    "the move hint must follow the core's spare refusal",
  ).toContainText(words.nowhere);
});

test("ADE-1022 r3 shows a project pause alongside the charge note and check button", async ({
  page,
}) => {
  const block = await open(page, {
    plan: list([row(home)]),
    accounts: [home],
    automaticRefusals: { [home.id]: "project_paused" },
  });
  const unchecked = block.locator(`li[data-account="${home.id}"]`);
  await expect(unchecked, "the row must show the project pause").toContainText(
    ru.accounts.plan.paused,
  );
  await expect(unchecked).toContainText(words.unchecked);
  const check = block.getByRole("button", {
    name: ru.accounts.extraCharges.check,
  });
  await expect(check).toBeEnabled();
  await expect(
    block.getByText(ru.accounts.extraCharges.title, { exact: true }),
  ).toBeVisible();
  await check.click();
  await expect(page.getByRole("dialog")).toBeVisible();
});

test("ADE-1022 r3 uses a known row reason and omits an unmapped one", async ({
  page,
}) => {
  const block = await open(page, {
    plan: list([row(work), row(studio)]),
    accounts: [work, studio],
    automaticRefusals: {
      [work.id]: "home_changed",
      [studio.id]: "future_reason",
    },
  });
  await expect(block.locator(`li[data-account="${work.id}"]`)).toContainText(
    "Папка аккаунта заменена",
  );
  await expect(block.locator(".account-choice-few p")).toHaveText(
    ru.accounts.plan.noCandidate,
  );
  await expect(
    block.locator(`li[data-account="${studio.id}"]`),
  ).not.toContainText(ru.accounts.plan.noCandidate);
});

test("@chromium @nightly-webkit ADE-1022 r4 a paused project omits the auto-move hint", async ({
  page,
}) => {
  const block = await open(page, {
    plan: list([row(work), row(studio)]),
    accounts: [work, studio],
    automaticRefusals: {
      [work.id]: "project_paused",
      [studio.id]: "project_paused",
    },
  });
  await expect(block.getByRole("switch")).toBeChecked();
  await expect(
    block.getByText(ru.accounts.plan.paused, { exact: true }),
  ).toHaveCount(2);
  await expect(
    block,
    "a paused plan must not say there is nowhere to move",
  ).not.toContainText(words.nowhere);
  await expect(
    block.locator(".settings-switch-text > .muted:empty"),
  ).toHaveCount(0);

  await block.getByRole("switch").uncheck();
  await block
    .getByText(ru.accounts.plan.paused, { exact: true })
    .nth(1)
    .waitFor();
  await expect(block).toContainText(words.moveOff);
});

test("@chromium @nightly-webkit ADE-1022 r4 the new-project template saves account selections without a move switch", async ({
  page,
}) => {
  await prepare(page, {
    plan: list([row(work), row(studio)]),
    accounts: [work, studio],
  });
  await page.goto("/?section=settings&settings=accounts");
  const block = page.getByRole("region", {
    name: words.template,
    exact: true,
  });
  await expect(tick(block, work)).toBeChecked();
  await expect(tick(block, studio)).toBeChecked();
  await expect(block.getByRole("switch", { includeHidden: true })).toHaveCount(
    0,
  );
  await expect(block).not.toContainText(words.moveHint);

  await tick(block, studio).uncheck();
  await save(block).click();
  await expect(block.getByRole("status")).toHaveText(words.saved);
  await expect(tick(block, work)).toBeChecked();
  await expect(tick(block, studio)).not.toBeChecked();
  expect(await saves(page)).toEqual([{ revision: 3, plan: list([row(work)]) }]);
});

test("@chromium @nightly-webkit ADE-1022 r4 stale limits only hide the move hint when they could change it", async ({
  page,
}) => {
  const stale = subscription(6, "Codex с устаревшим лимитом", "codex");
  const block = await open(page, {
    plan: list([row(work), row(studio), row(stale)]),
    accounts: [work, studio, stale],
    automaticRefusals: { [stale.id]: "limits_unknown" },
  });
  const staleRow = block.locator(`li[data-account="${stale.id}"]`);
  await expect(staleRow).toContainText(ru.accounts.plan.limitsUnknown);
  await expect(block).toContainText(words.moveHint);

  await tick(block, work).uncheck();
  await expect(block.locator(".account-choice-few p")).toHaveText(
    "adehq сам выбирает только 1 из 2 аккаунтов.",
  );
  await expect(
    block,
    "an unknown second reading must not imply nowhere to move",
  ).not.toContainText(words.nowhere);
  await expect(block).not.toContainText(words.moveHint);
  await expect(staleRow).toContainText(ru.accounts.plan.limitsUnknown);
});

const seen = (page: Page) =>
  page.evaluate(() => {
    const { previews, planReads } = (
      window as unknown as {
        ADE_CHOICE_SEEN: { previews: unknown[]; planReads: number };
      }
    ).ADE_CHOICE_SEEN;
    return { waiting: previews.length, planReads };
  });
const event = (page: Page, name: string, detail?: Read["limits"]) =>
  page.evaluate(
    ([type, data]) =>
      document.dispatchEvent(new CustomEvent(type, { detail: data })),
    [name, detail] as const,
  );
const orderOf = (block: Locator) =>
  block
    .locator("li[data-account]:visible")
    .evaluateAll((rows) =>
      rows.map((one) => (one as HTMLElement).dataset.account),
    );

test("@chromium an old project that moved agents turns the move on with its first choice", async ({
  page,
}, info) => {
  const block = await open(page, {
    oldLimit: 40,
    oldList: [work],
    oldMoves: true,
  });
  await expect(block).toContainText(words.nowListed([work.label], false));
  await block
    .getByRole("button", { name: words.toAll })
    .scrollIntoViewIfNeeded();
  await shot(page, { path: info.outputPath("old-project-before.png") });
  await block.getByRole("button", { name: words.toAll }).click();
  // With one account there was nowhere to move.
  await expect(block.getByRole("switch")).toBeChecked();
  await expect(block.getByText(words.moveUnsaved)).toBeVisible();
  await expect(block).toContainText(words.moveHint);
  await shot(page, { path: info.outputPath("old-project-after.png") });
  await save(block).click();
  await expect(block.getByText(words.savedAll, { exact: true })).toBeVisible();
  expect((await saves(page))[0]?.plan).toEqual(all);
});

test("@chromium a list names an agent outside it also where a person chose its account", async ({
  page,
}, info) => {
  const block = await open(page, {
    plan: all,
    working: [work, key],
    byPerson: true,
  });
  await mode(block, words.chosen).check();
  await tick(block, key).uncheck();
  const warning = block.locator(".account-choice-warning");
  await expect(warning).toContainText(words.moves(["Разработка"]));
  await expect(warning).toContainText(words.unticked([key.label]));
  await shot(page, { path: info.outputPath("placed-by-hand.png") });
});

test("@chromium who leaves is not said in part while the core is asked", async ({
  page,
}) => {
  const other: Common_Account = {
    ...key,
    id: accountId(6),
    label: "Второй ключ",
  };
  // The saved list holds the account of neither agent, so the core is asked about both.
  const block = await open(page, {
    plan: list([row(work)], { auto_move: false }),
    accounts: [work, studio, key, other],
    working: [key, other],
    holdQuestions: true,
  });
  const questionsBeforeEdit = await page.evaluate(
    () =>
      (window as unknown as { ADE_CHOICE_SEEN: { roleQuestions?: number } })
        .ADE_CHOICE_SEEN.roleQuestions,
  );
  expect(questionsBeforeEdit).toBe(0);
  await mode(block, words.all).check();
  await block.getByRole("switch").check();
  await expect(save(block)).toBeVisible();
  await expect(
    block.getByText(ru.accounts.plan.checking, { exact: true }),
  ).toBeVisible();
  const warning = block.locator(".account-choice-warning");
  await expect(warning).toHaveCount(0);
  await event(page, "question-answer");
  // The core speaks in order: once the page shows this change, it has the answer before it too.
  await event(page, "account-changes");
  await expect(block).toContainText(`${work.label}.`);
  await expect(warning).toHaveCount(0);
  await expect(
    block.getByText(ru.accounts.plan.checking, { exact: true }),
  ).toBeVisible();
  await event(page, "question-answer");
  await expect(warning).toContainText(words.movesAll(["Разработка", "ПМ"]));
});

test("@chromium who leaves waits for both agents when automatic moves are already on", async ({
  page,
}) => {
  const other: Common_Account = {
    ...key,
    id: accountId(6),
    label: "Второй ключ",
  };
  const block = await open(page, {
    plan: list([row(work)], { auto_move: true }),
    accounts: [work, studio, key, other],
    working: [key, other],
    holdQuestions: true,
  });
  await mode(block, words.all).check();
  await expect(
    block.getByText(ru.accounts.plan.checking, { exact: true }),
  ).toBeVisible();
  const warning = block.locator(".account-choice-warning");
  await expect(warning).toHaveCount(0);
  await event(page, "question-answer");
  await event(page, "account-changes");
  await expect(block).toContainText(`${work.label}.`);
  await expect(warning).toHaveCount(0);
  await event(page, "question-answer");
  await event(page, "question-answer");
  await expect(warning).toContainText(words.movesAll(["Разработка", "ПМ"]));
});

test("@chromium all subscriptions stand in the order in which adehq takes them", async ({
  page,
}) => {
  const older: Common_Account = { ...work, is_default: false };
  const main: Common_Account = { ...home, overage: "none", is_default: true };
  const block = await open(page, {
    accounts: [older, studio, main],
    plan: list([row(older), row(main), row(studio)]),
  });
  expect(await orderOf(block)).toEqual([older.id, main.id, studio.id]);
  await mode(block, words.all).check();
  await expect
    .poll(() => orderOf(block))
    .toEqual([studio.id, main.id, older.id]);
});

/** The reset is told by the page's own clock, so it is left out here. */
const overFiveHours = words.spareOver(60, "5 часов", null).replace(/\.$/, "");

/** A spare account past its week limit, and a draft that counts the five hours there. */
async function otherWindow(page: Page, size?: Scene["size"]) {
  const checked: Common_Account = {
    ...home,
    overage: "none",
    limits: {
      source: "claude_usage_control",
      read_at: now,
      verdict: "room",
      windows: [
        {
          name: "seven_day",
          used_percent: 84,
          resets_at: later(90),
          window_minutes: 10_080,
          reached: false,
        },
        {
          name: "five_hour",
          used_percent: 84,
          resets_at: later(3),
          window_minutes: 300,
          reached: false,
        },
      ],
    },
  };
  const limits = spareGate(60, "at", 84);
  limits[0]!.gates.push({
    kind: "ceiling",
    limit_percent: 80,
    gate: {
      state: "at",
      percent: 84,
      window: "seven_day",
      resets_at: later(90),
    },
    vendor_percent: null,
  });
  const block = await open(page, {
    accounts: [work, studio, checked],
    plan: list([row(work), row(studio)], spareOf(60)),
    limits,
    used: { [home.id]: 84 },
    holdPreviews: true,
    ...(size ? { size } : {}),
  });
  const spare = block.locator(`li[data-account="${home.id}"]`);
  await expect(spare).toContainText(words.spareOver(60, "неделя", later(90)));
  await spare.getByRole("button", { name: words.setLimit }).click();
  const height = () =>
    spare.evaluate((one) => one.getBoundingClientRect().height);
  /** The space under the lowest thing in the row. */
  const under = () =>
    spare.evaluate((one) =>
      Math.round(
        one.getBoundingClientRect().bottom -
          Math.max(
            ...[...one.querySelectorAll("*")].map(
              (part) => part.getBoundingClientRect().bottom,
            ),
          ),
      ),
    );
  const space = await under();
  // The account's own ceiling does not change with the draft, and the lines keep their places.
  const ceiling = ru.accounts.gate.ceilingReached(80, later(90));
  // Looked at in every frame from before the press, so a line that is gone for a moment is seen too.
  await spare.evaluate(
    (one, texts) => {
      const places: string[] = [];
      Object.assign(window, { ADE_LINE_PLACES: places });
      const look = () => {
        const tops = texts.map((text) => {
          const line = [...one.querySelectorAll("p")].find(
            ({ textContent }) => textContent === text,
          );
          return line
            ? line.getBoundingClientRect().top - one.getBoundingClientRect().top
            : null;
        });
        const seen = JSON.stringify(tops);
        if (places.at(-1) !== seen) places.push(seen);
        requestAnimationFrame(look);
      };
      look();
    },
    [ceiling, words.spareNote],
  );
  const places = () =>
    page.evaluate(() =>
      (
        window as unknown as { ADE_LINE_PLACES: string[] }
      ).ADE_LINE_PLACES.slice(),
    );
  const stood = await places();
  expect(stood).toHaveLength(1);
  expect(stood[0]).not.toContain("null");
  const before = await height();
  await spare.getByRole("combobox", { name: ru.accounts.plan.window }).click();
  await page.getByRole("option", { name: "5 часов" }).click();
  await expect(spare).toContainText(words.spareIs(60, "5 часов"));
  const [answered] = spareGate(60, "at", 84);
  const gate = answered!.gates[0]!;
  return {
    block,
    spare,
    height,
    before,
    under,
    space,
    places,
    stood,
    answer: [
      {
        ...answered!,
        gates: [
          {
            ...gate,
            gate: {
              ...gate.gate,
              window: "five_hour",
              resets_at: later(3),
            },
          },
        ],
      },
    ] satisfies Read["limits"],
  };
}

test("@chromium an edited limit shows no older answer, and its row does not jump", async ({
  page,
}) => {
  // On a phone the older answer takes more lines than what stands there meanwhile.
  const { spare, height, before, under, space, places, stood, answer } =
    await otherWindow(page, { width: 390, height: 844 });
  await expect.poll(async () => (await seen(page)).waiting).toBe(1);
  await expect(spare).not.toContainText("израсходовано больше");
  expect(await height()).toBeGreaterThanOrEqual(before);
  expect(await places()).toEqual(stood);
  expect(await under()).toBeGreaterThan(space);
  await event(page, "preview-answers", answer);
  await expect(spare).toContainText(overFiveHours);
  // The height was held for the time of the question only.
  await expect.poll(under).toBe(space);
});

test("@chromium an answer about the accounts of before is not shown for those of now", async ({
  page,
}) => {
  const { spare, answer } = await otherWindow(page);
  const waiting = () =>
    expect.poll(async () => (await seen(page)).waiting).toBe(1);
  // Each change comes while the check of the accounts before it is under way.
  for (let change = 0; change < 2; change++) {
    await waiting();
    await event(page, "account-changes");
    await event(page, "preview-answers", answer);
  }
  await waiting();
  await expect(spare).not.toContainText("израсходовано больше");
  // The saved choice is read again after the change, and the page then asks once more.
  await expect(async () => {
    await event(page, "preview-answers", answer);
    await expect(spare).toContainText(overFiveHours, { timeout: 500 });
  }).toPass();
});

test("@chromium a save that was done and answered with an error ends the draft", async ({
  page,
}) => {
  const block = await open(page, {
    plan: list([row(work), row(studio)]),
    saveFails: true,
  });
  await tick(block, home).check();
  const { planReads } = await seen(page);
  await save(block).click();
  await expect
    .poll(async () => (await seen(page)).planReads)
    .toBeGreaterThan(planReads);
  await event(page, "save-fails");
  await expect(block.getByText(words.saved, { exact: true })).toBeVisible();
  await expect(block.getByRole("alert")).toHaveCount(0);
  expect(await saves(page)).toHaveLength(1);
});

test("@chromium the overview takes a subscription connected later into a project on all of them", async ({
  page,
}) => {
  await prepare(page, {
    plan: all,
    accounts: [key],
    working: [key, key],
    later: work,
  });
  await page.goto(`/?project=${teamProject.id}&tab=overview`);
  const card = page.locator(".ov-limits");
  const none = card.getByText(ru.accounts.plan.noProjectAccount);
  await expect(none).toBeVisible();
  await event(page, "connects");
  await expect(none).toHaveCount(0);
  // The accounts that nobody works on now are folded.
  await card
    .getByRole("button", { name: ru.team.tasks.showAll(2), exact: true })
    .click();
  const added = card.locator(`li[data-account="${work.id}"]`);
  await expect(added).toBeVisible();
  await expect(added).not.toContainText(ru.overview.limits.outsidePlan);
});

test("@chromium a save whose connection broke leaves what the core has saved on the page", async ({
  page,
}) => {
  const block = await open(page, {
    plan: list([row(work), row(studio)]),
    loseReply: true,
  });
  await tick(block, home).check();
  // The saved choice moves agents already.
  await expect(block.getByText(words.moveUnsaved)).toHaveCount(0);
  await save(block).click();
  await expect(save(block)).toHaveCount(0);
  await expect(tick(block, home)).toBeChecked();
  await expect(block.getByRole("alert")).toHaveCount(0);
  expect(await saves(page)).toHaveLength(1);
});

test("@chromium a choice of another window stops the save and is shown on request", async ({
  page,
}) => {
  const block = await open(page, { plan: list([row(work), row(studio)]) });
  await tick(block, home).check();
  await page.evaluate(() =>
    document.dispatchEvent(new Event("other-window-saves")),
  );
  await expect(block.getByRole("alert")).toContainText(words.conflict);
  await expect(save(block)).toHaveCount(0);
  await expect(tick(block, home)).toBeChecked();
  await block.getByRole("button", { name: words.showNew }).click();
  await expect(mode(block, words.all)).toBeChecked();
  await expect(block.getByRole("alert")).toHaveCount(0);
  expect(await saves(page)).toEqual([]);
});

test("@chromium a spare account that adehq does not take by itself says only why, until it is checked", async ({
  page,
}) => {
  const maximum = { window: "seven_day", max_percent: 80 };
  const spares = [home, night].map(({ id, client }) => ({
    account_id: id,
    client,
    maximum,
  }));
  const block = await open(page, {
    plan: list([row(work), row(studio)], { overflow: spares }),
  });
  const spare = block.locator(`li[data-account="${home.id}"]`);
  const charged = block.locator(`li[data-account="${night.id}"]`);
  await expect(spare).toContainText(words.unchecked);
  await expect(charged).toContainText(words.possible);
  for (const one of [spare, charged]) {
    await expect(one).toContainText(words.spare);
    await expect(one).not.toContainText("Берётся");
  }
  await block
    .getByRole("button", { name: ru.accounts.extraCharges.check, exact: true })
    .click();
  const dialog = page.getByRole("dialog");
  await dialog
    .getByRole("group", { name: home.label })
    .getByRole("radio", { name: ru.accounts.extraCharges.answers.none })
    .check();
  await dialog
    .getByRole("button", { name: ru.accounts.extraCharges.save })
    .click();
  await expect(dialog).toBeHidden();
  await expect(spare).not.toContainText(words.unchecked);
  await expect(spare).toContainText(words.spareNote);
  await expect(spare).toContainText(words.spareIs(80, "неделя"));
  await expect(charged).not.toContainText("Берётся");
});

const spareOf = (percent: number): Partial<Plan> => ({
  overflow: [
    {
      account_id: home.id,
      client: home.client,
      maximum: { window: "seven_day", max_percent: percent },
    },
  ],
});
test("@chromium @nightly-webkit a spare account keeps its limit beside a dated charge reading until charges exclude it", async ({
  page,
}) => {
  const observed = (overage: "none" | "possible"): Common_Account => ({
    ...home,
    overage,
    extra_charges: {
      source: "claude_usage",
      checked_at: now,
      last_known: {
        overage,
        source: "claude_usage",
        checked_at: now,
        check_failed: false,
      },
    },
  });
  const block = await open(page, {
    accounts: [work, studio, observed("none")],
    plan: list([row(work), row(studio)], spareOf(80)),
  });
  const spare = block.locator(`li[data-account="${home.id}"]`);
  const datedNo = spare.getByText(
    /^Доплаты нет\. Проверено в\u00a0\d{1,2}:\d{2}\.$/,
  );
  const datedYes = spare.getByText(
    /^Доплата включена\. Проверено в\u00a0\d{1,2}:\d{2}\.$/,
  );
  const limit = spare.getByText(words.spareIs(80, "неделя"));
  await expect(datedNo).toBeVisible();
  await expect(limit).toBeVisible();
  await expect(spare.getByText(words.possible, { exact: true })).toHaveCount(0);

  await page.evaluate((account) => {
    document.dispatchEvent(
      new CustomEvent("charge-reading", { detail: account }),
    );
  }, observed("possible"));
  await expect(datedYes).toBeVisible();
  await expect(spare.getByText(words.possible, { exact: true })).toBeVisible();
  await expect(limit).toHaveCount(0);
});

test("@chromium @nightly-webkit ADE-1027 a saved spare keeps its limit when its last confirmed answer is no extra charges", async ({
  page,
}) => {
  const lastKnown = {
    overage: "none",
    source: "claude_usage",
    checked_at: new Date(Date.parse(now) - 6 * 60_000).toISOString(),
    check_failed: false,
  } as const;
  const spareAccount: Common_Account = {
    ...home,
    overage: "unknown",
    extra_charges: { last_known: lastKnown },
  };
  const block = await open(page, {
    accounts: [work, spareAccount],
    plan: list([row(work)], spareOf(80)),
    automaticRefusals: { [spareAccount.id]: null },
  });
  const spare = block.locator(`li[data-account="${home.id}"]`);
  await expect(
    spare.getByText(
      /^Доплаты не было в\u00a0\d{1,2}:\d{2}, перед запуском adehq проверит снова\.$/u,
    ),
  ).toBeVisible();
  await expect(spare.getByText(words.unchecked, { exact: true })).toHaveCount(
    0,
  );
  await expect(spare.getByText(words.spareIs(80, "неделя"))).toBeVisible();
  await expect(block.locator(".account-choice-few")).toHaveCount(0);
  const move = block.locator(".settings-switch-text");
  await expect(move).toContainText(words.moveHint);

  await page.evaluate(
    (account) => {
      document.dispatchEvent(
        new CustomEvent("automatic-refusals", {
          detail: { [account.id]: "metered" },
        }),
      );
      document.dispatchEvent(
        new CustomEvent("charge-reading", { detail: account }),
      );
    },
    {
      ...spareAccount,
      extra_charges: {
        last_known: {
          ...lastKnown,
          checked_at: new Date(
            Date.parse(now) - 24 * 60 * 60_000,
          ).toISOString(),
          check_failed: true,
        },
      },
    },
  );
  await expect(
    spare.getByText(/^Доплаты не было 19 дек.*нужно проверить снова\./u),
  ).toContainText(ru.accounts.extraCharges.checkFailed);
  await expect(spare.getByText(words.spareNote, { exact: true })).toHaveCount(
    0,
  );
  await expect(spare.getByText(words.spareIs(80, "неделя"))).toHaveCount(0);
  const summary = block.locator(".account-choice-few");
  await expect(summary).toContainText(words.recheckCharges(1));
  await expect(summary).not.toContainText(/не проверено/iu);
  await expect(move).toContainText(words.nowhereWithDatedAnswer);
});

test("@chromium @nightly-webkit ADE-1027 the new-project template keeps the dated payer answer without a move switch", async ({
  page,
}) => {
  const dated: Common_Account = {
    ...home,
    overage: "unknown",
    extra_charges: {
      last_known: {
        overage: "none",
        source: "claude_usage",
        checked_at: new Date(Date.parse(now) - 6 * 60_000).toISOString(),
        check_failed: false,
      },
    },
  };
  await prepare(page, {
    accounts: [work, dated],
    plan: list([row(work), row(dated)]),
  });
  await page.goto("/?section=settings&settings=accounts");
  const block = page.getByRole("region", { name: words.template });
  const datedRow = block.locator(`li[data-account="${dated.id}"]`);
  await expect(datedRow).toContainText(/Доплаты нет. Проверено/u);
  await expect(block.getByRole("switch", { includeHidden: true })).toHaveCount(
    0,
  );
  await expect(block).not.toContainText(words.nowhereWithDatedAnswer);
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

test("@chromium a spare account past its limit says why it is not used now, and of which window", async ({
  page,
}) => {
  const checked: Common_Account = { ...home, overage: "none" };
  const block = await open(page, {
    accounts: [work, studio, checked],
    plan: list([row(work), row(studio)], spareOf(10)),
    limits: spareGate(10, "at", 24),
  });
  const spare = block.locator(`li[data-account="${home.id}"]`);
  await expect(spare).toContainText(words.spareOver(10, "неделя", later(90)));
  await expect(spare).toContainText("76\u00a0%");
});

test("@chromium a Codex account's limit of five hours is named in words, with a reading on the page and without", async ({
  page,
}) => {
  const spare: Common_Account = {
    ...night,
    overage: "none",
    limits: {
      source: "codex_app_server",
      read_at: now,
      verdict: "room",
      windows: [
        {
          name: "codex.primary",
          used_percent: 84,
          resets_at: later(3),
          window_minutes: 300,
          reached: false,
        },
      ],
    },
  };
  const [week] = spareGate(60, "at", 84);
  // The core answers about the window that the choice names.
  const gate = {
    ...week!,
    gates: week!.gates.map((one) => ({
      ...one,
      gate: { ...one.gate, window: "codex.primary" },
    })),
  };
  for (const fiveHours of [[spare.id], []]) {
    const block = await open(page, {
      accounts: [work, studio, spare],
      plan: list([row(work), row(studio)], {
        overflow: [
          {
            account_id: spare.id,
            client: spare.client,
            maximum: { window: "codex.primary", max_percent: 60 },
          },
        ],
      }),
      limits: [{ ...gate, account_id: spare.id }],
      fiveHours,
    });
    await expect(block.locator(`li[data-account="${spare.id}"]`)).toContainText(
      words.spareOver(60, "5 часов", later(90)),
    );
  }
});

test("@chromium after a reset that no event tells of, the lines of a row agree with its ring", async ({
  page,
}) => {
  const checked: Common_Account = { ...home, overage: "none" };
  const block = await open(page, {
    accounts: [work, studio, checked],
    plan: list([row(work), row(studio)], spareOf(60)),
    limits: spareGate(60, "at", 84),
    used: { [home.id]: 84 },
    afterReset: {
      used: { [home.id]: 3 },
      limits: spareGate(60, "under", 3),
    },
  });
  const spare = block.locator(`li[data-account="${home.id}"]`);
  await expect(spare).toContainText("16\u00a0%");
  await expect(spare).toContainText(words.spareOver(60, "неделя", later(90)));

  await page.evaluate(() => document.dispatchEvent(new Event("limit-resets")));
  await expect(spare).toContainText("97\u00a0%");
  await expect(spare).toContainText(words.spareIs(60, "неделя"));
  await expect(spare).not.toContainText("израсходовано больше");
});

test("@chromium the list for new projects that cannot be read speaks of new projects", async ({
  page,
}) => {
  await prepare(page, {
    unread: { code: "response_too_large", retryable: false },
  });
  await page.goto("/?section=settings&settings=accounts");
  const block = page.locator(".account-plan");
  await expect(block.getByRole("alert")).toHaveText(
    ru.accounts.plan.forNew.readTooLarge,
  );
  await expect(
    block.getByRole("button", { name: ru.accounts.plan.reload, exact: true }),
  ).toBeVisible();
});

test("@chromium a list that adehq reads again by itself shows no error beside that", async ({
  page,
}) => {
  await prepare(page, { unread: { code: "read_failed", retryable: true } });
  const block = page.locator(".account-plan");
  for (const [address, said] of [
    [`/?project=${teamProject.id}&tab=settings`, ru.accounts.plan],
    ["/?section=settings&settings=accounts", ru.accounts.plan.forNew],
  ] as const) {
    await page.goto(address);
    await expect(block.getByText(said.retrying, { exact: true })).toBeVisible();
    await expect(block.getByRole("alert")).toHaveCount(0);
    await expect(
      block.getByRole("button", { name: ru.accounts.plan.reload, exact: true }),
    ).toHaveCount(0);
  }
});

const limitSeen = (page: Page) =>
  page.evaluate(
    () =>
      (
        window as unknown as {
          ADE_LIMIT_SEEN: {
            offered: boolean;
            saves: LimitWrite[];
            legacySaves: LegacyWrite[];
          };
        }
      ).ADE_LIMIT_SEEN,
  );

const otherLimitWindow = (
  page: Page,
  change: {
    project: boolean;
    policy: LimitReading["effective"];
    silent?: boolean;
  },
) =>
  page.evaluate(
    (detail) =>
      document.dispatchEvent(
        new CustomEvent("limit-policy-other-window", { detail }),
      ),
    change,
  );

test("@webkit ADE-1170 common limit settings at 1200 and 390", async ({
  page,
}, info) => {
  const limitWords = ru.accounts.limitPolicy;
  await prepare(page, {
    limitPolicy: true,
    plan: list([row(work), row(studio)]),
  });
  await page.goto("/?section=settings&settings=accounts");
  const policy = page.getByRole("region", { name: limitWords.title });
  const percent = policy.getByRole("textbox", { name: limitWords.percent });
  const apply = policy.getByRole("button", { name: limitWords.save });
  await expect(policy).toHaveCount(1);
  await expect(percent).toHaveValue("99");
  await expect(
    policy
      .getByRole("radiogroup", { name: limitWords.action })
      .getByRole("radio", { name: limitWords.move, exact: true }),
  ).toBeChecked();
  await expect(policy).toContainText(limitWords.help);
  await expect(policy).toContainText(limitWords.unmeasured);
  await expect(
    page.getByRole("region", { name: words.template }).getByRole("switch"),
  ).toHaveCount(0);
  expect((await limitSeen(page)).offered).toBe(true);

  for (const width of [1200, 390]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(policy).toBeVisible();
    await expect
      .poll(() =>
        policy.evaluate((node) => node.scrollWidth <= node.clientWidth),
      )
      .toBe(true);
    await shot(page, { path: info.outputPath(`ade-1170-common-${width}.png`) });
  }

  for (const invalid of ["0", "101", "98.5"]) {
    await percent.fill(invalid);
    await expect(policy.getByRole("alert")).toHaveText(
      limitWords.invalidPercent,
    );
    await expect(apply).toBeDisabled();
  }
  expect((await limitSeen(page)).saves).toEqual([]);
  await percent.fill("100");
  await expect(apply).toBeEnabled();
  await percent.fill("85");
  await policy.getByRole("radio", { name: limitWords.waitForReset }).check();
  await apply.click();
  await expect(policy.getByText(limitWords.saved)).toBeVisible();
  expect((await limitSeen(page)).saves).toEqual([
    {
      expected_revision: 1,
      policy: { used_percent: 85, action: "wait_for_reset" },
    },
  ]);
  await shot(page, { path: info.outputPath("ade-1170-common-saved-390.png") });
});

test("@webkit ADE-1170 project inheritance, updates, conflict and empty account navigation at 390", async ({
  page,
}, info) => {
  const limitWords = ru.accounts.limitPolicy;
  await prepare(page, {
    limitPolicy: true,
    size: { width: 390, height: 900 },
  });
  await page.goto(
    `/?project=${teamProject.id}&tab=settings#project-limit-policy`,
  );
  const policy = page.getByRole("region", { name: limitWords.title });
  const inherit = policy.getByRole("radio", { name: /^Как у всех проектов/ });
  const custom = policy.getByRole("radio", { name: limitWords.custom });
  const percent = policy.getByLabel(limitWords.percent);
  const apply = policy.getByRole("button", { name: limitWords.save });
  await expect(policy).toBeFocused();
  await expect(inherit).toBeChecked();
  await expect(inherit).toHaveAccessibleName(limitWords.commonValue(99, true));
  await expect(percent).not.toBeEditable();
  const move = policy.getByRole("radio", { name: limitWords.move });
  const wait = policy.getByRole("radio", { name: limitWords.waitForReset });
  await expect(move).toBeChecked();
  await expect(move).toBeDisabled();
  await expect(wait).toBeDisabled();
  await expect(policy).toContainText(limitWords.noAccounts);
  await shot(page, {
    path: info.outputPath("ade-1170-project-inherited-390.png"),
  });
  await policy.getByRole("link", { name: limitWords.chooseAccounts }).click();
  await expect(page).toHaveURL(/tab=settings#project-account-plan$/);
  await expect(page.locator("#project-account-plan")).toBeFocused();

  await otherLimitWindow(page, {
    project: false,
    policy: { used_percent: 81, action: "wait_for_reset" },
  });
  await expect(percent).toHaveValue("81");
  await custom.check();
  await percent.fill("70");
  await policy.getByRole("radio", { name: limitWords.move }).check();
  await apply.click();
  await expect(policy.getByText(limitWords.saved)).toBeVisible();
  expect((await limitSeen(page)).saves).toEqual([
    {
      project_id: teamProject.id,
      expected_revision: 3,
      policy: { used_percent: 70, action: "move" },
    },
  ]);

  await otherLimitWindow(page, {
    project: false,
    policy: { used_percent: 76, action: "wait_for_reset" },
  });
  await expect(inherit).toHaveAccessibleName(limitWords.commonValue(76, false));
  await expect(percent).toHaveValue("70");
  await expect(move).toBeChecked();
  await shot(page, {
    path: info.outputPath("ade-1170-project-custom-390.png"),
  });
  await percent.fill("71");
  // The core has another paired window's save, whose event is still in flight.
  await otherLimitWindow(page, {
    project: true,
    policy: { used_percent: 72, action: "move" },
    silent: true,
  });
  await apply.click();
  await expect(policy.getByRole("alert")).toHaveText(limitWords.conflict);
  await expect(percent).toHaveValue("71");
  await expect(apply).toBeDisabled();
  expect((await limitSeen(page)).saves).toHaveLength(2);
  await shot(page, {
    path: info.outputPath("ade-1170-project-conflict-390.png"),
  });

  await policy.getByRole("button", { name: limitWords.reload }).click();
  await expect(percent).toHaveValue("72");
  await inherit.check();
  await apply.click();
  await expect(policy.getByText(limitWords.saved)).toBeVisible();
  await expect(percent).toHaveValue("76");
  await expect(percent).not.toBeEditable();
  expect((await limitSeen(page)).saves.at(-1)).toEqual({
    project_id: teamProject.id,
    expected_revision: 5,
    policy: null,
  });
  await otherLimitWindow(page, {
    project: true,
    policy: { used_percent: 52, action: "move" },
  });
  await expect(custom).toBeChecked();
  await expect(percent).toHaveValue("52");
});

for (const legacy of [false, true]) {
  test(`@chromium ADE-1170 ${legacy ? "legacy" : "managed"} account editor echoes current action only`, async ({
    page,
  }) => {
    const limitWords = en.accounts.limitPolicy;
    await prepare(page, {
      limitPolicy: true,
      language: "en",
      ...(legacy
        ? { legacyEditor: true, oldList: [work, studio] }
        : { plan: list([row(work), row(studio)]) }),
    });
    await page.goto(`/?project=${teamProject.id}&tab=settings`);
    await expect(
      page.getByRole("region", { name: limitWords.title }),
    ).toHaveCount(1);
    const block = page.locator("#project-account-plan");
    const share = block.getByRole("combobox", {
      name: en.accounts.project.share,
    });
    const workChoice = block.getByRole("checkbox", {
      name: work.label,
      exact: true,
    });
    if (legacy) await expect(share).toBeEnabled();
    else await expect(workChoice).toBeChecked();
    await expect(block.getByRole("switch")).toHaveCount(0);
    await otherLimitWindow(page, {
      project: false,
      policy: { used_percent: 84, action: "wait_for_reset" },
      silent: true,
    });

    if (legacy) {
      await share.click();
      await block.getByRole("option", { name: en.percentOf(50) }).click();
      await expect
        .poll(async () => (await limitSeen(page)).legacySaves)
        .toEqual([
          {
            project_id: teamProject.id,
            auto_move: false,
            limit_share_percent: 50,
            allowed: [work, studio].map(({ id, client }) => ({
              account_id: id,
              client,
              spend_cap: null,
            })),
          },
        ]);
    } else {
      await workChoice.uncheck();
      await block
        .getByRole("button", { name: en.accounts.choice.save, exact: true })
        .click();
      await expect(
        block.getByText(en.accounts.choice.saved, { exact: true }),
      ).toBeVisible();
      expect(await saves(page)).toEqual([
        {
          project_id: teamProject.id,
          revision: 3,
          plan: list([row(studio)], { auto_move: false }),
        },
      ]);
    }
    expect((await limitSeen(page)).saves).toEqual([]);
  });
}

test(
  "ADE-1181 project setting drafts survive a lost connection and require reload after remote edits",
  {
    annotation: {
      type: "why-engines",
      description:
        "The PM requested both engines for form state across disconnect and fresh reads. Native disabled controls also differ by engine.",
    },
  },
  async ({ page }) => {
    test.setTimeout(45_000);
    const limitWords = ru.accounts.limitPolicy;
    const plan = await open(page, {
      draftReconnect: true,
      limitPolicy: true,
      plan: list([row(work), row(studio)]),
    });
    const policy = page.locator("#project-limit-policy");
    const percent = policy.getByLabel(limitWords.percent, { exact: true });
    const limitSave = policy.getByRole("button", {
      name: limitWords.save,
      exact: true,
    });
    const planSave = save(plan);
    await policy.getByRole("radio", { name: limitWords.custom }).check();
    await percent.fill("73");
    await tick(plan, home).check();
    await expect(limitSave).toBeEnabled();
    await expect(planSave).toBeEnabled();

    await event(page, "settings-link-down");
    await expect(page.locator(".core-status[data-core]")).toBeVisible();
    // Keep reconnects refused beyond the four-second window.
    await page.waitForTimeout(5_000);
    const offline = { timeout: 1_500 };
    await expect
      .soft(percent, "offline threshold draft")
      .toHaveValue("73", offline);
    await expect
      .soft(tick(plan, home), "offline plan draft")
      .toBeChecked(offline);
    await expect
      .soft(limitSave, "offline threshold Save")
      .toBeDisabled(offline);
    await expect.soft(planSave, "offline plan Save").toBeDisabled(offline);
    await expect(
      policy.getByRole("radio", { name: limitWords.commonValue(99, true) }),
    ).toHaveCount(0);
    await expect(plan.locator(".ov-limit-ring")).toHaveCount(0);
    const draftNotice =
      "Нет связи с adehq. Несохранённые изменения остались здесь, сохранить их можно будет, когда она вернётся.";
    for (const section of [policy, plan]) {
      await expect(
        section.getByText(draftNotice, { exact: true }),
      ).toBeVisible();
    }
    await expect(
      page.getByText(ru.handover.disconnected, { exact: true }),
    ).toHaveCount(0);
    await expect(page.locator(".load-error")).toHaveCount(0);

    // Exercise each submit handler even though its native Save is disabled.
    for (const section of [policy, plan]) {
      await section.locator("form").evaluateAll((forms) => {
        for (const form of forms) {
          form.dispatchEvent(
            new SubmitEvent("submit", { bubbles: true, cancelable: true }),
          );
        }
      });
    }
    expect((await limitSeen(page)).saves).toEqual([]);
    expect(await saves(page)).toEqual([]);

    await otherLimitWindow(page, {
      project: true,
      policy: { used_percent: 82, action: "move" },
      silent: true,
    });
    await event(page, "other-window-saves");
    await event(page, "settings-link-up");
    await expect(page.locator(".core-status[data-core]")).toHaveCount(0, {
      timeout: 20_000,
    });

    await expect
      .soft(percent, "threshold draft after reconnect")
      .toHaveValue("73");
    await expect
      .soft(tick(plan, home), "plan draft after reconnect")
      .toBeChecked();
    await expect(policy.getByRole("alert")).toContainText(limitWords.conflict);
    await expect(plan.getByRole("alert")).toContainText(words.conflict);
    await expect(limitSave).toBeDisabled();
    await expect(planSave).toHaveCount(0);
    expect((await limitSeen(page)).saves).toEqual([]);
    expect(await saves(page)).toEqual([]);

    await policy.getByRole("button", { name: limitWords.reload }).click();
    await expect(percent).toHaveValue("82");
    await plan.getByRole("button", { name: words.showNew }).click();
    await expect(mode(plan, words.all)).toBeChecked();
    await expect(policy.getByRole("alert")).toHaveCount(0);
    await expect(plan.getByRole("alert")).toHaveCount(0);
    expect((await limitSeen(page)).saves).toEqual([]);
    expect(await saves(page)).toEqual([]);
  },
);

test("@nightly-webkit ADE-1181 only a dirty threshold stays after the connection expires", async ({
  page,
}) => {
  const limitWords = ru.accounts.limitPolicy;
  const plan = await open(page, {
    draftReconnect: true,
    limitPolicy: true,
    plan: list([row(work), row(studio)]),
  });
  const policy = page.locator("#project-limit-policy");
  const percent = policy.getByLabel(limitWords.percent, { exact: true });
  const limitSave = policy.getByRole("button", {
    name: limitWords.save,
    exact: true,
  });
  await policy.getByRole("radio", { name: limitWords.custom }).check();
  await percent.fill("73");
  await expect(limitSave).toBeEnabled();

  await event(page, "settings-link-down");
  await expect(page.locator(".core-status[data-core]")).toBeVisible();
  await page.waitForTimeout(5_000);
  await expect(plan).toHaveCount(0);
  await expect(
    page.locator(".project-settings").getByText(ru.handover.disconnected, {
      exact: true,
    }),
  ).toHaveCount(1);
  await expect(
    policy.getByText(
      "Нет связи с adehq. Несохранённые изменения остались здесь, сохранить их можно будет, когда она вернётся.",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(percent).toHaveValue("73");
  await expect(limitSave).toBeDisabled();

  await event(page, "settings-link-up");
  await expect(page.locator(".core-status[data-core]")).toHaveCount(0, {
    timeout: 20_000,
  });
  await expect(percent).toHaveValue("73");
  await expect(limitSave).toBeEnabled();
  expect((await limitSeen(page)).saves).toEqual([]);
  expect(await saves(page)).toEqual([]);

  await limitSave.click();
  await expect(
    policy.getByText(limitWords.saved, { exact: true }),
  ).toBeVisible();
  expect((await limitSeen(page)).saves).toEqual([
    {
      project_id: teamProject.id,
      expected_revision: 3,
      policy: { used_percent: 73, action: "move" },
    },
  ]);
  expect(await saves(page)).toEqual([]);
});

test("@webkit ADE-1181 capture Settings draft states", async ({
  context,
}, info) => {
  test.setTimeout(150_000);
  const sizes = [
    { language: "ru", width: 390, height: 844 },
    { language: "en", width: 1024, height: 900 },
    { language: "ru", width: 1200, height: 900 },
  ] as const;

  for (const { language, width, height } of sizes) {
    await test.step(`${language} ${width} × ${height}`, async () => {
      const page = await context.newPage();
      const prefix = `${language}-${width}`;
      const locale = language === "ru" ? ru : en;
      const limitWords = locale.accounts.limitPolicy;
      const planWords = locale.accounts.choice;
      const draftNotice = locale.overview.settings.unsavedOffline;
      await prepare(page, {
        size: { width, height },
        language,
        draftReconnect: true,
        limitPolicy: true,
        plan: list([row(work), row(studio)]),
      });
      await page.goto(`/?project=${teamProject.id}&tab=settings`);
      const settings = page.locator(".project-settings");
      const policy = page.locator("#project-limit-policy");
      const plan = page.locator("#project-account-plan");
      await expect(
        plan.getByRole("heading", { name: planWords.title, exact: true }),
      ).toBeVisible();
      const percent = policy.getByLabel(limitWords.percent, { exact: true });
      const homeChoice = tick(plan, home);
      const limitSave = policy.getByRole("button", {
        name: limitWords.save,
        exact: true,
      });
      const planSave = plan.getByRole("button", {
        name: planWords.save,
        exact: true,
      });
      const limitReload = policy.getByRole("button", {
        name: limitWords.reload,
        exact: true,
      });
      const planReload = plan.getByRole("button", {
        name: planWords.showNew,
        exact: true,
      });
      const coreStatus = page.locator(".core-status[data-core]");
      const plain = settings.getByText(locale.handover.disconnected, {
        exact: true,
      });
      const limitOffline = policy
        .getByRole("status")
        .filter({ hasText: draftNotice });
      const planOffline = plan
        .getByRole("status")
        .filter({ hasText: draftNotice });
      const limitAlert = policy.getByRole("alert");
      const planAlert = plan.getByRole("alert");

      const counts = async () => ({
        limit: (await limitSeen(page)).saves.length,
        plan: (await saves(page)).length,
      });
      const drafts = async () => {
        await expect(percent).toHaveValue("73");
        await expect(homeChoice).toBeChecked();
      };
      const disconnect = async () => {
        await event(page, "settings-link-down");
        await expect(coreStatus).toBeVisible();
        // The held settings are discarded after four seconds.
        await page.waitForTimeout(5_000);
        await drafts();
        await expect(limitOffline).toHaveText(draftNotice);
        await expect(planOffline).toHaveText(draftNotice);
        await expect(limitSave).toBeDisabled();
        await expect(planSave).toBeDisabled();
        await expect(plain).toHaveCount(0);
        await expect(plan.locator(".ov-limit-ring")).toHaveCount(0);
        await expect(
          policy.getByRole("radio", {
            name: limitWords.commonValue(99, true),
          }),
        ).toHaveCount(0);
      };
      const reconnect = async () => {
        await event(page, "settings-link-up");
        await expect(coreStatus).toHaveCount(0, { timeout: 20_000 });
      };

      const center = (control: Locator) =>
        control.evaluate((element) =>
          element.scrollIntoView({ block: "center", behavior: "instant" }),
        );
      const inViewport = (locator: Locator) =>
        locator.evaluate(
          (element) =>
            new Promise<boolean>((resolve) => {
              const observer = new IntersectionObserver(([entry]) => {
                observer.disconnect();
                resolve((entry?.intersectionRatio ?? 0) >= 0.99);
              });
              observer.observe(element);
            }),
        );
      const frame = async (
        phase: "away" | "back" | "conflict",
        limitControl: Locator,
        planControl: Locator,
        limitMessage?: Locator,
        planMessage?: Locator,
      ) => {
        const name = `${prefix}-${phase}`;
        await center(limitControl);
        const targets = [limitControl, planControl];
        if (limitMessage) targets.push(limitMessage);
        if (planMessage) targets.push(planMessage);
        const visible = await Promise.all(targets.map(inViewport));
        if (visible.every(Boolean)) {
          await shot(page, { path: info.outputPath(`${name}.png`) });
        } else {
          const limitView = await shot(page, {
            path: info.outputPath(`${name}-limit.png`),
          });
          await center(planControl);
          const planView = await shot(page, {
            path: info.outputPath(`${name}-plan.png`),
          });
          const png = await page.evaluate(
            async (screenshots) => {
              const images = await Promise.all(
                screenshots.map(async (base64) => {
                  const image = new Image();
                  image.src = `data:image/png;base64,${base64}`;
                  await image.decode();
                  return image;
                }),
              );
              const [top, bottom] = images;
              if (!top || !bottom || top.width !== bottom.width)
                throw new Error("Expected two full viewports of equal width");
              const canvas = document.createElement("canvas");
              canvas.width = top.width;
              canvas.height = top.height + bottom.height;
              const drawing = canvas.getContext("2d");
              if (!drawing) throw new Error("Screenshot canvas is unavailable");
              drawing.drawImage(top, 0, 0);
              drawing.drawImage(bottom, 0, top.height);
              return canvas.toDataURL("image/png").split(",")[1]!;
            },
            [limitView.toString("base64"), planView.toString("base64")],
          );
          await writeFile(
            info.outputPath(`${name}.png`),
            Buffer.from(png, "base64"),
          );
        }
        await writeFile(
          info.outputPath(`${name}-aria.yml`),
          `${await policy.ariaSnapshot()}\n${await plan.ariaSnapshot()}\n`,
        );
      };

      await policy.getByRole("radio", { name: limitWords.custom }).check();
      await percent.fill("73");
      await homeChoice.check();
      await expect(limitSave).toBeEnabled();
      await expect(planSave).toBeEnabled();
      const before = await counts();
      expect(before).toEqual({ limit: 0, plan: 0 });

      await percent.press("Tab");
      await limitSave.focus();
      await disconnect();
      await expect.soft(policy).toBeFocused();
      await expect.soft(limitSave).toHaveAccessibleDescription(draftNotice);
      await expect.soft(planSave).toHaveAccessibleDescription(draftNotice);
      expect(await counts()).toEqual(before);
      await frame("away", limitSave, planSave, limitOffline, planOffline);

      await reconnect();
      await expect(limitSave).toBeEnabled();
      await expect(planSave).toBeEnabled();
      await drafts();
      await expect(limitOffline).toHaveCount(0);
      await expect(planOffline).toHaveCount(0);
      await expect(plain).toHaveCount(0);
      expect(await counts()).toEqual(before);
      await frame("back", limitSave, planSave);

      await planSave.press("Tab");
      await planSave.focus();
      await disconnect();
      await expect.soft(plan).toBeFocused();
      await otherLimitWindow(page, {
        project: true,
        policy: { used_percent: 82, action: "move" },
        silent: true,
      });
      await event(page, "other-window-saves");
      await reconnect();
      await expect(limitAlert).toContainText(limitWords.conflict);
      await expect(planAlert).toContainText(planWords.conflict);
      await drafts();
      await expect(limitSave).toBeDisabled();
      await expect(planSave).toHaveCount(0);
      expect(await counts()).toEqual(before);
      await frame("conflict", limitReload, planReload, limitAlert, planAlert);

      await limitReload.click();
      await expect.soft(policy).toBeFocused();
      await expect(percent).toHaveValue("82");
      await planReload.click();
      await expect.soft(plan).toBeFocused();
      await expect(mode(plan, planWords.all)).toBeChecked();
      await expect(limitAlert).toHaveCount(0);
      await expect(planAlert).toHaveCount(0);
      expect(await counts()).toEqual(before);
      await page.close();
    });
  }
});
