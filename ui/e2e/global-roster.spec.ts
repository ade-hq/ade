// ADE-182: «Агенты» in the rail lists every project's roles, grouped by
// project, with each role's client and model, account, state and task; a
// row opens its project's «Агенты» on that role. It runs on the demo data
// and on a fake core in the page (the core's wire; no real core, client or
// account is involved). One project has Claude, Codex and Qwen roles and
// another has none; the worst case has long names, more than 20 roles and
// a project whose roles cannot be read. Each view is captured at 390, 1440
// and 2300 px in both browsers.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type { Args, Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AdapterRole,
  Common_AdapterState,
  Common_Project,
  Common_TaskSummary,
  Common_Terminal,
} from "../src/ipc/wire.generated";

const epoch = "01a254bc-f780-7000-8000-182000000000";
const at = "2026-12-13T10:00:00.000Z";
const uuid = (group: number, serial: number) =>
  `01a254bc-f780-700${group}-800${group}-${String(serial).padStart(12, "0")}`;

// ------------------------------------------------------------ The fake core

function project(
  serial: number,
  key: string,
  name: string,
  running: number,
): Common_Project {
  return {
    id: uuid(1, serial),
    key,
    name,
    path: `/projects/${key}`,
    canonical_path: `/projects/${key}`,
    common_dir: `/projects/${key}/.git`,
    default_branch: "main",
    state: "ok",
    agent_mode: "team",
    summary: {
      worktrees: {
        total: 1,
        sibling: 0,
        external: 0,
        missing: 0,
        possible_survivors: 0,
      },
      terminals: { running },
    },
    added_at: at,
  };
}

function account(
  serial: number,
  client: Common_Account["client"],
  label: string,
): Common_Account {
  return {
    id: uuid(4, serial),
    client,
    label,
    kind: "subscription",
    overage: "none",
    home: {
      path: `/accounts/${serial}`,
      canonical_path: `/accounts/${serial}`,
      location: "ade",
      origin: "created",
      state: "ok",
    },
    is_default: true,
    sign_in: {
      state: "signed_in",
      source: "vendor_status",
      method: null,
      checked_at: at,
      identity: null,
      plan: null,
      expires_at: null,
    },
    limits: null,
    projection: "none",
    created_at: at,
    updated_at: at,
  };
}

const claudeAccount = account(1, "claude_code", "Claude, основной");
const codexAccount = account(2, "codex", "Codex, рабочий");
const qwenAccount = account(3, "qwen_code", "Qwen, рабочий");
const longAccount = account(
  4,
  "claude_code",
  "Claude, аккаунт отдела интеграций фермерских хозяйств Ленинградской области",
);

interface RoleSpec {
  serial: number;
  project: Common_Project;
  key: string;
  title: string;
  client: Common_Account["client"];
  model: string;
  /** A role tab's agent state; none for a role that never started. */
  state?: Common_AdapterState;
  account?: Common_Account;
  position?: number;
}

function roleOf(spec: RoleSpec): Common_AdapterRole {
  return {
    id: uuid(3, spec.serial),
    project_id: spec.project.id,
    key: spec.key,
    title: spec.title,
    client: spec.client,
    model: spec.model,
    effort: null,
    worktree_id: null,
    terminal_id: spec.state ? uuid(2, spec.serial) : null,
    session: null,
    history: [],
    state: spec.state ?? "never_started",
    created_at: at,
    updated_at: at,
    removed_at: null,
  };
}

function terminalOf(spec: RoleSpec): Common_Terminal | null {
  if (!spec.state) return null;
  const ended = spec.state === "ended";
  return {
    id: uuid(2, spec.serial),
    project_id: spec.project.id,
    worktree_id: null,
    cwd: `/projects/${spec.project.key}`,
    shell: { program: `/usr/bin/${spec.client}`, args: [] },
    title: spec.title,
    title_user: spec.title,
    title_program: null,
    size: { cols: 80, rows: 24 },
    state: ended ? "exited" : "running",
    generation: 1,
    process: null,
    exit: ended
      ? {
          reason: "exited",
          status: { kind: "unix_code", code: 0 },
          forced: false,
          at,
        }
      : null,
    survivors: "none",
    output_epoch: epoch,
    seq_head: 0,
    attached: 0,
    position: spec.position ?? spec.serial,
    created_at: at,
    accounts: spec.account
      ? [
          {
            client: spec.client,
            account_id: spec.account.id,
            resolved_by: "role",
          },
        ]
      : [],
    agent: {
      role_id: uuid(3, spec.serial),
      client: spec.client,
      session_mode: "new",
      model: spec.model,
      effort: null,
      state: spec.state,
      state_since: at,
      session: {
        client: spec.client,
        id: null,
        bound_by: "launch",
        verification: "unverified",
        resumable: false,
      },
      last_error: null,
      idle_confirmed_at: null,
      limit: null,
      usage: null,
      notes: [],
    },
  };
}

function task(
  serial: number,
  owner: Common_Project,
  key: string,
  title: string,
  holder: number,
): Common_TaskSummary {
  return {
    id: uuid(5, serial),
    project_id: owner.id,
    key,
    title,
    kind: "implementation",
    state: "open",
    step: "pm",
    status: "working",
    // A plan holds no work or review: the window reads no record for it.
    holder: {
      holder: { kind: "role", role_id: uuid(3, holder) },
      assignment_id: uuid(6, serial),
      purpose: "plan",
    },
    parent_id: null,
    worktree_id: null,
    branch: null,
    head: null,
    report_id: null,
    stacked_on: null,
    review: null,
    ci: "none",
    outcome: null,
    created_at: at,
    updated_at: at,
  };
}

/** Claude, Codex and Qwen roles, started and not, with a task. */
const payments = project(1, "payments", "Платёжный шлюз", 2);
/** A project with no roles at all. */
const quiet = project(2, "quiet", "Пустой проект", 0);
const paymentRoles: RoleSpec[] = [
  {
    serial: 1,
    project: payments,
    key: "pm",
    title: "ПМ",
    client: "claude_code",
    model: "claude-opus-5-5",
    state: "running",
    account: claudeAccount,
  },
  {
    serial: 2,
    project: payments,
    key: "dev",
    title: "Разработчик",
    client: "codex",
    model: "gpt-6.2-sol",
    state: "waiting_input",
    account: codexAccount,
  },
  {
    serial: 3,
    project: payments,
    key: "review",
    title: "Ревьюер",
    client: "qwen_code",
    model: "qwen3-coder-plus",
    state: "ended",
    account: qwenAccount,
  },
  {
    serial: 4,
    project: payments,
    key: "design",
    title: "Дизайн",
    client: "qwen_code",
    model: "qwen3-coder-plus",
  },
];
const paymentTask = task(1, payments, "PAY-31", "Экран оплаты картой", 1);

/** The worst case: long names and 22 roles in one project. */
const longProject = project(
  3,
  "integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv",
  "Интеграция платёжного шлюза для маркетплейса фермерских хозяйств Ленинградской области",
  10,
);
/** Its roles cannot be read: `role.list` fails. */
const unreadable = project(4, "sklad", "Склад", 0);
/** Another project without roles. */
const archive = project(5, "arkhiv", "Архив", 0);
/** The core's code for `unreadable`'s refusal, and the line the owner reads. */
const unreadableCode = "store_unavailable";
const unreadableText = "Хранилище ядра недоступно";
const longRoleName =
  "Воркер по отчётности для бухгалтерии фермерских хозяйств по регионам и валютам";
const clients = ["claude_code", "codex", "qwen_code", "antigravity"] as const;
const models = {
  claude_code: "claude-opus-5-5-20261115-extended-thinking",
  codex: "gpt-6.2-sol",
  qwen_code: "qwen3-coder-plus",
  antigravity: "gemini-3-pro",
};
const longRoles: RoleSpec[] = Array.from({ length: 22 }, (_, index) => {
  const client = clients[index % clients.length] ?? "claude_code";
  const started = index < 10;
  return {
    serial: 100 + index,
    project: longProject,
    key: `role-${String(index + 1)}`,
    title: `${longRoleName} ${String(index + 1)}`,
    client,
    model: models[client],
    ...(started
      ? {
          state: (["running", "waiting_input", "at_limit", "ended"] as const)[
            index % 4
          ],
          account: client === "claude_code" ? longAccount : undefined,
        }
      : {}),
  };
});
const longTask = task(
  2,
  longProject,
  "PAY-2207",
  "Отчёт о возвратах для бухгалтерии по регионам и валютам с учётом НДС и комиссий банков-партнёров",
  100,
);

type Setup = FixtureBuild & {
  epoch: string;
  at: string;
  projects: Common_Project[];
  terminals: Common_Terminal[];
  roles: Common_AdapterRole[];
  accounts: Common_Account[];
  tasks: Common_TaskSummary[];
  /** Projects whose `role.list` fails. */
  unreadable: string[];
  unreadableCode: string;
  /** Projects whose `role.list` answers only on `releaseRoles()`. */
  held: string[];
  holdMissingAccount?: true | "legacy";
  coverStoppedPayers?: boolean;
  allowStoppedStart?: boolean;
  copyTarget?: string;
  starts: { role: Common_AdapterRole; terminal: Common_Terminal }[];
};

type RosterRequests = {
  rosterRequests: { op: string; args: Record<string, unknown> }[];
};

/** What the fake core adds to the page. */
interface HeldRoles {
  releaseRoles(): void;
}

interface RosterScrollFixture {
  publishRosterTerminal(terminal: Common_Terminal): void;
  releaseMissingAccount(): boolean;
}

/** Runs in the page: everything it needs comes in `setup`. */
function coreBridge(setup: Setup) {
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.at,
    build: setup.build,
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
  const callbacks = new Map<number, (message: unknown) => void>();
  const held: (() => void)[] = [];
  const heldAccounts: (() => void)[] = [];
  const release: HeldRoles = {
    releaseRoles: () => held.splice(0).forEach((answer) => answer()),
  };
  Object.assign(window, release);
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const rosterRequests: RosterRequests["rosterRequests"] = [];
  Object.assign(window, { rosterRequests });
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
  const publish = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
  if (setup.holdMissingAccount) {
    const scroll: RosterScrollFixture = {
      publishRosterTerminal: (terminal) =>
        publish("terminal.updated", { terminal }),
      releaseMissingAccount: () => {
        const pending = heldAccounts.splice(0);
        pending.forEach((answer) => answer());
        return pending.length > 0;
      },
    };
    Object.assign(window, scroll);
  }
  const refuse = (id: number, code: string, details: object) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code,
        message: `fixture: ${code}`,
        retryable: false,
        admitted: false,
        details,
      },
    });
  const ofProject = <T extends { project_id: string }>(
    items: readonly T[],
    projectId: unknown,
  ) => items.filter((item) => !projectId || item.project_id === projectId);

  function answer(id: number, op: string, args: Record<string, unknown>) {
    switch (op) {
      case "core.status":
        return reply(id, {
          ...status,
          limits,
          ...(setup.starts.length ? { control: { available: true } } : {}),
        });
      case "events.subscribe":
        return reply(id, {
          sub: 1,
          cursor: { epoch: setup.epoch, ev },
          snapshot: {
            core: status,
            projects: setup.projects,
            terminals: setup.terminals,
            operations: [],
            worktrees: [],
            accounts: setup.accounts,
          },
        });
      case "events.unsubscribe":
        return reply(id, {});
      case "terminal.list": {
        const { adoption } = args as Args<"terminal.list">;
        if (!adoption) return reply(id, { terminals: setup.terminals });
        rosterRequests.push({ op, args });
        const source = setup.terminals.find(
          (tab) =>
            tab.id === adoption.terminal_id &&
            tab.generation === adoption.expect_generation,
        );
        const hand = source?.hand_session;
        return hand?.account_id && hand.client
          ? reply(id, {
              terminals: setup.terminals,
              adoption: {
                client: hand.client,
                account_id: hand.account_id,
                session_id: hand.session_id ?? null,
              },
            })
          : refuse(id, "not_resumable", {});
      }
      case "worktree.list":
        return reply(id, { worktrees: [] });
      case "account.list":
        return reply(id, { accounts: setup.accounts });
      case "account.plan.get":
        return reply(id, {
          revision: 1,
          mode: "managed",
          plan: { auto_move: true, allowed: [], overflow: [] },
          roles: [],
          limits: [],
        } satisfies Result<"account.plan.get">);
      case "account.plan.preview":
        return reply(id, {
          outcome: null,
          active: null,
          next: null,
          reason: "no_account_in_plan",
          retry_at: null,
          limits: [],
          auto_move: true,
          skipped: [],
        } satisfies Result<"account.plan.preview">);
      case "account.resolve": {
        if (setup.coverStoppedPayers) {
          const terminal = setup.terminals.find(
            (item) =>
              item.state !== "running" && item.agent?.role_id === args.role_id,
          );
          const binding = terminal?.accounts?.find(
            (item) => item.client === args.client,
          );
          const account = setup.accounts.find(
            (item) => item.id === binding?.account_id,
          );
          if (binding && account)
            return reply(id, {
              binding,
              account,
            } satisfies Result<"account.resolve">);
        }
        if (setup.holdMissingAccount && args.client === "qwen_code")
          return heldAccounts.push(() =>
            refuse(id, "no_account", { client: args.client }),
          );
        return refuse(id, "unsupported", { what: op });
      }
      case "control.approval.list":
        return reply(id, { approvals: [] });
      case "control.session.list":
        return reply(id, { sessions: [] });
      case "project.set_agent_mode": {
        const found = setup.projects.find(
          (item) => item.id === args.project_id,
        );
        if (!found || args.mode !== "team") return refuse(id, "invalid", {});
        rosterRequests.push({ op, args });
        found.agent_mode = args.mode;
        publish("project.updated", { project: found });
        return reply(id, { project: found });
      }
      case "agent.start": {
        const start = args as Args<"agent.start">;
        const fixture = setup.starts.find(
          (item) => item.role.project_id === start.project_id,
        );
        const source = start.resume_from_session;
        const old = setup.terminals.find(
          (tab) => tab.id === source?.terminal_id,
        );
        if (
          !fixture ||
          (source &&
            (!old?.hand_session ||
              source.session_id !== old.hand_session.session_id ||
              source.expect_generation !== old.generation ||
              !source.confirm_stop))
        )
          return refuse(id, "invalid", {});
        rosterRequests.push({ op, args });
        const role = { ...fixture.role, ...start.role };
        const terminal = {
          ...fixture.terminal,
          title: role.title,
          generation: old ? old.generation + 1 : 1,
        };
        setup.roles.push(role);
        if (old) {
          setup.terminals = setup.terminals.filter((tab) => tab.id !== old.id);
          if (terminal.id !== old.id)
            publish("terminal.removed", { terminal_id: old.id });
        }
        setup.terminals.push(terminal);
        publish(
          old?.id === terminal.id ? "terminal.updated" : "terminal.added",
          { terminal },
        );
        publish("role.added", { role });
        return reply(id, { terminal, role });
      }
      case "agent.relaunch": {
        const found = setup.terminals.find(
          (tab) =>
            tab.agent?.role_id === args.role_id &&
            tab.generation === args.expect_generation,
        );
        const role = setup.roles.find((role) => role.id === args.role_id);
        if (!found?.agent || !role) return refuse(id, "invalid", {});
        const startsStopped =
          setup.allowStoppedStart &&
          found.state === "exited" &&
          args.session === "new";
        if (found.state !== "lost" && !startsStopped)
          return refuse(id, "invalid", {});
        rosterRequests.push({ op, args });
        if (setup.copyTarget)
          return refuse(id, "not_ready", {
            reason: "claude_copy_approval",
            account_id: setup.copyTarget,
          });
        found.state = "running";
        found.generation++;
        found.agent.state = "running";
        role.state = "running";
        publish("terminal.updated", { terminal: found });
        return reply(id, { terminal: found, role });
      }
      case "role.list": {
        const projectId = String(args.project_id);
        if (setup.unreadable.includes(projectId))
          return refuse(id, setup.unreadableCode, {});
        const answer = () =>
          reply(id, { roles: ofProject(setup.roles, args.project_id) });
        if (setup.held.includes(projectId)) return held.push(answer);
        return answer();
      }
      case "task.list":
        return reply(id, {
          tasks: ofProject(setup.tasks, args.project_id),
          next: null,
        });
      case "mail.list":
        return reply(id, { messages: [], next: null });
      default:
        return refuse(id, "unsupported", { what: op });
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
                // Keep per-project role reads for the read-failure scenarios.
                features: [
                  "agents",
                  "accounts",
                  "tasks",
                  ...(setup.holdMissingAccount === true
                    ? ["account_plan"]
                    : []),
                  ...(setup.starts.length ? ["control"] : []),
                ],
                limits,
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

async function addCore(
  page: Page,
  roles: RoleSpec[],
  options: {
    projects: Common_Project[];
    tasks?: Common_TaskSummary[];
    unreadable?: Common_Project[];
    held?: Common_Project[];
    terminals?: Common_Terminal[];
    starts?: RoleSpec[];
    holdMissingAccount?: true | "legacy";
    coverStoppedPayers?: boolean;
    allowStoppedStart?: boolean;
    copyTarget?: string;
  },
) {
  await addCoreBridge<Setup>(page, coreBridge, {
    epoch,
    at,
    projects: options.projects,
    terminals: [
      ...roles
        .map(terminalOf)
        .filter(
          (item): item is Common_Terminal =>
            item !== null &&
            !options.terminals?.some((tab) => tab.id === item.id),
        ),
      ...(options.terminals ?? []),
    ],
    roles: roles.map(roleOf),
    accounts: [
      options.coverStoppedPayers
        ? {
            ...claudeAccount,
            sign_in: { ...claudeAccount.sign_in, method: "claude.ai" },
          }
        : claudeAccount,
      codexAccount,
      ...(options.holdMissingAccount ? [] : [qwenAccount]),
      longAccount,
    ],
    tasks: options.tasks ?? [],
    unreadable: (options.unreadable ?? []).map((item) => item.id),
    unreadableCode,
    held: (options.held ?? []).map((item) => item.id),
    holdMissingAccount: options.holdMissingAccount,
    coverStoppedPayers: options.coverStoppedPayers,
    allowStoppedStart: options.allowStoppedStart,
    copyTarget: options.copyTarget,
    starts: (options.starts ?? []).map((spec) => ({
      role: roleOf(spec),
      terminal: terminalOf(spec)!,
    })),
  });
}

// ------------------------------------------------------------------ Helpers

/** The document and every scroll container wider than its box. */
function horizontalOverflow(page: Page): Promise<string[]> {
  const width = page.viewportSize()?.width ?? 0;
  return page.evaluate((viewport) => {
    const found: string[] = [];
    const root = document.documentElement;
    const widest = Math.max(root.scrollWidth, window.innerWidth);
    if (widest > viewport) found.push(`document ${widest} > ${viewport}`);
    for (const element of document.querySelectorAll<HTMLElement>("body *")) {
      const { overflowX } = getComputedStyle(element);
      if (overflowX !== "auto" && overflowX !== "scroll") continue;
      if (element.scrollWidth > element.clientWidth + 1)
        found.push(
          `${element.tagName.toLowerCase()}.${element.className} ${element.scrollWidth} > ${element.clientWidth}`,
        );
    }
    return found;
  }, width);
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    window.scrollTo(0, 0);
  });
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(`${info.project.name}-${width}-agents-${name}.png`),
    animations: "disabled",
    fullPage: true,
  });
}

function heading(page: Page) {
  return page.getByRole("heading", { level: 2, name: "Агенты", exact: true });
}

/** A project's group: a region named by the project. */
function group(page: Page, name: string) {
  return page
    .locator(".global-roster")
    .getByRole("region", { name, exact: true });
}

/** A role's row: a link named by the role and its project. */
function row(page: Page, role: string, projectName: string) {
  return group(page, projectName).getByRole("link", {
    name: `${role} ${projectName}`,
    exact: true,
  });
}

function teamless(page: Page) {
  return group(page, "Проекты без ролей");
}

/** The cells of each row: on one line, or off it. */
function rowLines(rows: Locator) {
  return rows.evaluateAll((elements) =>
    elements.map((element) => {
      const cells = [
        ...element.querySelectorAll<HTMLElement>(
          ".agent-row-name, .agent-row-model, .agent-row-account, .agent-row-state, .agent-row-task",
        ),
      ].map((cell) => cell.getBoundingClientRect());
      const tops = cells.map((cell) => cell.top);
      return {
        cells: cells.length,
        spread: Math.max(...tops) - Math.min(...tops),
        tallest: Math.max(...cells.map((cell) => cell.height)),
      };
    }),
  );
}

async function expectOneLinePerRole(page: Page) {
  const lines = await rowLines(page.locator(".global-roster a.agent-row"));
  expect(lines.length).toBeGreaterThan(0);
  for (const line of lines) {
    expect(line.cells).toBe(5);
    expect(line.spread).toBeLessThan(6);
    expect(line.tallest).toBeLessThan(30);
  }
}

async function openAgents(page: Page, url: string) {
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(heading(page)).toBeVisible();
}

const solo = {
  ...project(90, "solo", "Single project", 0),
  agent_mode: "single",
} as const;
const handProject = {
  ...project(91, "hand", "Plain terminal project", 1),
  agent_mode: "single",
} as const;
const recoveryProject = {
  ...project(92, "recovery", "Recovery project", 0),
  agent_mode: "single",
} as const;
const soloStart: RoleSpec = {
  serial: 90,
  project: solo,
  key: "agent",
  title: "Агент",
  client: "claude_code",
  model: "claude-opus-5-5",
  state: "running",
  account: claudeAccount,
};
const adopted = { ...soloStart, serial: 91, project: handProject };
const interrupted = { ...soloStart, serial: 92, project: recoveryProject };
const handSession = uuid(6, 1);
const plainTab = {
  ...terminalOf(adopted)!,
  agent: undefined,
  generation: 3,
  shell: { program: "/bin/sh", args: [] },
  title: "Shell",
  title_user: null,
  hand_session: {
    client: adopted.client,
    account_id: claudeAccount.id,
    session_id: handSession,
  },
} satisfies Common_Terminal;
const stoppedTab = terminalOf(interrupted)!;
const lostTab = {
  ...stoppedTab,
  state: "lost",
  generation: 4,
  agent: {
    ...stoppedTab.agent!,
    session: {
      ...stoppedTab.agent!.session,
      id: uuid(6, 2),
      verification: "verified",
      resumable: true,
    },
  },
} satisfies Common_Terminal;

function actionCore(page: Page) {
  return addCore(page, [interrupted], {
    projects: [solo, handProject, recoveryProject],
    terminals: [plainTab, lostTab],
    starts: [soloStart, adopted],
  });
}

const longRunning = longRoles[0]!;
const referenceModel = terminalOf(longRunning)!;
const reportedModel = {
  ...referenceModel,
  agent: { ...referenceModel.agent!, observed_model: "claude-opus-5-6" },
} satisfies Common_Terminal;
const secondInterrupted = {
  ...interrupted,
  serial: 93,
  project: payments,
  key: "interrupted",
  title: "Прерванный агент",
};
const secondInterruptedTab = terminalOf(secondInterrupted)!;
const secondLostTab = {
  ...secondInterruptedTab,
  state: "lost",
  agent: {
    ...secondInterruptedTab.agent!,
    session: { ...lostTab.agent.session, id: uuid(6, 3) },
  },
} satisfies Common_Terminal;

function compactActionCore(page: Page, coverStoppedPayers = false) {
  return addCore(
    page,
    [...paymentRoles, longRunning, interrupted, secondInterrupted],
    {
      projects: [payments, longProject, recoveryProject],
      terminals: [reportedModel, lostTab, secondLostTab],
      tasks: [longTask],
      allowStoppedStart: true,
      coverStoppedPayers,
    },
  );
}

function projectWithoutRoles(page: Page, key: string) {
  return page.locator(`.global-roster-teamless li[data-project="${key}"]`);
}

function requests(page: Page) {
  return page.evaluate(
    () => (window as unknown as RosterRequests).rosterRequests,
  );
}

test(
  "keeps the targeted launch card visible when its account answer grows it after a terminal update",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 600 });
    const pm = paymentRoles[0]!;
    const design = paymentRoles[3]!;
    await addCore(
      page,
      [
        pm,
        ...Array.from({ length: 5 }, (_, index) => ({
          ...pm,
          key: `worker-${index}`,
          serial: 50 + index,
          title: `Worker ${index}`,
        })),
        design,
      ],
      { projects: [payments], holdMissingAccount: true },
    );
    await openAgents(page, "/?section=agents");
    // Chromium can otherwise restore the card's view through scroll anchoring.
    await page.addStyleTag({
      content: "* { overflow-anchor: none !important; }",
    });
    await row(page, design.title, payments.name).click();
    const card = page.locator('[data-role-key="design"] .saved-role-start');
    await expect(card).toBeFocused();
    await expect(card).toHaveAttribute("data-settling", "");
    await expect(card).toBeInViewport({ ratio: 1 });

    const pmTab = { ...terminalOf(pm)!, title: "PM refreshed" };
    await page.evaluate((terminal) => {
      (window as unknown as RosterScrollFixture).publishRosterTerminal(
        terminal,
      );
    }, pmTab);
    await expect(
      page.getByRole("button", { name: pmTab.title, exact: true }),
    ).toBeAttached();

    // A managed plan has only a status line while the account answer is held.
    // Put the bottom of that one-line card where a new row will clip it.
    await expect(card.getByRole("status")).toBeVisible();
    await expect(card.getByRole("button")).toHaveCount(0);
    // A scroll event alone does not cancel the product's resize observer.
    const pending = await card.evaluate((element) => {
      const pane = element.closest<HTMLElement>(".pane")!;
      const box = element.getBoundingClientRect();
      const line = element.querySelector('[role="status"]')!;
      pane.scrollTop += box.bottom - pane.getBoundingClientRect().bottom + 2;
      return {
        height: box.height,
        lineHeight: line.getBoundingClientRect().height,
      };
    });
    await expect(card).toBeInViewport({ ratio: 1 });
    await expect
      .poll(() =>
        page.evaluate(() =>
          (window as unknown as RosterScrollFixture).releaseMissingAccount(),
        ),
      )
      .toBe(true);
    await expect(
      card.getByRole("button", { name: "Добавить аккаунт" }),
    ).toBeVisible();
    await expect
      .poll(() =>
        card.evaluate((element) => element.getBoundingClientRect().height),
      )
      .toBeGreaterThanOrEqual(pending.height + pending.lineHeight);
    await expect(card).toBeFocused();
    await expect(
      card,
      "the grown account card stays above the viewport edge",
    ).toBeInViewport({ ratio: 1 });
  },
);

test(
  "keeps the targeted launch card visible when the pane clamps at the same final size",
  {
    annotation: {
      type: "why-engines",
      description:
        "The browser clamps its own scroll during the temporary height change.",
    },
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 600 });
    const pm = paymentRoles[0]!;
    const design = paymentRoles[3]!;
    await addCore(
      page,
      [
        pm,
        ...Array.from({ length: 5 }, (_, index) => ({
          ...pm,
          key: `worker-${index}`,
          serial: 50 + index,
          title: `Worker ${index}`,
        })),
        { ...design, serial: 60 },
      ],
      { projects: [payments], holdMissingAccount: "legacy" },
    );
    await openAgents(page, "/?section=agents");
    await page.addStyleTag({
      content: "* { overflow-anchor: none !important; }",
    });
    await row(page, design.title, payments.name).click();
    const card = page.locator('[data-role-key="design"] .saved-role-start');
    await expect(card).toBeFocused();
    await expect(card.getByRole("button", { name: "Повторить" })).toBeVisible();
    await expect(card.locator("xpath=ancestor::ul")).toHaveAttribute(
      "data-keeping",
      "",
    );

    const clamp = await card.evaluate(async (element) => {
      await document.fonts.ready;
      const frame = () =>
        new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
      const pane = element.closest<HTMLElement>(".pane")!;
      const list = element.closest(".roster")!;
      pane.scrollTop = pane.scrollHeight;
      await frame();
      await frame();
      const height = element.getBoundingClientRect().height;
      const before = list.getBoundingClientRect().height;
      const from = pane.scrollTop;
      const children = element.querySelectorAll<HTMLElement>(":scope > *");
      // Force layout while the contents are gone. Restore them in the same
      // task so the ResizeObserver sees the original height on its next turn.
      for (const child of children) child.style.display = "none";
      const clamped = pane.scrollTop;
      for (const child of children) child.style.removeProperty("display");
      return {
        before,
        height,
        from,
        clamped,
        after: list.getBoundingClientRect().height,
        clipped:
          element.getBoundingClientRect().bottom -
          pane.getBoundingClientRect().bottom,
      };
    });
    expect(clamp.clamped).toBeLessThan(clamp.from);
    expect(clamp.after).toBe(clamp.before);
    expect(clamp.clipped).toBeGreaterThan(0);

    await expect
      .poll(() =>
        page.evaluate(() =>
          (window as unknown as RosterScrollFixture).releaseMissingAccount(),
        ),
      )
      .toBe(true);
    await expect(
      card.getByRole("button", { name: "Добавить аккаунт" }),
    ).toBeVisible();
    expect(
      await card.evaluate((element) => element.getBoundingClientRect().height),
    ).toBe(clamp.height);
    expect(
      await card.evaluate(
        (element) => element.closest(".roster")!.getBoundingClientRect().height,
      ),
    ).toBe(clamp.before);
    await expect(card).toBeFocused();
    await expect(
      card,
      "the scroll clamp leaves the card in view",
    ).toBeInViewport({ ratio: 1 });
  },
);

test(
  "the empty roster describes single-agent projects as not started",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await addCore(page, [], { projects: [solo] });
    await openAgents(page, "/?section=agents");
    await expect(page.locator(".global-roster-empty .empty-title")).toHaveText(
      "Агенты не запущены",
    );
    await expect(group(page, "Проекты без настроенных агентов")).toBeVisible();
  },
);

test("single-agent project actions open the overview, start form and project mode", async ({
  page,
}) => {
  await actionCore(page);
  await openAgents(page, "/?section=agents");
  const entry = projectWithoutRoles(page, solo.key);
  await expect(group(page, "Проекты без настроенных агентов")).toBeVisible();
  await expect(
    entry.getByText("Агент не запущен", { exact: true }),
  ).toBeVisible();
  const launch = entry.getByRole("button", {
    name: "Запустить агента",
    exact: true,
  });
  const team = entry.getByRole("button", {
    name: "Собрать команду",
    exact: true,
  });
  await expect(launch).toHaveClass("primary");
  await expect(team).toHaveClass("quiet role-tab-team");

  await entry
    .getByRole("link", { name: "Открыть проект", exact: true })
    .click();
  await expect(page).toHaveURL(new RegExp(`[?&]project=${solo.id}(?:&|$)`));
  await expect(
    page.getByRole("tab", { name: "Обзор", exact: true }),
  ).toHaveAttribute("aria-selected", "true");
  await page.goBack();
  await expect(heading(page)).toBeVisible();

  await launch.click();
  const form = entry.getByRole("form", { name: "Агент", exact: true });
  await expect(
    form.getByRole("combobox", { name: "Программа агента" }),
  ).toBeVisible();
  await expect(form.getByRole("combobox", { name: "Аккаунт" })).toBeVisible();
  await expect(
    form.getByRole("combobox", { name: "Модель", exact: true }),
  ).toBeVisible();
  const submit = form.getByRole("button", {
    name: "Запустить Claude Code",
    exact: true,
  });
  await expect(submit).toBeFocused();
  await submit.click();
  await expect(row(page, "Agent", solo.name)).toBeVisible();
  expect(await requests(page)).toContainEqual({
    op: "agent.start",
    args: expect.objectContaining({
      project_id: solo.id,
      client: "claude_code",
      role: { key: "agent", title: "Agent" },
      cwd: { kind: "project" },
    }),
  });

  const hand = projectWithoutRoles(page, handProject.key);
  await hand
    .getByRole("button", { name: "Собрать команду", exact: true })
    .click();
  await expect(
    hand.getByRole("button", { name: "Сделать ролью", exact: true }),
  ).toBeVisible();
  await expect(hand.getByText("вне роли", { exact: true })).toBeVisible();
  await expect(page.locator(".global-roster-summary")).toContainText(
    "1 агент вне ролей",
  );
  await expect(
    hand.getByRole("button", { name: "Собрать команду", exact: true }),
  ).toHaveCount(0);
  expect(await requests(page)).toContainEqual({
    op: "project.set_agent_mode",
    args: { project_id: handProject.id, mode: "team" },
  });
});

test(
  "a project's hand-started Claude Code becomes its single agent",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await actionCore(page);
    await openAgents(page, "/?section=agents");
    const entry = projectWithoutRoles(page, handProject.key);
    await expect(entry.getByText("Claude Code", { exact: true })).toBeVisible();
    await expect(
      entry.getByText("Запущен вручную", { exact: true }),
    ).toBeVisible();
    await expect(page.locator(".global-roster-summary")).toContainText(
      "1 агент запущен вручную",
    );
    const adopt = entry.getByRole("button", {
      name: "Сделать агентом",
      exact: true,
    });
    await expect(adopt).toHaveClass("primary");
    await adopt.click();
    const form = entry.getByRole("form", {
      name: "Сделать агентом",
      exact: true,
    });
    await form.getByRole("checkbox").check();
    await form.getByRole("button", { name: "Продолжить", exact: true }).click();
    await expect(row(page, "Agent", handProject.name)).toBeVisible();
    await expect(entry).toHaveCount(0);
    await expect(page.locator(".global-roster-summary")).toHaveText(
      "2 роли в 2 проектах",
    );
    const sent = await requests(page);
    expect(sent.map(({ op }) => op)).toEqual(["terminal.list", "agent.start"]);
    expect(sent[1]?.args).toMatchObject({
      project_id: handProject.id,
      role: { key: "agent", title: "Agent" },
      resume_from_session: {
        terminal_id: plainTab.id,
        expect_generation: plainTab.generation,
        session_id: handSession,
        confirm_stop: true,
      },
    });
  },
);

test(
  "an interrupted role resumes directly from its row",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await actionCore(page);
    await openAgents(page, "/?section=agents");
    const role = row(page, interrupted.title, recoveryProject.name);
    await expect(role.locator(".agent-row-state")).toHaveText("Прерван");
    await role
      .locator("..")
      .getByRole("button", { name: "Продолжить", exact: true })
      .click();
    await expect(role.locator(".agent-row-state")).toHaveText("Работает");
    expect(await requests(page)).toContainEqual({
      op: "agent.relaunch",
      args: {
        role_id: lostTab.agent.role_id,
        expect_generation: lostTab.generation,
        session: "resume",
      },
    });
  },
);

test("ADE-1145 phone cards fit their content and desktop rows keep equal height", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 900 });
  await compactActionCore(page, true);
  await openAgents(page, "/?section=agents");
  const rows = page.locator(".global-roster li.roster-item").filter({
    has: page.locator("a.agent-row"),
  });
  await expect(rows).toHaveCount(7);
  expect(await horizontalOverflow(page)).toEqual([]);
  for (const card of await rows.all()) {
    const link = card.locator("a.agent-row");
    await expect(link).toBeVisible();
    const action = card.locator(".global-roster-relaunch");
    if (!(await action.count())) continue;
    await expect(action).toBeVisible();
    const linkBox = (await link.boundingBox())!;
    const actionBox = (await action.boundingBox())!;
    expect(actionBox.y).toBeGreaterThanOrEqual(linkBox.y + linkBox.height);
  }
  for (const width of [1024, 1440, 2560]) {
    await page.setViewportSize({ width, height: 900 });
    await expect
      .poll(
        async () => {
          const heights = await rows.evaluateAll((elements) =>
            elements.map((element) => element.getBoundingClientRect().height),
          );
          return Math.max(...heights) - Math.min(...heights);
        },
        { message: `row height difference at ${width}px` },
      )
      .toBeLessThanOrEqual(1);
  }
});

test("ADE-1145 Continue lines up just before the arrow across projects", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await compactActionCore(page);
  await openAgents(page, "/?section=agents");
  const links = [
    row(page, interrupted.title, recoveryProject.name),
    row(page, secondInterrupted.title, payments.name),
  ];
  const buttons = [];
  for (const link of links) {
    const button = link.locator("..").getByRole("button", {
      name: "Продолжить",
      exact: true,
    });
    await expect(button).toBeVisible();
    const box = (await button.boundingBox())!;
    const arrow = (await link.locator(".agent-row-open").boundingBox())!;
    expect(
      box.x + box.width,
      "action ends before the arrow",
    ).toBeLessThanOrEqual(arrow.x);
    expect(
      Math.abs(box.y + box.height / 2 - arrow.y - arrow.height / 2),
    ).toBeLessThanOrEqual(1);
    buttons.push(box);
  }
  expect(Math.abs(buttons[0]!.x - buttons[1]!.x)).toBeLessThanOrEqual(1);
});

test("ADE-1145 a stopped agent starts from its row once", async ({ page }) => {
  await compactActionCore(page);
  await openAgents(page, "/?section=agents");
  const stopped = paymentRoles[2]!;
  const link = row(page, stopped.title, payments.name);
  const button = link.locator("..").getByRole("button", {
    name: "Запустить",
    exact: true,
  });
  await expect(link.locator(".agent-row-state")).toHaveText("Остановлен");
  await button.click();
  await expect(link.locator(".agent-row-state")).toHaveText("Работает");
  await expect(button).toHaveCount(0);
  expect(
    (await requests(page)).filter(({ op }) => op === "agent.relaunch"),
  ).toEqual([
    expect.objectContaining({
      args: expect.objectContaining({
        role_id: roleOf(stopped).id,
        expect_generation: 1,
        session: "new",
      }),
    }),
  ]);
});

test("ADE-1145 running Codex and Antigravity name their session models without a status line", async ({
  page,
}) => {
  const codex: RoleSpec = { ...paymentRoles[1]!, state: "running" };
  const antigravity: RoleSpec = {
    ...paymentRoles[3]!,
    client: "antigravity",
    model: "gemini-3-pro",
    state: "running",
  };
  await addCore(page, [codex, antigravity], { projects: [payments] });
  await openAgents(page, "/?section=agents");
  await expect(
    row(page, codex.title, payments.name).locator(".agent-row-model"),
  ).toHaveText("Codex · GPT-6.2 Sol");
  await expect(
    row(page, antigravity.title, payments.name).locator(".agent-row-model"),
  ).toHaveText("Antigravity · Gemini 3 Pro");
});

test("ADE-1145 long names fit and a running model comes from the program", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await compactActionCore(page);
  await openAgents(page, "/?section=agents");
  const long = row(page, longRunning.title, longProject.name);
  await expect(long.locator(".agent-row-name")).toHaveAttribute(
    "title",
    longRunning.title,
  );
  await expect(long.locator(".agent-row-account")).toHaveAttribute(
    "title",
    longAccount.label,
  );
  await expect(long.locator(".agent-row-model")).toHaveText("Claude Opus 5.6");
  const unreported = row(page, "ПМ", payments.name);
  await expect(unreported.locator(".agent-row-model")).toContainText(
    /неизвестн/i,
  );
  expect(await horizontalOverflow(page)).toEqual([]);
});

for (const locale of ["ru", "en"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test(`global agent actions at ${width}px in ${locale}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.addInitScript((language) => {
        localStorage.setItem("ade.ui.language.v1", language);
      }, locale);
      await actionCore(page);
      await page.goto("/?section=agents");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      const team = projectWithoutRoles(page, solo.key).getByRole("button", {
        name: locale === "ru" ? "Собрать команду" : "Build a team",
        exact: true,
      });
      await expect(team).toHaveClass("quiet role-tab-team");
      await expect(team).toHaveCSS("border-top-color", "rgba(0, 0, 0, 0)");
      const openProject = projectWithoutRoles(page, solo.key).getByRole(
        "link",
        {
          name: locale === "ru" ? "Открыть проект" : "Open project",
          exact: true,
        },
      );
      await expect(openProject).toHaveClass("quiet role-tab-team");
      await expect(openProject).toHaveCSS("text-decoration-line", "none");
      await expect(team).toHaveCSS("text-decoration-line", "none");
      await expect(
        projectWithoutRoles(page, handProject.key).getByText(
          locale === "ru" ? "Запущен вручную" : "Started by hand",
          { exact: true },
        ),
      ).toBeVisible();
      await expect(
        projectWithoutRoles(page, handProject.key).getByRole("button", {
          name:
            locale === "ru" ? "Сделать агентом" : "Make it the project agent",
          exact: true,
        }),
      ).toBeVisible();
      await expect(
        group(page, recoveryProject.name).locator(
          ".global-roster-relaunch button",
        ),
      ).toBeEnabled();
      await expectColumns(page);
      if (width >= 1200)
        await expect(page.locator(".sections")).toBeInViewport();
      expect(await horizontalOverflow(page)).toEqual([]);
      await capture(page, info, `actions-${locale}`);
    });
  }
}

// -------------------------------------------------------------------- Tests

for (const { width, height } of [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
  { width: 2300, height: 1000 },
]) {
  const phone = width < 704;
  test.describe(`«Агенты» of every project at ${width}px`, () => {
    test.use({
      viewport: { width, height },
      isMobile: phone,
      hasTouch: phone,
    });

    test("demo: each project's agents, the worst case", async ({
      page,
    }, info) => {
      await openAgents(page, "/?data=worst&section=agents");
      const paymentsGroup = group(page, "payments-gateway");
      await expect(paymentsGroup.getByRole("link")).toHaveCount(12);
      await expect(paymentsGroup.locator(".count")).toHaveText("12");
      // Claude, Codex and Qwen in one project, each with its product name.
      await expect(
        row(page, "ПМ", "payments-gateway").locator(".agent-row-model"),
      ).toHaveText("Claude · Opus 5.5");
      await expect(
        row(page, "Воркер 1", "payments-gateway").locator(".agent-row-model"),
      ).toHaveText("Codex · GPT-6.2");
      const noAccount = row(page, "Воркер 5", "payments-gateway");
      await expect(noAccount.locator(".agent-row-model")).toHaveText(
        "Qwen · Qwen3 Coder",
      );
      await expect(noAccount.locator(".agent-row-account")).toHaveText(
        "нет аккаунта",
      );
      await expect(noAccount.locator(".agent-row-account")).toHaveAttribute(
        "data-missing",
        "",
      );
      // The raw model id is on hover where the product name stands for it.
      const longModel = page.locator(
        ".global-roster .agent-row-model[title='claude-opus-5-5-20261115-extended-thinking']",
      );
      await expect(longModel).toHaveCount(1);
      await expect(longModel).not.toHaveText(
        "claude-opus-5-5-20261115-extended-thinking",
      );
      await expect(page.locator(".global-roster a.agent-row")).toHaveCount(19);
      await expect(page.locator(".global-roster-summary")).toHaveText(
        "19 ролей в 3 проектах",
      );
      // The projects without a team: one line each, after the teams.
      await expect(teamless(page).getByRole("listitem")).toHaveCount(37);
      await expect(
        teamless(page).getByRole("listitem").filter({ hasText: "Склад" }),
      ).toContainText("нет ролей");
      expect(await horizontalOverflow(page)).toEqual([]);
      if (!phone) await expectOneLinePerRole(page);
      await capture(page, info, "demo-worst");
    });

    test("demo: no project has roles", async ({ page }, info) => {
      await openAgents(page, "/?data=empty&section=agents");
      await expect(page.locator(".global-roster-empty")).toContainText(
        "Ролей пока нет",
      );
      await expect(page.locator(".global-roster a.agent-row")).toHaveCount(0);
      expect(await horizontalOverflow(page)).toEqual([]);
      await capture(page, info, "demo-empty");
    });

    test("core: Claude, Codex and Qwen roles beside a project without any", async ({
      page,
    }, info) => {
      await addCore(page, paymentRoles, {
        projects: [payments, quiet],
        tasks: [paymentTask],
        terminals: paymentRoles.slice(0, 2).map((spec) => {
          const terminal = terminalOf(spec)!;
          return {
            ...terminal,
            agent: { ...terminal.agent!, observed_model: spec.model },
          };
        }),
      });
      await openAgents(page, "/?section=agents");
      const paymentsGroup = group(page, "Платёжный шлюз");
      await expect(paymentsGroup.getByRole("link")).toHaveCount(4);
      await expect(page.locator(".global-roster-summary")).toHaveText(
        "4 роли в 1 проекте",
      );

      const pm = row(page, "ПМ", "Платёжный шлюз");
      await expect(pm.locator(".agent-row-model")).toHaveText(
        "Claude Opus 5.5",
      );
      await expect(pm.locator(".agent-row-model")).toHaveAttribute(
        "title",
        "claude-opus-5-5",
      );
      await expect(pm.locator(".agent-row-account")).toHaveText(
        "Claude, основной",
      );
      await expect(pm.locator(".agent-row-state")).toHaveText("Работает");
      // The state's dot takes its tone's colour, as in the project's roster.
      expect(
        await pm
          .locator(".state-dot")
          .evaluate((dot) => getComputedStyle(dot).backgroundColor),
      ).not.toBe("rgba(0, 0, 0, 0)");
      // The task comes from the project's task journal.
      await expect(pm.locator(".agent-row-task")).toHaveText(
        "PAY-31 Экран оплаты картой",
      );

      const dev = row(page, "Разработчик", "Платёжный шлюз");
      await expect(dev.locator(".agent-row-model")).toHaveText(
        "Codex · GPT-6.2 Sol",
      );
      await expect(dev.locator(".agent-row-model")).toHaveAttribute(
        "title",
        "gpt-6.2-sol",
      );
      await expect(dev.locator(".agent-row-state")).toHaveText("Свободен");
      // No task: the cell says so rather than standing empty.
      await expect(dev.locator(".agent-row-task")).toHaveText("нет задачи");

      const review = row(page, "Ревьюер", "Платёжный шлюз");
      await expect(review.locator(".agent-row-model")).toHaveText(
        "Qwen3-Coder-Plus",
      );
      await expect(review.locator(".agent-row-account")).toHaveText(
        "Qwen, рабочий",
      );
      await expect(review.locator(".agent-row-state")).toHaveText("Остановлен");

      const design = row(page, "Дизайн", "Платёжный шлюз");
      await expect(design.locator(".agent-row-account")).toHaveText(
        "Выберем при запуске",
      );
      await expect(design.locator(".agent-row-state")).toHaveText(
        "Ждёт запуска",
      );

      await expect(teamless(page).getByRole("listitem")).toHaveCount(1);
      await expect(teamless(page).getByRole("listitem")).toContainText(
        "Пустой проект",
      );
      expect(await horizontalOverflow(page)).toEqual([]);
      if (!phone) {
        await expectOneLinePerRole(page);
        // A typical account label is whole on a wide screen.
        const cut = await page
          .locator(".global-roster .agent-row-account")
          .evaluateAll((cells) =>
            cells
              .filter((cell) => cell.scrollWidth > cell.clientWidth + 1)
              .map((cell) => cell.textContent),
          );
        expect(cut).toEqual([]);
      }
      await capture(page, info, "core");
    });

    test("core: no project has roles", async ({ page }, info) => {
      // The core holds back the roles of «Пустой проект» until released.
      await addCore(page, [], { projects: [quiet, archive], held: [quiet] });
      await openAgents(page, "/?section=agents");
      const items = teamless(page).getByRole("listitem");
      await expect(items).toHaveCount(1);
      await expect(items).toContainText("Архив");
      // A read still pending: no empty state, the page says it is reading.
      await expect(page.locator(".global-roster-reading")).toHaveText(
        "Читаем роли проектов…",
      );
      await expect(page.locator(".global-roster-empty")).toHaveCount(0);
      await page.evaluate(() =>
        (window as unknown as HeldRoles).releaseRoles(),
      );
      await expect(page.locator(".global-roster-empty")).toContainText(
        "Ролей пока нет",
      );
      await expect(page.locator(".global-roster-reading")).toHaveCount(0);
      // Each project without a team still has its line below.
      await expect(items).toHaveCount(2);
      for (const name of ["Пустой проект", "Архив"])
        await expect(items.filter({ hasText: name })).toContainText(
          "нет ролей",
        );
      expect(await horizontalOverflow(page)).toEqual([]);
      await capture(page, info, "core-empty");
    });

    test("core: the worst case, 26 roles and a project that cannot be read", async ({
      page,
    }, info) => {
      await addCore(page, [...longRoles, ...paymentRoles], {
        projects: [longProject, unreadable, payments, quiet],
        tasks: [longTask, paymentTask],
        unreadable: [unreadable],
      });
      await openAgents(page, "/?section=agents");
      const longGroup = group(page, longProject.name);
      await expect(longGroup.getByRole("link")).toHaveCount(22);
      await expect(page.locator(".global-roster a.agent-row")).toHaveCount(26);
      await expect(page.locator(".global-roster-summary")).toHaveText(
        "26 ролей в 2 проектах",
      );
      // The project that cannot be read says why, in its own place.
      const failed = page.locator(
        '.global-roster-failed[data-project="sklad"]',
      );
      await expect(failed).toContainText("Склад");
      // The core's reason, in the owner's words; its code on hover.
      const reason = failed.locator(".global-roster-failed-reason");
      await expect(reason).toHaveText(`Роли не прочитаны: ${unreadableText}`);
      await expect(reason).toHaveAttribute(
        "title",
        new RegExp(`^Код ответа: ${unreadableCode} · fixture: `),
      );
      await expect(group(page, "Платёжный шлюз").getByRole("link")).toHaveCount(
        4,
      );
      await expect(teamless(page).getByRole("listitem")).toHaveCount(1);

      const first = row(page, `${longRoleName} 1`, longProject.name);
      const name = first.locator(".agent-row-name");
      const nameText = name.locator(".agent-row-name-text");
      const number = name.locator(".agent-row-number");
      const account = first.locator(".agent-row-account");
      await expect(
        group(page, longProject.name).getByRole("heading", { level: 3 }),
      ).toHaveAttribute("title", longProject.name);
      await expect(name).toHaveAttribute("title", `${longRoleName} 1`);
      await expect(account).toHaveAttribute("title", longAccount.label);
      await expect(first.locator(".agent-row-task")).toHaveAttribute(
        "title",
        `${longTask.key} ${longTask.title}`,
      );
      const cut = await nameText.evaluate(
        (element) => element.scrollWidth > element.clientWidth + 1,
      );
      expect(cut).toBe(!phone);
      await expect(number).toHaveText("1");
      const nameBox = await nameText.boundingBox();
      const numberBox = await number.boundingBox();
      expect(nameBox).not.toBeNull();
      expect(numberBox).not.toBeNull();
      expect(
        Math.abs(
          nameBox!.y + nameBox!.height - (numberBox!.y + numberBox!.height),
        ),
      ).toBeLessThan(1);
      await expect(nameText).toHaveCSS("text-overflow", "ellipsis");
      await expect(account).toHaveCSS(
        "white-space",
        phone ? "normal" : "nowrap",
      );
      await expect(account).toHaveCSS("text-overflow", "ellipsis");
      if (phone) {
        expect(
          await account.evaluate(
            (cell) => cell.scrollWidth <= cell.clientWidth + 1,
          ),
        ).toBe(true);
        await expect(nameText).toHaveCSS("overflow-wrap", "normal");
        await expect(nameText).toHaveCSS("word-break", "normal");
      } else {
        expect(
          await name.evaluate(
            (element) =>
              element.getBoundingClientRect().width /
              Number.parseFloat(
                getComputedStyle(document.documentElement).fontSize,
              ),
          ),
        ).toBeGreaterThanOrEqual(9);
      }
      expect(await horizontalOverflow(page)).toEqual([]);
      if (!phone) await expectOneLinePerRole(page);
      await capture(page, info, "core-worst");
    });
  });
}

for (const { width, height } of [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
]) {
  const phone = width < 704;
  test.describe(`A role's row at ${width}px`, () => {
    test.use({
      viewport: { width, height },
      isMobile: phone,
      hasTouch: phone,
    });

    test("demo: opens the project's «Агенты» on that agent", async ({
      page,
    }) => {
      await openAgents(page, "/?data=worst&section=agents");
      await row(page, "Воркер 1", "payments-gateway").click();
      await expect(page).toHaveURL(/[?&]project=worst-payments-gateway(?:&|$)/);
      await expect(page).toHaveURL(/[?&]tab=agents(?:&|$)/);
      await expect(page).not.toHaveURL(/[?&](section|role)=/);
      const panel = page.getByRole("tabpanel", { name: "Агенты", exact: true });
      const title = panel.getByRole("heading", {
        level: 3,
        name: "Воркер 1",
        exact: true,
      });
      await expect(title).toBeVisible();
      // On the screen, not only in the page.
      await expect(title).toBeInViewport({ ratio: 1 });
      // Back returns to every project's agents.
      await page.goBack();
      await expect(heading(page)).toBeVisible();
      await expect(group(page, "payments-gateway")).toBeVisible();
    });

    test("core: opens the project's «Агенты» with focus on that role", async ({
      page,
    }) => {
      await addCore(page, paymentRoles, {
        projects: [payments, quiet],
        tasks: [paymentTask],
      });
      await openAgents(page, "/?section=agents");
      await row(page, "Разработчик", "Платёжный шлюз").click();
      await expect(page).toHaveURL(
        new RegExp(`[?&]project=${payments.id}(?:&|$)`),
      );
      await expect(page).toHaveURL(/[?&]tab=agents(?:&|$)/);
      await expect(page).not.toHaveURL(/[?&](section|role)=/);
      await expect(
        page.getByRole("tab", { name: "Агенты", exact: true }),
      ).toHaveAttribute("aria-selected", "true");
      const opener = page.locator(`[data-opener="roster:${uuid(2, 2)}"]`);
      await expect(opener).toBeFocused();
      // On the screen, not only in the page: a phone scrolls to it.
      await expect(opener).toBeInViewport({ ratio: 1 });

      // A role that never started: its «Запустить» takes the focus.
      await page.goBack();
      await row(page, "Дизайн", "Платёжный шлюз").click();
      const start = page
        .locator('[data-role-key="design"]')
        .getByRole("button", {
          name: "Запустить «Дизайн»",
        });
      await expect(start).toBeFocused();
      await expect(start).toBeInViewport({ ratio: 1 });
    });

    // ADE-479
    test("core: one Back returns to the same place of the list", async ({
      page,
    }) => {
      // The project above is read again on the way back, and is long.
      await addCore(page, [...longRoles, ...paymentRoles], {
        projects: [longProject, payments, solo],
        tasks: [paymentTask],
      });
      await openAgents(page, "/?section=agents");
      const entry = projectWithoutRoles(page, solo.key);
      const openProject = entry.getByRole("link", {
        name: "Открыть проект",
        exact: true,
      });
      for (const [link, id] of [
        [row(page, "Разработчик", "Платёжный шлюз"), payments.id],
        [openProject, solo.id],
      ] as const) {
        await expect(openProject).toBeVisible();
        await link.evaluate((element) =>
          element.scrollIntoView({ block: "center" }),
        );
        const top = (await link.boundingBox())!.y;
        const from = page.url();
        const length = await page.evaluate(() => history.length);
        await link.click();
        await expect(page).toHaveURL(new RegExp(`[?&]project=${id}(?:&|$)`));
        await expect(page.locator(".project-page")).toBeVisible();
        await expect(page).not.toHaveURL(/[?&]role=/);
        const opened = page.url();
        const after = await page.evaluate(() => history.length);
        // The second time round the forward entry is replaced.
        expect(after - length).toBe(id === payments.id ? 1 : 0);
        const returned = async () => {
          await page.goBack();
          await expect(link).toBeFocused();
          expect(page.url()).toBe(from);
          await expect
            .poll(async () => Math.abs((await link.boundingBox())!.y - top))
            .toBeLessThan(2);
        };
        await returned();
        await page.goForward();
        await expect(page.locator(".project-page")).toBeVisible();
        expect(page.url()).toBe(opened);
        await returned();
        expect(await page.evaluate(() => history.length)).toBe(after);
        // The owner goes on in the list, so the next way back is its own.
        await page.evaluate(() =>
          window.dispatchEvent(new WheelEvent("wheel")),
        );
      }
    });
  });
}

test("ADE-1133 a refused resume from Global Agents opens the project's account picker", async ({
  page,
}) => {
  await addCore(page, [interrupted], {
    projects: [recoveryProject],
    terminals: [lostTab],
    copyTarget: longAccount.id,
  });
  await openAgents(page, "/?section=agents");
  const role = row(page, interrupted.title, recoveryProject.name);
  await role
    .locator("..")
    .getByRole("button", { name: "Продолжить", exact: true })
    .click();
  const refusal = page.locator(".global-roster-refusal");
  await expect(refusal).toContainText(longAccount.label);
  await refusal
    .getByRole("button", { name: "Заменить агента", exact: true })
    .click();
  await expect(page).toHaveURL(new RegExp("project=" + recoveryProject.id));
  const form = page.getByRole("form", { name: "Заменить агента" });
  await expect(form.getByRole("combobox", { name: "Аккаунт" })).toBeFocused();
  expect(
    (await requests(page)).filter(({ op }) => op === "agent.relaunch"),
  ).toHaveLength(1);
});
