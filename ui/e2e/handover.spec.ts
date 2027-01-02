// S3-H5: the «Заменить агента» panel and the handover in the role tab's
// header (handover.md 5.1 to 5.4). The fake core answers the preview from the
// target the page asks about, records the relaunch and confirmation requests,
// and keeps the handover in `sessionStorage`, so a reload reads the same step.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import { expectModelLabel } from "./support/model-label";
import type {
  Common_Account,
  Common_AdapterHandover,
  Common_AdapterHandoverFile,
  Common_AdapterHandoverNotePreview,
  Common_AdapterHandoverPart,
  Common_Project,
  Common_Terminal,
  Common_account_plan_preview_result,
  Session_SandboxAvailability,
} from "../src/ipc/wire.generated";

// No case leans on another, so each free worker takes the next one: in one process this file was
// the longest of its part.
test.describe.configure({ mode: "parallel" });

const projectId = "01a254bc-f780-7001-8001-5eed00000101";
const sandboxId = "01a254bc-f780-7001-8001-5eed00000102";
const terminalId = "01a254bc-f780-7002-8002-5eed00000101";
const sandboxTerminalId = "01a254bc-f780-7002-8002-5eed00000102";
const roleId = "01a254bc-f780-7003-8003-5eed00000101";
const sandboxRoleId = "01a254bc-f780-7003-8003-5eed00000102";
const accountId = "01a254bc-f780-7004-8004-5eed00000101";
const secondAccountId = "01a254bc-f780-7004-8004-5eed00000102";
const codexAccountId = "01a254bc-f780-7004-8004-5eed00000103";
const handoverId = "01a254bc-f780-7010-8010-5eed00000101";
const epoch = "01a254bc-f780-7000-8000-5eed00000100";
const at = "2026-12-10T04:00:00.000Z";
// The page's clock: the step's time is read from it (handover.md 5.3).
const now = new Date("2026-12-10T10:00:00.000Z");
const later = (seconds: number) =>
  new Date(now.getTime() + seconds * 1000).toISOString();
const sha = "a".repeat(64);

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
    terminals: { running: 1 },
  },
  added_at: at,
};
const sandbox: Common_Project = {
  ...project,
  id: sandboxId,
  key: "sandbox",
  name: "Песочница",
  path: "/projects/sandbox",
  canonical_path: "/projects/sandbox",
  common_dir: "/projects/sandbox/.git",
  sandbox: true,
};

/** A Claude Code agent in the middle of a turn. */
const working: Common_Terminal = {
  id: terminalId,
  project_id: projectId,
  worktree_id: null,
  cwd: project.path,
  shell: { program: "/usr/bin/claude", args: [] },
  title: "Агент",
  title_user: "Агент",
  title_program: null,
  size: { cols: 80, rows: 24 },
  state: "running",
  generation: 1,
  process: null,
  exit: null,
  survivors: "none",
  output_epoch: epoch,
  seq_head: 0,
  attached: 0,
  position: 0,
  created_at: at,
  accounts: [
    { client: "claude_code", account_id: accountId, resolved_by: "role" },
  ],
  agent: {
    role_id: roleId,
    client: "claude_code",
    session_mode: "new",
    model: "claude-opus-5-5",
    effort: "high",
    state: "running",
    state_since: at,
    session: {
      client: "claude_code",
      id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
      bound_by: "launch",
      verification: "verified",
      resumable: true,
    },
    last_error: null,
    idle_confirmed_at: null,
    limit: null,
    usage: {
      input_tokens: 11200,
      output_tokens: 1300,
      cache_read_tokens: 0,
      cache_write_tokens: 0,
      reasoning_tokens: null,
    },
    notes: [],
  },
};
/** The same agent waiting for the owner. */
const idle: Common_Terminal = {
  ...working,
  agent: { ...working.agent!, state: "waiting_input", idle_confirmed_at: at },
};
/** The tab after the old agent stopped for the pack's check. */
const exited: Common_Terminal = {
  ...working,
  state: "exited",
  exit: {
    reason: "closed",
    status: { kind: "unix_code", code: 0 },
    forced: false,
    at,
  },
  agent: { ...working.agent!, state: "ended" },
};
/** The sandbox's stand-in, waiting for the owner. */
const sandboxTerminal: Common_Terminal = {
  ...idle,
  id: sandboxTerminalId,
  project_id: sandboxId,
  cwd: sandbox.path,
  title: "Агент песочницы",
  title_user: "Агент песочницы",
  accounts: [],
  agent: {
    ...idle.agent!,
    role_id: sandboxRoleId,
    model: "ade-replay",
    effort: null,
  },
};

const account: Common_Account = {
  id: accountId,
  client: "claude_code",
  label: "Рабочий аккаунт",
  kind: "subscription",
  overage: "none",
  limit_ceiling_percent: 90,
  home: {
    path: "/accounts/first",
    canonical_path: "/accounts/first",
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "signed_in",
    source: "vendor_status",
    method: "claude.ai",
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
const accounts: Common_Account[] = [
  account,
  {
    ...account,
    id: secondAccountId,
    label: "Вторая подписка",
    is_default: false,
    home: {
      ...account.home,
      path: "/accounts/second",
      canonical_path: "/accounts/second",
    },
  },
  {
    ...account,
    id: codexAccountId,
    client: "codex",
    label: "Codex рабочий",
    home: {
      ...account.home,
      path: "/accounts/codex",
      canonical_path: "/accounts/codex",
    },
    sign_in: { ...account.sign_in, method: "chatgpt" },
  },
];

const parts: Common_AdapterHandoverPart[] = [
  { kind: "header", state: "included", file: "README.md", bytes: 640 },
  {
    kind: "task",
    state: "included",
    file: "task.md",
    bytes: 1800,
    source: "task_record",
    detail: { title: "Экран замены агента" },
  },
  {
    kind: "worktree",
    state: "included",
    file: "worktree.md",
    bytes: 2400,
    detail: {
      branch: "dev/handover-panel",
      default_branch: "main",
      ahead_of_default: 3,
      behind_default: 0,
      commits_listed: 3,
      commits_more: 0,
      staged: 1,
      unstaged: 2,
      conflicted: 0,
      untracked: 1,
      diff: { files: 4, insertions: 120, deletions: 8 },
    },
  },
  {
    kind: "transcript",
    state: "included",
    file: "excerpt.md",
    bytes: 9200,
    detail: { turns: 12, items: 40, tool_results_left_out: 18 },
  },
  {
    kind: "instructions",
    state: "included",
    file: "instructions/AGENTS.md",
    bytes: 3100,
    detail: {
      files: [
        { path: "CLAUDE.md", state: "copied", bytes: 3100 },
        { path: "CLAUDE.local.md", state: "listed", reason: "personal" },
      ],
    },
  },
  {
    kind: "messages",
    state: "unavailable",
    file: "messages.md",
    bytes: 0,
    reason: "no_mailbox",
  },
  {
    kind: "sessions",
    state: "included",
    file: "sessions.md",
    bytes: 320,
    detail: { earlier: 2, transcript_path: false },
  },
];
const files: Common_AdapterHandoverFile[] = [
  {
    name: "README.md",
    text: "# Передача роли «Агент»\n\nПрочитайте файлы по порядку: задача, состояние ветки, конец разговора, инструкции проекта.\n",
  },
  {
    name: "task.md",
    text: "## Задача\n\nЭкран замены агента: панель, пакет, ход передачи и итог.\n",
  },
  {
    name: "worktree.md",
    text: "Ветка dev/handover-panel, 3 коммита впереди main.\nВ индексе 1 файл, изменено 2, новых 1.\n",
  },
  {
    name: "excerpt.md",
    text: "### Ход 11\nВладелец: проверь вёрстку панели на телефоне.\n\n### Ход 12\nАгент: панель собрана, осталась кнопка «Показать».\n",
  },
];

/** A handover of the working agent, to Codex, in the step given. */
function handover(
  phase: Common_AdapterHandover["phase"],
  patch: Partial<Common_AdapterHandover> = {},
): Common_AdapterHandover {
  return {
    id: handoverId,
    kind: "other_client",
    phase,
    phase_started_at: later(-42),
    deadline_at: null,
    input_held: false,
    confirm: true,
    from: {
      generation: 1,
      client: "claude_code",
      model: "claude-opus-5-5",
      effort: "high",
      account_id: accountId,
      session_id: working.agent!.session.id,
    },
    to: {
      generation: null,
      client: "codex",
      model: null,
      effort: null,
      account_id: null,
    },
    note: { state: "received", reason: null, bytes: 2100 },
    parts,
    pack_sha256: sha,
    pack_bytes: 18_432,
    pack_kept: true,
    failure: null,
    running: "none",
    created_at: later(-120),
    ended_at: null,
    ...patch,
  };
}

type Estimates = "answer" | "hold" | "refuse";
/** What the core answers a replacement it refuses before it admits it. */
type Refusal = {
  code: string;
  message: string;
  details: Record<string, unknown>;
};
type WorktreeSandbox = Session_SandboxAvailability["worktree"];

type Setup = FixtureBuild & {
  projects: Common_Project[];
  terminals: Common_Terminal[];
  accounts: Common_Account[];
  epoch: string;
  at: string;
  parts: Common_AdapterHandoverPart[];
  files: Common_AdapterHandoverFile[];
  handovers: Record<string, Common_AdapterHandover>;
  handoverId: string;
  excerptOnly: boolean;
  refusal?: Refusal;
  worktreeSandbox?: WorktreeSandbox;
  liveCatalog?: boolean;
  managedClaude?: boolean;
  savedCopyTarget?: boolean;
  longClaudeName?: boolean;
  secondAccountId: string;
  passiveCodexCatalog?: boolean;
  legacyClaudeCatalog?: boolean;
};

function handoverBridge({
  projects,
  terminals: initialTerminals,
  accounts,
  epoch,
  at,
  parts,
  files,
  handovers: initialHandovers,
  handoverId,
  excerptOnly,
  refusal,
  worktreeSandbox,
  liveCatalog,
  managedClaude,
  savedCopyTarget,
  longClaudeName,
  secondAccountId,
  passiveCodexCatalog,
  legacyClaudeCatalog,
  build,
  desktop,
}: Setup) {
  const key = "ade-e2e-handover";
  const saved = sessionStorage.getItem(key);
  const state = saved
    ? (JSON.parse(saved) as {
        terminals: Common_Terminal[];
        handovers: Record<string, Common_AdapterHandover>;
      })
    : { terminals: initialTerminals, handovers: initialHandovers };
  const save = () => sessionStorage.setItem(key, JSON.stringify(state));
  save();
  const core = {
    version: "0.1.0",
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
    build,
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
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const requests: { op: string; args: unknown }[] = [];
  const packAsks: unknown[] = [];
  // The relaunch or confirmation that waits for the handover's next step.
  let waiting:
    | { id: number; roleId: string; refusal?: Record<string, unknown> }
    | undefined;
  // How the core answers estimates: at once, held back until the test lets
  // them through, or refused.
  let estimates: Estimates = "answer";
  const held: (() => void)[] = [];
  const setEstimates = (mode: Estimates) => {
    estimates = mode;
    if (mode !== "hold") for (const answer of held.splice(0)) answer();
  };
  // The digest the core finds at the next start, after the owner's check.
  let changedTo: string | undefined;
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
  const refuse = (id: number, code: string, details: object = {}) =>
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
  const terminalOf = (role: string) =>
    state.terminals.find((each) => each.agent?.role_id === role);
  // Opt-in catalogue for the picker regression. A partial replacement is
  // visible to reads until the fixture publishes a complete result.
  let catalogState: "initial" | "partial" | "updated" = "initial";
  function switchCatalogDefault() {
    catalogState = "partial";
    for (const [index, row] of accounts.entries()) {
      if (row.client !== "claude_code") continue;
      const updated = { ...row, is_default: index === 1 };
      accounts[index] = updated;
      send({
        t: "evt",
        sub: 1,
        ev: ++ev,
        name: "account.updated",
        data: { account: updated },
      });
    }
  }
  function readLiveCatalog(accountId?: unknown) {
    const own = accounts.find(
      (row) =>
        row.client === "claude_code" &&
        (managedClaude && accountId !== undefined
          ? row.id === accountId
          : row.is_default),
    );
    const model = managedClaude
      ? own?.id === secondAccountId
        ? "claude-opus-5-6"
        : "claude-opus-5-5"
      : catalogState === "initial"
        ? "claude-opus-5-5"
        : "fixture-new-model";
    const efforts = managedClaude
      ? ["low", "medium", "high"]
      : catalogState === "initial"
        ? ["high"]
        : ["fixture-new-effort"];
    const valid = catalogState !== "partial" && (!managedClaude || !!own);
    return {
      default_model: valid ? model : null,
      models: valid
        ? [
            { id: model, output_micros_per_mtok: null, efforts },
            ...(longClaudeName
              ? [
                  {
                    id: "claude-opus-5-6[1m]",
                    output_micros_per_mtok: null,
                    efforts,
                  },
                ]
              : []),
          ]
        : [],
      efforts: [],
      catalog: {
        account_id: own?.id ?? null,
        account_kind: "subscription",
        source: valid ? "vendor_cache" : null,
        fetched_at: null,
        stale_at: null,
        published_on: null,
        refreshable: false,
        status: valid ? "ready" : "unavailable",
        error: valid ? null : "invalid_catalog",
      },
    };
  }
  const roleOf = (terminal: Common_Terminal) => ({
    id: terminal.agent!.role_id,
    project_id: terminal.project_id,
    key: "agent",
    title: terminal.title,
    client: terminal.agent!.client,
    model: terminal.agent!.model,
    effort: terminal.agent!.effort,
    worktree_id: null,
    terminal_id: terminal.id,
    session: terminal.agent!.session,
    history: [],
    state: terminal.agent!.state,
    created_at: at,
    updated_at: at,
    removed_at: null,
    ...(state.handovers[terminal.agent!.role_id]
      ? { handover: state.handovers[terminal.agent!.role_id] }
      : {}),
  });
  const updateTerminal = (next: Common_Terminal) => {
    state.terminals = state.terminals.map((each) =>
      each.id === next.id ? next : each,
    );
    save();
    send({
      t: "evt",
      sub: 1,
      ev: ++ev,
      name: "terminal.updated",
      data: { terminal: next },
    });
  };
  /** The next step of a role's handover, as the test drives it. */
  const step = (
    role: string,
    change: {
      handover?: Partial<Common_AdapterHandover>;
      terminal?: Partial<Common_Terminal>;
      agent?: Partial<NonNullable<Common_Terminal["agent"]>>;
      reply?: boolean;
      refusal?: Refusal;
    },
  ) => {
    const current = state.handovers[role];
    if (current && change.handover)
      state.handovers[role] = { ...current, ...change.handover };
    save();
    const terminal = terminalOf(role);
    if (terminal && (change.terminal || change.agent))
      updateTerminal({
        ...terminal,
        ...change.terminal,
        agent: { ...terminal.agent!, ...change.agent },
      });
    if (change.refusal && waiting?.roleId === role) {
      send({
        t: "res",
        id: waiting.id,
        ev,
        ok: false,
        error: { ...change.refusal, retryable: false, admitted: true },
      });
      waiting = undefined;
    }
    if (change.reply && waiting?.roleId === role) {
      const answered = terminalOf(role)!;
      if (waiting.refusal)
        send({
          t: "res",
          id: waiting.id,
          ev,
          ok: false,
          error: waiting.refusal,
        });
      else
        reply(waiting.id, {
          role: roleOf(answered),
          terminal: answered,
          handover: state.handovers[role],
        });
      waiting = undefined;
    }
  };
  /** What `agent.handover_pack` says about a target (handover.md 4.2). */
  const preview = (role: string, target: Record<string, unknown>) => {
    const terminal = terminalOf(role)!;
    const agent = terminal.agent!;
    const current = terminal.accounts?.find(
      (binding) => binding.client === agent.client,
    )?.account_id;
    const client = (target.client as string | undefined) ?? agent.client;
    const chosen = target.account_id as string | undefined;
    const resume =
      client !== agent.client
        ? { available: false, via: null, reasons: ["other_client"] }
        : chosen && current && chosen !== current
          ? {
              available: true,
              via: "move",
              reasons: [],
              checked: ["target", "home", "sign_in", "reading", "gates"],
            }
          : agent.session.resumable
            ? { available: true, via: "relaunch", reasons: [] }
            : { available: false, via: null, reasons: ["unverified"] };
    const running = terminal.state === "running";
    const turn = agent.state === "running";
    let note: Common_AdapterHandoverNotePreview = {
      possible_after_wait: false,
      eligible_now: false,
    };
    if (excerptOnly) {
      note = {
        ...note,
        reason: "no_note_transport",
        reason_now: "no_note_transport",
      };
    } else if (running) {
      note = {
        possible_after_wait: true,
        eligible_now: !turn,
        ...(turn ? { reason_now: "not_idle" } : {}),
      };
    } else {
      note = { ...note, reason: "not_running" };
    }
    return {
      estimate: true,
      resume: { checked: [], deferred: [], ...resume },
      note,
      confirm_default: client !== agent.client,
      parts,
    };
  };

  const passiveFeature = "account_model_catalog_passive";
  let passiveNegotiated = false;
  let codexCacheReplaced = false;
  const codexCatalogueReads: Record<string, unknown>[] = [];
  let codexRefreshes = 0;
  if (passiveCodexCatalog) {
    Object.assign(window, {
      ADE_HANDOVER_REPLACE_CODEX_CACHE: () => {
        codexCacheReplaced = true;
      },
      ADE_HANDOVER_CODEX_CATALOGUE_CALLS: () => ({
        foreground: codexCatalogueReads.filter((args) => args.passive !== true),
        passive: codexCatalogueReads.filter((args) => args.passive === true),
        refreshes: codexRefreshes,
      }),
    });
  }

  let holdPlan = false;
  const heldPlans: (() => void)[] = [];
  if (managedClaude) {
    Object.assign(window, {
      ADE_HANDOVER_HOLD_PLAN: (hold: boolean) => {
        holdPlan = hold;
        if (!hold) for (const reply of heldPlans.splice(0)) reply();
      },
    });
  }

  if (liveCatalog) {
    Object.assign(window, {
      ADE_HANDOVER_SWITCH_CATALOG: switchCatalogDefault,
      ADE_HANDOVER_COMPLETE_CATALOG: () => {
        catalogState = "updated";
      },
    });
  }

  Object.assign(window, {
    isTauri: true,
    ADE_HANDOVER_REQUESTS: () => requests,
    ADE_HANDOVER_PACK_ASKS: () => packAsks,
    ADE_HANDOVER_STEP: step,
    ADE_HANDOVER_ESTIMATES: setEstimates,
    ADE_HANDOVER_CHANGE_PACK: (next: string) => {
      changedTo = next;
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
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return desktop;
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
            if (frame.t === "hello") {
              const requested: unknown = Reflect.get(frame, "features");
              passiveNegotiated =
                passiveCodexCatalog === true &&
                Array.isArray(requested) &&
                requested.includes(passiveFeature);
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: [
                  "agents",
                  "accounts",
                  "account_model_catalog",
                  ...(managedClaude ? ["account_plan"] : []),
                  ...(passiveNegotiated ? [passiveFeature] : []),
                ],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            }
            if (frame.t !== "req") return null;
            const project = frame.args?.project_id as string | undefined;
            switch (frame.op) {
              case "core.status":
                reply(frame.id, {
                  ...status,
                  limits,
                  ...(worktreeSandbox
                    ? { sandbox: { worktree: worktreeSandbox } }
                    : {}),
                });
                break;
              case "events.subscribe":
                reply(frame.id, {
                  sub: 1,
                  cursor: { epoch, ev },
                  snapshot: {
                    core: status,
                    projects,
                    terminals: state.terminals,
                    operations: [],
                    worktrees: [],
                    accounts,
                  },
                });
                break;
              case "terminal.list":
                reply(frame.id, {
                  terminals: state.terminals.filter(
                    (each) => !project || each.project_id === project,
                  ),
                });
                break;
              case "worktree.list":
                reply(frame.id, { worktrees: [] });
                break;
              case "role.list":
                reply(frame.id, {
                  roles: state.terminals
                    .filter(
                      (each) =>
                        each.agent && (!project || each.project_id === project),
                    )
                    .map(roleOf),
                });
                break;
              case "account.list":
                reply(frame.id, { accounts });
                break;
              case "account.resolve": {
                const client = frame.args.client as string;
                if (client === "qwen_code") {
                  refuse(frame.id, "account_unusable", {
                    reason: "client_not_installed",
                  });
                  break;
                }
                const own = accounts.find((each) => each.client === client);
                if (!own) {
                  refuse(frame.id, "no_account");
                  break;
                }
                reply(frame.id, {
                  binding: {
                    client,
                    account_id: own.id,
                    resolved_by: "client_default",
                  },
                  account: own,
                });
                break;
              }
              case "account.project.get":
                reply(frame.id, {
                  settings: {
                    project_id: project,
                    auto_move: false,
                    allowed: [],
                  },
                });
                break;
              case "account.plan.get":
                reply(frame.id, {
                  revision: 1,
                  mode: "managed",
                  plan: { allowed: [], overflow: [], auto_move: false },
                  roles: [],
                  limits: [],
                });
                break;
              case "account.plan.preview": {
                const answer = {
                  outcome: null,
                  active: null,
                  choice: savedCopyTarget
                    ? {
                        account_id: secondAccountId,
                        client: "claude_code",
                        applies: true,
                        reason: null,
                        retry_at: null,
                      }
                    : null,
                  next: {
                    account_id: secondAccountId,
                    client: "claude_code",
                    model: "claude-opus-5-6",
                    transition:
                      frame.args.session === "new" ? "start" : "resume",
                  },
                  reason: null,
                  retry_at: null,
                  limits: [],
                  auto_move: false,
                  skipped: [],
                } satisfies Common_account_plan_preview_result;
                const send = () => reply(frame.id, answer);
                if (holdPlan) heldPlans.push(send);
                else send();
                break;
              }
              case "account.model_options": {
                if (passiveCodexCatalog && frame.args.client === "codex") {
                  codexCatalogueReads.push(frame.args);
                  const passive = frame.args.passive === true;
                  if (passive && !passiveNegotiated) {
                    refuse(frame.id, "invalid_argument");
                    break;
                  }
                  const updated = passive && codexCacheReplaced;
                  const model = updated
                    ? "fixture-codex-new-model"
                    : "gpt-5.5-codex";
                  reply(frame.id, {
                    default_model: model,
                    models: [
                      {
                        id: model,
                        output_micros_per_mtok: null,
                        efforts: updated
                          ? ["fixture-codex-new-effort"]
                          : ["high"],
                      },
                    ],
                    efforts: [],
                    catalog: {
                      account_id: frame.args.account_id,
                      account_kind: "subscription",
                      source: "vendor_cache",
                      fetched_at: at,
                      stale_at: null,
                      published_on: null,
                      refreshable: true,
                      status: updated ? "stale" : "ready",
                      error: null,
                    },
                  });
                  break;
                }
                if (
                  (liveCatalog || managedClaude) &&
                  frame.args.client === "claude_code"
                ) {
                  reply(frame.id, readLiveCatalog(frame.args.account_id));
                  break;
                }
                const codex = frame.args.client === "codex";
                let catalogueAccountId = frame.args.account_id ?? null;
                let catalogueAccountKind: Common_Account["kind"] =
                  "subscription";
                if (!codex) {
                  const role = frame.args.role_id;
                  const terminal = state.terminals.find(
                    (each) =>
                      role !== undefined &&
                      each.agent?.role_id === role &&
                      each.project_id === project,
                  );
                  if (
                    frame.args.client !== "claude_code" ||
                    (project &&
                      !projects.some((each) => each.id === project)) ||
                    (role !== undefined && !terminal)
                  ) {
                    refuse(frame.id, "no_account");
                    break;
                  }
                  const selected =
                    frame.args.account_id ??
                    terminal?.accounts?.find(
                      (binding) => binding.client === "claude_code",
                    )?.account_id;
                  const own = accounts.find(
                    (each) =>
                      each.client === "claude_code" &&
                      (selected === undefined
                        ? each.is_default
                        : each.id === selected),
                  );
                  if (!own) {
                    refuse(frame.id, "no_account");
                    break;
                  }
                  catalogueAccountId = own.id;
                  catalogueAccountKind = own.kind;
                }
                const legacy = !codex && legacyClaudeCatalog;
                reply(frame.id, {
                  default_model: codex ? "gpt-5.5-codex" : "claude-opus-5-5",
                  models: codex
                    ? [
                        {
                          id: "gpt-5.5-codex",
                          output_micros_per_mtok: 10_000_000,
                          efforts: null,
                        },
                      ]
                    : [
                        {
                          id: "claude-opus-5-5",
                          output_micros_per_mtok: 25_000_000,
                          efforts: null,
                        },
                        {
                          id: "claude-sonnet-5-5",
                          output_micros_per_mtok: 15_000_000,
                          efforts: null,
                        },
                      ],
                  efforts: ["low", "medium", "high", "xhigh", "max"],
                  catalog: {
                    account_id: catalogueAccountId,
                    account_kind: catalogueAccountKind,
                    source: codex
                      ? "vendor_cache"
                      : legacy
                        ? "ade_builtin"
                        : "configured",
                    fetched_at: null,
                    stale_at: null,
                    published_on: legacy ? "2026-12-17" : null,
                    refreshable: false,
                    status: codex ? "stale" : "ready",
                    error: null,
                  },
                });
                break;
              }
              case "agent.handover_pack": {
                packAsks.push(frame.args);
                const role = frame.args.role_id as string;
                if (frame.args.handover_id) {
                  const current = state.handovers[role];
                  if (!current?.pack_kept) {
                    reply(frame.id, {
                      handover_id: frame.args.handover_id,
                      pack_sha256: null,
                      changed: false,
                      pack_kept: false,
                      parts,
                    });
                    break;
                  }
                  reply(frame.id, {
                    handover_id: current.id,
                    pack_sha256: current.pack_sha256,
                    changed: false,
                    pack_kept: true,
                    parts: current.parts,
                    ...(frame.args.text ? { files } : {}),
                  });
                  break;
                }
                if (estimates === "refuse") {
                  refuse(frame.id, "internal");
                  break;
                }
                const answer = () =>
                  reply(frame.id, {
                    ...preview(
                      role,
                      frame.args.target as Record<string, unknown>,
                    ),
                    ...(frame.args.text ? { files } : {}),
                  });
                if (estimates === "hold") held.push(answer);
                else answer();
                break;
              }
              case "agent.relaunch": {
                requests.push({ op: frame.op, args: frame.args });
                const role = frame.args.role_id as string;
                const terminal = terminalOf(role)!;
                const asked = frame.args.handover as
                  { note: string; confirm: boolean } | undefined;
                if (
                  !asked &&
                  refusal?.details.reason === "claude_copy_approval" &&
                  !frame.args.account_id
                ) {
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: { ...refusal, retryable: false, admitted: false },
                  });
                  break;
                }
                if (!asked) {
                  updateTerminal({
                    ...terminal,
                    generation: terminal.generation + 1,
                  });
                  reply(frame.id, {
                    role: roleOf(terminalOf(role)!),
                    terminal: terminalOf(role),
                  });
                  break;
                }
                if (refusal) {
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: { ...refusal, retryable: false, admitted: false },
                  });
                  break;
                }
                const agent = terminal.agent!;
                const client = (frame.args.client as string) ?? agent.client;
                const wait = (frame.args.wait_ms as number | undefined) ?? 0;
                const started = new Date().toISOString();
                state.handovers[role] = {
                  id: handoverId,
                  kind:
                    client === agent.client ? "fresh_session" : "other_client",
                  phase: wait > 0 ? "waiting_idle" : "stopping",
                  phase_started_at: started,
                  deadline_at:
                    wait > 0 ? new Date(Date.now() + wait).toISOString() : null,
                  input_held: false,
                  confirm: asked.confirm,
                  from: {
                    generation: terminal.generation,
                    client: agent.client,
                    model: agent.model,
                    effort: agent.effort,
                    account_id:
                      terminal.accounts?.find(
                        (binding) => binding.client === agent.client,
                      )?.account_id ?? null,
                    session_id: agent.session.id,
                  },
                  to: {
                    generation: null,
                    client: client as Common_AdapterHandover["to"]["client"],
                    model: (frame.args.model as string | null) ?? null,
                    effort: (frame.args.effort as string | null) ?? null,
                    account_id: (frame.args.account_id as string) ?? null,
                  },
                  note:
                    asked.note === "request"
                      ? { state: "pending", reason: null, bytes: null }
                      : {
                          state: "skipped",
                          reason: "not_requested",
                          bytes: null,
                        },
                  parts: [],
                  pack_sha256: null,
                  pack_bytes: null,
                  pack_kept: false,
                  failure: null,
                  running: "outgoing",
                  created_at: started,
                  ended_at: null,
                };
                save();
                waiting = { id: frame.id, roleId: role };
                break;
              }
              case "agent.handover_confirm": {
                requests.push({ op: frame.op, args: frame.args });
                const role = frame.args.role_id as string;
                const current = state.handovers[role]!;
                const action = frame.args.action as string;
                if (action === "cancel") {
                  state.handovers[role] = {
                    ...current,
                    phase: "cancelled",
                    phase_started_at: new Date().toISOString(),
                    pack_kept: false,
                    ended_at: new Date().toISOString(),
                  };
                  save();
                  reply(frame.id, {
                    role: roleOf(terminalOf(role)!),
                    handover: state.handovers[role],
                  });
                  break;
                }
                state.handovers[role] = {
                  ...current,
                  phase: "starting",
                  phase_started_at: new Date().toISOString(),
                };
                save();
                // The pack's files changed after the check: the core builds it
                // again, returns to `confirming` with the new digest and refuses
                // this start (handover.md 3.2 `starting`, 4.3); the test steps.
                const rebuilt = changedTo;
                changedTo = undefined;
                waiting = {
                  id: frame.id,
                  roleId: role,
                  ...(rebuilt
                    ? {
                        refusal: {
                          code: "conflict",
                          message: "conflict",
                          retryable: false,
                          admitted: true,
                          details: {
                            reason: "pack_changed",
                            pack_sha256: rebuilt,
                          },
                        },
                      }
                    : {}),
                };
                break;
              }
              default:
                if (
                  passiveCodexCatalog &&
                  frame.op === "account.model_options_refresh" &&
                  frame.args.client === "codex"
                )
                  codexRefreshes++;
                refuse(frame.id, "unsupported");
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

type Step = {
  handover?: Partial<Common_AdapterHandover>;
  terminal?: Partial<Common_Terminal>;
  agent?: Partial<NonNullable<Common_Terminal["agent"]>>;
  reply?: boolean;
  /** Ends the admitted operation with this error. */
  refusal?: Refusal;
};

async function stepTo(page: Page, role: string, change: Step) {
  await page.evaluate(
    ([role, change]) =>
      (
        Reflect.get(window, "ADE_HANDOVER_STEP") as (
          role: string,
          change: Step,
        ) => void
      )(role, change),
    [role, change] as const,
  );
}

async function estimates(page: Page, mode: Estimates) {
  await page.evaluate(
    (mode) =>
      (
        Reflect.get(window, "ADE_HANDOVER_ESTIMATES") as (
          mode: Estimates,
        ) => void
      )(mode),
    mode,
  );
}

async function packAsks(page: Page) {
  return page.evaluate(() =>
    (Reflect.get(window, "ADE_HANDOVER_PACK_ASKS") as () => unknown[])(),
  );
}

/** Puts the pointer down on the control; the answer lifts it in place. */
async function pressDown(page: Page, control: Locator) {
  await control.scrollIntoViewIfNeeded();
  const box = await control.boundingBox();
  if (!box) throw new Error("Nothing to press");
  await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
  await page.mouse.down();
  return () => page.mouse.up();
}

/** What the page has been told is on the screen. */
async function drawn(page: Page) {
  await page.evaluate(
    () =>
      new Promise<void>((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
      ),
  );
}

async function requests(page: Page) {
  return page.evaluate(() =>
    (
      Reflect.get(window, "ADE_HANDOVER_REQUESTS") as () => {
        op: string;
        args: unknown;
      }[]
    )(),
  );
}

async function start(
  page: Page,
  width: number,
  options: {
    terminals?: Common_Terminal[];
    handovers?: Record<string, Common_AdapterHandover>;
    excerptOnly?: boolean;
    refusal?: Refusal;
    worktreeSandbox?: WorktreeSandbox;
    accounts?: Common_Account[];
    liveCatalog?: boolean;
    managedClaude?: boolean;
    savedCopyTarget?: boolean;
    longClaudeName?: boolean;
    passiveCodexCatalog?: boolean;
    legacyClaudeCatalog?: boolean;
  } = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.clock.setFixedTime(now);
  await addCoreBridge(page, handoverBridge, {
    projects: [project, sandbox],
    terminals: options.terminals ?? [working, sandboxTerminal],
    accounts: options.accounts ?? accounts,
    epoch,
    at,
    parts,
    files,
    handovers: options.handovers ?? {},
    handoverId,
    excerptOnly: options.excerptOnly ?? false,
    refusal: options.refusal,
    worktreeSandbox: options.worktreeSandbox,
    liveCatalog: options.liveCatalog,
    managedClaude: options.managedClaude,
    savedCopyTarget: options.savedCopyTarget,
    longClaudeName: options.longClaudeName,
    secondAccountId,
    passiveCodexCatalog: options.passiveCodexCatalog,
    legacyClaudeCatalog: options.legacyClaudeCatalog,
  });
}

/** The role's header on the single-agent page (adapters.md 9). */
async function singleAgent(page: Page) {
  await page.goto(`/?project=${projectId}`);
  const header = page
    .getByRole("region", { name: "Агент проекта" })
    .getByRole("region", { name: "Агент", exact: true });
  await expect(header).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  return header;
}

async function openPanel(
  header: Locator,
  label = "Заменить агента, модель или аккаунт…",
) {
  await header.getByRole("button", { name: "Ещё действия" }).click();
  await header.getByRole("button", { name: label, exact: true }).click();
  const form = header.getByRole("form", { name: "Заменить агента" });
  await expect(form).toBeVisible();
  return form;
}

async function choose(form: Locator, field: string, option: RegExp) {
  await form.getByRole("combobox", { name: field }).click();
  await form
    .getByRole("listbox", { name: field })
    .getByRole("option", { name: option })
    .click();
  await expect(form.getByRole("listbox", { name: field })).toHaveCount(0);
}

async function openManagedReplace(page: Page) {
  await start(page, 1440, { managedClaude: true, terminals: [idle] });
  return openPanel(await singleAgent(page));
}

async function holdManagedPlan(page: Page, hold: boolean) {
  await page.evaluate((hold) => {
    const setHold = Reflect.get(window, "ADE_HANDOVER_HOLD_PLAN") as (
      hold: boolean,
    ) => void;
    setHold(hold);
  }, hold);
}

async function chooseManagedDefault(form: Locator, model: Locator) {
  await expect(form.getByRole("combobox", { name: "Аккаунт" })).toContainText(
    "Вторая подписка",
  );
  await model.click();
  const menu = form.getByRole("listbox", { name: "Модель" });
  await expect(
    menu.getByRole("option", { name: /^Claude Opus 5\.6/ }),
  ).toBeVisible();
  await menu.getByRole("option", { name: /^По умолчанию/ }).click();
  await expect(menu).toHaveCount(0);
}

async function resumeOnSecondAccount(page: Page, saved: string | null) {
  await start(page, 1440, {
    managedClaude: true,
    terminals: [
      {
        ...idle,
        accounts: [
          {
            client: "claude_code",
            account_id: secondAccountId,
            resolved_by: "role",
          },
        ],
        agent: { ...idle.agent!, model: saved },
      },
    ],
  });
  const form = await openPanel(await singleAgent(page));
  await expect(
    form.getByRole("radio", { name: "Продолжить эту сессию" }),
  ).toBeChecked();
  await expect(form.getByRole("combobox", { name: "Аккаунт" })).toContainText(
    "Вторая подписка",
  );
  return form;
}

test("Replace on the same account clears the saved model on Default", async ({
  page,
}, info) => {
  const form = await resumeOnSecondAccount(page, "claude-opus-5-5");
  const model = form.getByRole("combobox", { name: "Модель", exact: true });
  await expect(model).toContainText("5.5");
  await chooseManagedDefault(form, model);
  const submit = form.getByRole("button", { name: "Заменить", exact: true });
  await expect(submit).toBeEnabled();
  await capture(form, info.outputPath("resume-cleared-model-1440.png"), true);
  const label = await model.innerText();
  await submit.click();
  await expect
    .poll(async () => (await requests(page)).at(-1))
    .toMatchObject({
      op: "agent.relaunch",
      args: {
        session: "resume",
        expect_account_id: secondAccountId,
        model: null,
      },
    });
  expect(label).toBe("По умолчанию · Claude Opus 5.6");
});

test("Replace on the same account names its default with no saved model", async ({
  page,
}) => {
  const form = await resumeOnSecondAccount(page, null);
  await choose(form, "Аккаунт", /^Вторая подписка/);
  await expect(
    form.getByRole("combobox", { name: "Модель", exact: true }),
  ).toHaveText("По умолчанию · Claude Opus 5.6");
});

test("Replace shows the plan model for a continuation without a saved account choice", async ({
  page,
}, info) => {
  const form = await openManagedReplace(page);
  await expect(
    form.getByRole("radio", { name: "Продолжить эту сессию" }),
  ).toBeChecked();
  const model = form.getByRole("combobox", { name: "Модель", exact: true });
  await chooseManagedDefault(form, model);
  const submit = form.getByRole("button", { name: "Заменить", exact: true });
  await expect(submit).toBeEnabled();
  const viewport = page.viewportSize()!;
  for (const width of [390, 1024, 1200, 1440]) {
    await page.setViewportSize({ ...viewport, width });
    await expect(model).toHaveText("По умолчанию · Claude Opus 5.6");
    const value = model.locator(".dropdown-value");
    await expect(value).toHaveCSS("text-overflow", "clip");
    await expect(value).toHaveCSS("white-space", "normal");
    await fitsWidth(page, width);
    await expectModelLabel(model, "Claude Opus 5.6");
    await capture(form, info.outputPath(`resume-model-${width}.png`), true);
  }
  const label = await model.innerText();
  await submit.click();
  await expect
    .poll(async () => (await requests(page)).at(-1))
    .toMatchObject({
      op: "agent.relaunch",
      args: {
        session: "resume",
        expect_account_id: secondAccountId,
        model: null,
      },
    });
  expect(label).toBe("По умолчанию · Claude Opus 5.6");
  await shot(page, {
    path: info.outputPath("after-replace.png"),
    animations: "disabled",
  });
});

test("@chromium Replace switches the model row to the fresh handover plan and sends the selected effort", async ({
  page,
}, info) => {
  const form = await openManagedReplace(page);
  await expect(
    form.getByRole("radio", { name: "Продолжить эту сессию" }),
  ).toBeChecked();
  const model = form.getByRole("combobox", { name: "Модель", exact: true });
  await chooseManagedDefault(form, model);
  await expect(model).toHaveText("По умолчанию · Claude Opus 5.6");
  await holdManagedPlan(page, true);
  await form
    .getByRole("radio", { name: "Новая сессия с передачей контекста" })
    .check();
  await expect(model).toHaveText("По умолчанию");
  const viewport = page.viewportSize()!;
  for (const width of [390, 1440]) {
    await page.setViewportSize({ ...viewport, width });
    await model.scrollIntoViewIfNeeded();
    await capture(
      form,
      info.outputPath(`fresh-model-pending-${width}.png`),
      true,
    );
  }
  await holdManagedPlan(page, false);
  await expect(model).toHaveText("По умолчанию · Claude Opus 5.6");
  await choose(form, "Усилие", /^Среднее$/);
  await expect(model).toHaveText("По умолчанию · Claude Opus 5.6");
  await expect(form.getByText(/Модель выберет adehq/)).toHaveCount(0);
  const submit = form.getByRole("button", { name: "Заменить", exact: true });
  await expect(submit).toBeEnabled();
  const label = await model.innerText();
  await page.setViewportSize({ ...viewport, width: 390 });
  await expectModelLabel(model, "Claude Opus 5.6");
  await capture(form, info.outputPath("fresh-model-390.png"), true);
  await page.setViewportSize(viewport);
  await expectModelLabel(model, "Claude Opus 5.6");
  await capture(form, info.outputPath("fresh-model-1440.png"), true);
  await submit.click();
  await expect
    .poll(async () => (await requests(page)).at(-1))
    .toMatchObject({
      op: "agent.relaunch",
      args: {
        session: "new",
        expect_account_id: secondAccountId,
        model: null,
        effort: "medium",
        handover: expect.any(Object),
      },
    });
  expect(label).toBe("По умолчанию · Claude Opus 5.6");
  await shot(page, {
    path: info.outputPath("after-replace.png"),
    animations: "disabled",
  });
});

test("@webkit Replace fits a longer Claude name after an explicit model change", async ({
  page,
}, info) => {
  const longAccount =
    "Вторая подписка Claude Code для проверки длинных названий и еженедельного лимита";
  await start(page, 1440, {
    managedClaude: true,
    terminals: [idle],
    longClaudeName: true,
    accounts: accounts.map((account) =>
      account.id === secondAccountId
        ? {
            ...account,
            label: longAccount,
            limits: {
              source: "claude_usage_control",
              read_at: at,
              verdict: "room",
              windows: [
                {
                  name: "week",
                  window_minutes: 10080,
                  reached: false,
                  used_percent: 22,
                  resets_at: null,
                },
              ],
            },
          }
        : account,
    ),
  });
  const form = await openPanel(await singleAgent(page));
  await form
    .getByRole("radio", { name: "Новая сессия с передачей контекста" })
    .check();
  await expect(form.getByRole("combobox", { name: "Аккаунт" })).toContainText(
    longAccount,
  );
  await choose(form, "Модель", /^Claude Opus 5\.6 \(1M\)$/);
  const model = form.getByRole("combobox", { name: "Модель", exact: true });
  await expect(model).toHaveText("Claude Opus 5.6 (1M)");
  const viewport = page.viewportSize()!;
  for (const width of [390, 1200, 1440]) {
    await page.setViewportSize({ ...viewport, width });
    await expectModelLabel(model, "Claude Opus 5.6 (1M)");
    await fitsWidth(page, width);
    await capture(
      form,
      info.outputPath(`explicit-claude-model-${width}.png`),
      true,
    );
    if (width !== 1440) {
      await model.click();
      const menu = form.getByRole("listbox", { name: "Модель", exact: true });
      await expect(
        menu.getByRole("option", { name: /^Claude Opus 5\.6 \(1M\)$/ }),
      ).toBeVisible();
      await shot(page, {
        path: info.outputPath(`ade-1141-ru-${width}-replace-models.png`),
        animations: "disabled",
      });
      await page.keyboard.press("Escape");
      await expect(menu).toHaveCount(0);
    }
  }
  await form.getByRole("button", { name: "Заменить", exact: true }).click();
  await expect
    .poll(async () => (await requests(page)).at(-1))
    .toMatchObject({
      op: "agent.relaunch",
      args: { session: "new", model: "claude-opus-5-6[1m]" },
    });
  await shot(page, {
    path: info.outputPath("explicit-claude-model-after-replace.png"),
    animations: "disabled",
  });
});

test("@chromium Replace offers the listed family’s efforts for a saved model outside the catalogue", async ({
  page,
}) => {
  const form = await openManagedReplace(page);
  await expect(form.getByRole("combobox", { name: "Аккаунт" })).toContainText(
    "Вторая подписка",
  );
  await expect(
    form.getByRole("combobox", { name: "Модель", exact: true }),
  ).toHaveText("Claude Opus 5.5");
  await form.getByRole("combobox", { name: "Усилие", exact: true }).click();
  const menu = form.getByRole("listbox", { name: "Усилие", exact: true });
  await expect(
    menu.getByRole("option", { name: "Среднее", exact: true }),
  ).toBeEnabled();
  await expect(
    menu.getByRole("option", { name: "Максимальное", exact: true }),
  ).toHaveCount(0);
  await menu.getByRole("option", { name: "Среднее", exact: true }).click();
  await expect(
    form.getByRole("combobox", { name: "Усилие", exact: true }),
  ).toHaveText("Среднее");
});

async function fitsWidth(page: Page, width: number) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
}

/**
 * From 44rem only the project's body scrolls, inside a window-high page, so
 * an element shot ends where the window does (review B5). For a desktop shot
 * the window grows to the element's bottom and gets its size back after.
 */
async function capture(
  target: Locator | Page,
  path: string,
  wholePage = false,
) {
  const size = "page" in target ? target.page().viewportSize() : null;
  if (!("page" in target) || !size || size.width < 704) {
    if (wholePage && "page" in target) {
      await shot(target.page(), {
        path,
        animations: "disabled",
        fullPage: true,
      });
    } else {
      await shot(target, { path, animations: "disabled" });
    }
    return;
  }
  const page = target.page();
  try {
    for (let attempt = 0; attempt < 4; attempt++) {
      const bottom = await target.evaluate((element) => {
        element.scrollIntoView({ block: "start" });
        return Math.ceil(element.getBoundingClientRect().bottom);
      });
      const height = page.viewportSize()?.height ?? size.height;
      if (bottom <= height) break;
      await page.setViewportSize({ width: size.width, height: bottom + 16 });
    }
    await shot(wholePage ? page : target, { path, animations: "disabled" });
  } finally {
    await page.setViewportSize(size);
  }
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`excerpt-only handover explains why the note is unavailable at ${width}px`, async ({
    page,
  }, info) => {
    await start(page, width, { excerptOnly: true });
    const header = await singleAgent(page);
    if (width >= 1024)
      await expect(page.locator("nav.rail .project-list")).toBeVisible();
    const form = await openPanel(header);
    await choose(form, "Программа агента", /^Codex/);
    const note = form.getByRole("checkbox", {
      name: "Попросить агента написать записку перед остановкой",
    });
    await expect(note).toBeDisabled();
    await expect(note).not.toBeChecked();
    await expect(note).toHaveAccessibleDescription(
      "агент не может получить запрос на записку",
    );
    await expect(
      form.getByRole("region", { name: "Что получит новый агент" }),
    ).toContainText(/конец разговора/i);
    await fitsWidth(page, width);
    await capture(
      header,
      info.outputPath(`handover-excerpt-${width}.png`),
      true,
    );
    await form.getByRole("button", { name: "Заменить", exact: true }).click();
    await expect
      .poll(async () => (await requests(page)).at(-1))
      .toMatchObject({
        op: "agent.relaunch",
        args: { handover: { note: "request", confirm: true } },
      });
  });
}

for (const width of [390, 1440]) {
  test(`the panel shows cases A, B, C and D and the pack at ${width}px`, async ({
    page,
  }, info) => {
    await start(page, width, { terminals: [idle, sandboxTerminal] });
    const header = await singleAgent(page);
    const form = await openPanel(header);
    const resume = form.getByRole("radio", { name: "Продолжить эту сессию" });
    const fresh = form.getByRole("radio", {
      name: "Новая сессия с передачей контекста",
    });
    const receives = form.getByRole("region", {
      name: "Что получит новый агент",
    });
    // Each shot waits for the core's estimate of its choice.
    const submit = form.getByRole("button", { name: "Заменить", exact: true });

    const model = form.getByRole("combobox", { name: "Модель" });
    // Case A: the session continues on another model.
    await expect(resume).toBeChecked();
    await choose(form, "Модель", /^Claude Sonnet 5\.5/);
    await expect(model).toHaveAttribute("title", "claude-sonnet-5-5");
    await expect(
      form.getByText(
        "Первый ответ на новой модели перечитает весь разговор без кэша",
      ),
    ).toBeVisible();
    await expect(receives).toContainText("Контекст остаётся в сессии");
    await fitsWidth(page, width);
    await expect(submit).toBeEnabled();
    await capture(header, info.outputPath(`handover-case-a-${width}.png`));

    // Case B: the session moves to another account of the same client.
    await choose(form, "Модель", /^Claude Opus 5\.5/);
    await expect(model).toHaveAttribute("title", "claude-opus-5-5");
    await choose(form, "Аккаунт", /^Вторая подписка/);
    await expect(resume).toBeChecked();
    await expect(
      form.getByText("Сессия переедет на другой аккаунт, как при переносе"),
    ).toBeVisible();
    await expect(
      form.getByText(
        "Аккаунт проверен по сохранённым данным, проверка повторится перед переносом",
      ),
    ).toBeVisible();
    await expect(submit).toBeEnabled();
    await capture(header, info.outputPath(`handover-case-b-${width}.png`));

    // Case C: another client gets the context as a file.
    await choose(form, "Программа агента", /^Codex/);
    await expect(resume).toBeDisabled();
    await expect(resume).toHaveAccessibleDescription(
      "Сессию Claude Code нельзя продолжить в Codex. Новый агент получит контекст файлом.",
    );
    await expect(fresh).toBeChecked();
    await expect(
      form.getByRole("checkbox", {
        name: "Показать перед запуском, что получит новый агент",
      }),
    ).toBeChecked();
    await expect(form.getByRole("combobox", { name: "Аккаунт" })).toContainText(
      "По умолчанию · Codex рабочий",
    );
    await expect(receives).toContainText("Экран замены агента");
    await expect(receives).toContainText("CLAUDE.local.md");
    await expect(receives).toContainText("почты ролей пока нет");
    await fitsWidth(page, width);
    await expect(submit).toBeEnabled();
    await capture(header, info.outputPath(`handover-case-c-${width}.png`));

    // «Показать»: the estimated pack's text, read-only.
    const show = receives.getByRole("button", { name: "Показать" });
    await show.click();
    await expect(show).toHaveAttribute("aria-expanded", "true");
    const pack = page.getByRole("region", { name: "Файлы для нового агента" });
    await expect(pack.getByText("Экран замены агента: панель")).toBeVisible();
    await expect(pack.getByRole("button", { name: "Назад" })).toBeFocused();
    await capture(
      width === 390 ? page : header,
      info.outputPath(`handover-pack-preview-${width}.png`),
    );
    await page.keyboard.press("Escape");
    await expect(pack).toHaveCount(0);
    await expect(show).toBeFocused();
    await expect(form).toBeVisible();

    // Case D: the same client in a new session with the pack.
    await choose(form, "Программа агента", /^Claude Code/);
    await expect(resume).toBeEnabled();
    await fresh.check();
    await expect(fresh).toBeChecked();
    await expect(
      form.getByRole("checkbox", {
        name: "Показать перед запуском, что получит новый агент",
      }),
    ).not.toBeChecked();
    await expect(
      form.getByRole("checkbox", {
        name: "Попросить агента написать записку перед остановкой",
      }),
    ).toBeChecked();
    await expect(submit).toBeEnabled();
    await capture(header, info.outputPath(`handover-case-d-${width}.png`));
    expect(await requests(page)).toEqual([]);
  });

  test(`a replacement during a turn waits for a pause and is sent on the sandbox at ${width}px`, async ({
    page,
  }, info) => {
    await start(page, width);
    const header = await singleAgent(page);
    const form = await openPanel(header);
    const note = form.getByRole("checkbox", {
      name: "Попросить агента написать записку перед остановкой",
    });
    const wait = form.getByRole("radio", { name: /^Дождаться паузы/ });
    const stopNow = form.getByRole("radio", {
      name: "Остановить и применить сейчас",
    });
    const resume = form.getByRole("radio", { name: "Продолжить эту сессию" });

    await form
      .getByRole("radio", { name: "Новая сессия с передачей контекста" })
      .check();
    await expect(wait).toBeChecked();
    // Stopping at once while the agent works leaves no room for its note.
    await stopNow.check();
    await expect(note).toBeDisabled();
    await expect(note).toHaveAccessibleDescription("агент сейчас работает");
    await expect(form.getByText("Текущий шаг агента прервётся")).toBeVisible();
    // Waiting for a pause makes the note possible again.
    await wait.check();
    await expect(note).toBeEnabled();
    await expect(note).toBeChecked();
    await expect(note).toHaveAccessibleDescription(
      "Займёт один ответ агента на текущем аккаунте, до 5 минут",
    );
    // Another client: continuing becomes unavailable, with its reason.
    await expect(resume).toBeEnabled();
    await choose(form, "Программа агента", /^Codex/);
    await expect(resume).toBeDisabled();
    await expect(resume).toHaveAccessibleDescription(
      "Сессию Claude Code нельзя продолжить в Codex. Новый агент получит контекст файлом.",
    );
    await expect(
      form.getByRole("button", { name: "Заменить", exact: true }),
    ).toBeEnabled();
    await capture(header, info.outputPath(`handover-turn-${width}.png`));
    expect(await requests(page)).toEqual([]);

    // The sandbox: its stand-in, no account or model to choose.
    await page.goto(`/?project=${sandboxId}&tab=terminals`);
    const stand = page.getByRole("region", {
      name: "Агент песочницы",
      exact: true,
    });
    await expect(stand).toBeVisible();
    const sandboxForm = await openPanel(stand, "Заменить агента…");
    await expect(
      sandboxForm.getByRole("combobox", { name: "Аккаунт" }),
    ).toHaveCount(0);
    await expect(
      sandboxForm.getByRole("combobox", { name: "Модель" }),
    ).toHaveCount(0);
    await sandboxForm
      .getByRole("radio", { name: "Новая сессия с передачей контекста" })
      .check();
    await expect(
      sandboxForm.getByRole("checkbox", {
        name: "Попросить агента написать записку перед остановкой",
      }),
    ).toBeChecked();
    await sandboxForm
      .getByRole("textbox", { name: "Что передать дополнительно" })
      .fill("Проверь кнопку «Показать» на телефоне.");
    await expect(
      sandboxForm.getByRole("button", { name: "Заменить", exact: true }),
    ).toBeEnabled();
    await capture(stand, info.outputPath(`handover-sandbox-${width}.png`));
    await sandboxForm
      .getByRole("button", { name: "Заменить", exact: true })
      .click();
    await expect(sandboxForm).toHaveCount(0);
    await expect
      .poll(() => requests(page))
      .toEqual([
        {
          op: "agent.relaunch",
          args: {
            role_id: sandboxRoleId,
            expect_generation: 1,
            session: "new",
            wait_ms: 600_000,
            handover: {
              note: "request",
              owner_note: "Проверь кнопку «Показать» на телефоне.",
              confirm: false,
            },
          },
        },
      ]);
    await expect(stand.getByText("Ждём паузы агента…")).toBeVisible();
    await expect(stand.getByText("осталось 10:00")).toBeVisible();
  });

  test(`each step of a handover reads the same after a reload at ${width}px`, async ({
    page,
  }, info) => {
    await start(page, width);
    const header = await singleAgent(page);
    const form = await openPanel(header);
    await choose(form, "Программа агента", /^Codex/);
    // The core's estimate has arrived: the note and the check are on.
    await expect(
      form.getByRole("checkbox", {
        name: "Попросить агента написать записку перед остановкой",
      }),
    ).toBeChecked();
    await expect(
      form.getByRole("checkbox", {
        name: "Показать перед запуском, что получит новый агент",
      }),
    ).toBeChecked();
    await expect(form).toContainText("Начнётся на «Codex рабочий»");
    await form.getByRole("button", { name: "Заменить", exact: true }).click();
    await expect(form).toHaveCount(0);
    await expect
      .poll(async () => (await requests(page)).at(-1))
      .toEqual({
        op: "agent.relaunch",
        args: {
          role_id: roleId,
          expect_generation: 1,
          session: "new",
          client: "codex",
          expect_account_id: codexAccountId,
          model: null,
          effort: null,
          wait_ms: 600_000,
          handover: { note: "request", confirm: true },
        },
      });

    const stop = header.getByRole("button", { name: "Остановить" });
    const more = header.getByRole("button", { name: "Ещё действия" });
    const expectStep = async (label: string, time?: string) => {
      const line = header.locator(".handover-step");
      await expect(line.getByRole("status")).toHaveText(label);
      if (time) await expect(line.locator(".handover-time")).toHaveText(time);
      else await expect(line.locator(".handover-time")).toHaveCount(0);
    };

    await expectStep("Ждём паузы агента…", "осталось 10:00");
    await expect(stop).toBeEnabled();
    await capture(header, info.outputPath(`handover-step-wait-${width}.png`));

    // A minute later the agent pauses and writes its note: 0:42 of 5:00,
    // input held. Each step starts after the one before it, as in the core;
    // the page keeps the record whose step started last.
    const noteAt = new Date(now.getTime() + 60_000);
    const since = (seconds: number) =>
      new Date(noteAt.getTime() + seconds * 1000).toISOString();
    await page.clock.setFixedTime(noteAt);
    await stepTo(page, roleId, {
      handover: {
        phase: "requesting_note",
        phase_started_at: since(-42),
        deadline_at: since(258),
        input_held: true,
      },
      agent: { state: "waiting_input", idle_confirmed_at: since(-43) },
    });
    await expectStep("Агент пишет записку…", "0:42 из 5:00");
    await expect(stop).toBeEnabled();
    await capture(header, info.outputPath(`handover-step-note-${width}.png`));
    await page.reload();
    await expectStep("Агент пишет записку…", "0:42 из 5:00");
    await expect(stop).toBeEnabled();
    await more.click();
    // ADE-483: in its place, grey, with the reason above the items.
    await expect(
      header.getByRole("button", {
        name: "Заменить агента, модель или аккаунт…",
        exact: true,
      }),
    ).toBeDisabled();
    await expect(
      header.getByText(
        "Идёт передача агента. Эти действия станут доступны, когда она закончится или вы остановите агента.",
        { exact: true },
      ),
    ).toBeVisible();
    await more.click();

    for (const [phase, label, name, started] of [
      ["stopping", "Останавливаем агента…", "stop", -3],
      ["building", "Собираем контекст…", "build", -2],
    ] as const) {
      await stepTo(page, roleId, {
        handover: {
          phase,
          phase_started_at: since(started),
          deadline_at: null,
          input_held: true,
        },
      });
      await expectStep(label);
      await capture(
        header,
        info.outputPath(`handover-step-${name}-${width}.png`),
      );
    }

    // `confirming`: the old agent stopped, the pack waits for the owner.
    await stepTo(page, roleId, {
      handover: {
        phase: "confirming",
        phase_started_at: since(-1),
        input_held: false,
        note: { state: "received", reason: null, bytes: 2100 },
        parts,
        pack_sha256: "b".repeat(64),
        pack_bytes: 18_432,
        pack_kept: true,
        running: "none",
      },
      terminal: { state: "exited", exit: exited.exit },
      agent: { state: "ended" },
      reply: true,
    });
    const ready = header.getByText(
      "Собрано, что получит новый агент: 18 КБ. Проверьте перед запуском Codex.",
    );
    const review = header.getByRole("button", {
      name: "Проверить и запустить",
    });
    await expect(ready).toBeVisible();
    await expect(review).toBeVisible();
    await page.reload();
    await expect(ready).toBeVisible();
    await expect(review).toBeVisible();
    await expect(review).toHaveAttribute("aria-expanded", "false");
    await capture(header, info.outputPath(`handover-confirming-${width}.png`));

    // «Запустить Codex»: the incoming agent starts.
    await review.click();
    const pack = page.getByRole("region", { name: "Файлы для Codex" });
    await expect(
      pack.getByText("Уйдёт в OpenAI вместе с первым сообщением нового агента"),
    ).toBeVisible();
    await pack.getByRole("button", { name: "Запустить Codex" }).click();
    await expectStep("Запускаем Codex…");
    await capture(
      header,
      info.outputPath(`handover-step-starting-${width}.png`),
    );
    expect((await requests(page)).at(-1)).toEqual({
      op: "agent.handover_confirm",
      args: {
        role_id: roleId,
        handover_id: handoverId,
        action: "start",
        pack_sha256: "b".repeat(64),
      },
    });
  });

  test(`the confirmation and the result at ${width}px`, async ({
    page,
  }, info) => {
    await start(page, width, {
      terminals: [exited, sandboxTerminal],
      handovers: { [roleId]: handover("confirming") },
    });
    const header = await singleAgent(page);
    const review = header.getByRole("button", {
      name: "Проверить и запустить",
    });
    await review.click();
    await expect(review).toHaveAttribute("aria-expanded", "true");
    const pack = page.getByRole("region", { name: "Файлы для Codex" });
    await expect(pack.getByRole("heading", { name: "task.md" })).toBeVisible();
    await expect(
      pack.getByRole("button", { name: "Запустить Codex" }),
    ).toBeEnabled();
    await expect(
      pack.getByRole("button", { name: "Отменить передачу" }),
    ).toBeEnabled();
    await capture(
      width === 390 ? page : header,
      info.outputPath(`handover-confirm-${width}.png`),
    );
    await pack.getByRole("button", { name: "Запустить Codex" }).click();
    await expect(pack).toHaveCount(0);

    // `done`: the new Codex agent runs in the same tab.
    await stepTo(page, roleId, {
      handover: {
        phase: "done",
        phase_started_at: later(0),
        to: {
          generation: 2,
          client: "codex",
          model: null,
          effort: null,
          account_id: codexAccountId,
        },
        running: "incoming",
        ended_at: later(0),
      },
      terminal: { state: "running", exit: null, generation: 2 },
      agent: {
        client: "codex",
        model: "gpt-5.5-codex",
        effort: null,
        state: "running",
      },
      reply: true,
    });
    const result = header.locator(".handover-result");
    await expect(result).toContainText(
      "Передано: задача, состояние ветки, конец разговора и ещё 3 (18 КБ)",
    );
    const passed = result.getByRole("button", { name: "Что передано" });
    await expect(passed).toBeVisible();
    await capture(header, info.outputPath(`handover-done-${width}.png`));
    await passed.click();
    await expect(
      page
        .getByRole("region", { name: "Что передано" })
        .getByRole("heading", { name: "README.md" }),
    ).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(passed).toBeFocused();
    await result.getByRole("button", { name: "Скрыть итог передачи" }).click();
    await expect(result).toHaveCount(0);
  });

  // What no width changes runs at one width.
  if (width === 390)
    test(
      `«Заменить» waits for the estimate of the chosen target at ${width}px`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        await start(page, width, { terminals: [idle, sandboxTerminal] });
        const header = await singleAgent(page);
        const form = await openPanel(header);
        const submit = form.getByRole("button", {
          name: "Заменить",
          exact: true,
        });
        const resume = form.getByRole("radio", {
          name: "Продолжить эту сессию",
        });
        await expect(resume).toBeChecked();
        await expect(submit).toBeEnabled();

        // Review B1: while the estimate for the second account is on its way the
        // panel does not know whether the session can move, so it sends nothing.
        await estimates(page, "hold");
        await choose(form, "Аккаунт", /^Вторая подписка/);
        await expect(submit).toBeDisabled();
        await expect(submit).toHaveAccessibleDescription(
          "adehq ещё собирает, что получит новый агент.",
        );
        expect(await requests(page)).toEqual([]);

        await estimates(page, "answer");
        await expect(submit).toBeEnabled();
        await expect(resume).toBeChecked();
        await expect(
          form.getByText("Сессия переедет на другой аккаунт, как при переносе"),
        ).toBeVisible();
        await submit.click();
        await expect
          .poll(async () => (await requests(page)).at(-1))
          .toMatchObject({
            op: "agent.relaunch",
            args: {
              role_id: roleId,
              expect_generation: 1,
              session: "resume",
              account_id: secondAccountId,
              wait_ms: 600_000,
            },
          });
      },
    );

  // ADE-511: the browser drops a click when the form moves between the press
  // and the release, and the replacement then waits instead of stopping.
  test(`a press lasts while the estimate arrives at ${width}px`, async ({
    page,
  }) => {
    await start(page, width);
    const header = await singleAgent(page);
    const form = await openPanel(header);
    const submit = form.getByRole("button", { name: "Заменить", exact: true });
    const stopNow = form.getByRole("radio", {
      name: "Остановить и применить сейчас",
    });
    const bar = form.locator(".handover-actions");
    await expect(submit).toBeEnabled();

    const asked = (await packAsks(page)).length;
    await estimates(page, "hold");
    await choose(form, "Аккаунт", /^Вторая подписка/);
    await expect
      .poll(async () => (await packAsks(page)).length)
      .toBeGreaterThan(asked);
    await expect(submit).toBeDisabled();
    const barBefore = await bar.boundingBox();
    const release = await pressDown(page, stopNow);
    const before = await stopNow.boundingBox();
    await estimates(page, "answer");
    await drawn(page);
    expect(await stopNow.boundingBox()).toEqual(before);
    await release();
    await expect(stopNow).toBeChecked();
    await expect(submit).toBeEnabled();
    await expect(stopNow).toBeChecked();
    expect((await bar.boundingBox())?.height).toBe(barBefore?.height);
    await submit.click();
    await header.getByRole("button", { name: "Да, заменить" }).click();
    await expect
      .poll(async () => (await requests(page)).at(-1))
      .toMatchObject({
        op: "agent.relaunch",
        args: { session: "resume", account_id: secondAccountId, wait_ms: 0 },
      });
  });

  test(`a press lasts while the estimate takes the session away at ${width}px`, async ({
    page,
  }) => {
    await start(page, width, { terminals: [idle, sandboxTerminal] });
    const header = await singleAgent(page);
    const form = await openPanel(header);
    const submit = form.getByRole("button", { name: "Заменить", exact: true });
    const resume = form.getByRole("radio", { name: "Продолжить эту сессию" });
    const stopNow = form.getByRole("radio", {
      name: "Остановить и применить сейчас",
    });
    await expect(submit).toBeEnabled();

    const asked = (await packAsks(page)).length;
    await estimates(page, "hold");
    await stepTo(page, roleId, {
      agent: {
        idle_confirmed_at: later(0),
        session: { ...idle.agent!.session, resumable: false },
      },
    });
    await expect
      .poll(async () => (await packAsks(page)).length)
      .toBeGreaterThan(asked);
    await expect(submit).toBeDisabled();
    const release = await pressDown(page, stopNow);
    const before = await stopNow.boundingBox();
    await estimates(page, "answer");
    await drawn(page);
    expect(await stopNow.boundingBox()).toEqual(before);
    await release();
    // The answer is drawn once the press is over.
    await expect(resume).toBeDisabled();
    await expect(submit).toBeEnabled();
    await expect(stopNow).toBeChecked();
    await submit.click();
    await header.getByRole("button", { name: "Да, заменить" }).click();
    await expect
      .poll(async () => (await requests(page)).at(-1))
      .toMatchObject({
        op: "agent.relaunch",
        args: { session: "new", wait_ms: 0 },
      });
  });

  if (width === 390)
    test(
      `a new session pressed before the estimate stays chosen at ${width}px`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        // The header holds the session back until the core's answer frees it, so
        // the new session is already checked when it is pressed.
        await start(page, width, {
          terminals: [
            { ...idle, agent: { ...idle.agent!, notes: ["lease_held"] } },
            sandboxTerminal,
          ],
        });
        const header = await singleAgent(page);
        await estimates(page, "hold");
        const form = await openPanel(header);
        const submit = form.getByRole("button", {
          name: "Заменить",
          exact: true,
        });
        const resume = form.getByRole("radio", {
          name: "Продолжить эту сессию",
        });
        const fresh = form.getByRole("radio", {
          name: "Новая сессия с передачей контекста",
        });
        await expect(resume).toBeDisabled();
        await expect(fresh).toBeChecked();
        await fresh.click();
        await estimates(page, "answer");
        await expect(submit).toBeEnabled();
        await expect(resume).toBeEnabled();
        await expect(fresh).toBeChecked();
        await submit.click();
        await expect
          .poll(async () => (await requests(page)).at(-1))
          .toMatchObject({ op: "agent.relaunch", args: { session: "new" } });
      },
    );

  test(`«Заменить» stays closed after a refused estimate until one arrives at ${width}px`, async ({
    page,
  }, info) => {
    await start(page, width, { terminals: [idle, sandboxTerminal] });
    const header = await singleAgent(page);
    const form = await openPanel(header);
    const submit = form.getByRole("button", { name: "Заменить", exact: true });
    const resume = form.getByRole("radio", { name: "Продолжить эту сессию" });
    const retry = form.getByRole("button", { name: "Повторить запрос" });
    await expect(resume).toBeChecked();
    await expect(submit).toBeEnabled();
    await expect(retry).toHaveCount(0);

    // Review 2 B1: the core refuses the estimate for the second account. With
    // no answer the panel cannot tell whether the session moves, so it keeps
    // «Заменить» closed and offers to ask again.
    await estimates(page, "refuse");
    await choose(form, "Аккаунт", /^Вторая подписка/);
    await expect(retry).toBeVisible();
    await expect(submit).toBeDisabled();
    await expect(submit).toHaveAccessibleDescription(
      "Заменить нельзя, пока adehq не соберёт, что получит новый агент: повторите запрос.",
    );
    // Without the answer continuing reads as unavailable, so the section
    // says what is missing.
    await expect(
      form.getByText(
        "Не удалось собрать, что получит новый агент. Повторите запрос.",
      ),
    ).toBeVisible();
    await fitsWidth(page, width);
    await capture(
      header,
      info.outputPath(`handover-estimate-refused-${width}.png`),
    );
    expect(await requests(page)).toEqual([]);

    await estimates(page, "answer");
    await retry.click();
    await expect(submit).toBeEnabled();
    await expect(retry).toHaveCount(0);
    await expect(resume).toBeChecked();
    await expect(
      form.getByText("Сессия переедет на другой аккаунт, как при переносе"),
    ).toBeVisible();
    await submit.click();
    await expect
      .poll(async () => (await requests(page)).at(-1))
      .toMatchObject({
        op: "agent.relaunch",
        args: {
          role_id: roleId,
          expect_generation: 1,
          session: "resume",
          account_id: secondAccountId,
          wait_ms: 600_000,
        },
      });
  });

  if (width === 390)
    test(
      `a pack changed at the start opens its check again at ${width}px`,
      { tag: "@nightly-webkit" },
      async ({ page }) => {
        const rebuilt = "c".repeat(64);
        await start(page, width, {
          terminals: [exited, sandboxTerminal],
          handovers: { [roleId]: handover("confirming") },
        });
        const header = await singleAgent(page);
        await header
          .getByRole("button", { name: "Проверить и запустить" })
          .click();
        const pack = page.getByRole("region", { name: "Файлы для Codex" });
        const launch = pack.getByRole("button", { name: "Запустить Codex" });
        await expect(
          pack.getByRole("heading", { name: "task.md" }),
        ).toBeVisible();
        await expect(launch).toBeEnabled();

        // Review B4: a file changed after the check. The core builds the pack
        // again, returns to `confirming` and refuses the start with
        // `pack_changed`; the check opens again on the new pack, with a notice.
        await page.evaluate(
          (next) =>
            (
              Reflect.get(window, "ADE_HANDOVER_CHANGE_PACK") as (
                sha: string,
              ) => void
            )(next),
          rebuilt,
        );
        await launch.click();
        const line = header.locator(".handover-step").getByRole("status");
        await expect(line).toHaveText("Запускаем Codex…");
        await expect(pack).toHaveCount(0);
        await stepTo(page, roleId, {
          handover: { phase: "building", phase_started_at: later(1) },
        });
        await expect(line).toHaveText("Собираем контекст…");
        await expect(pack).toHaveCount(0);
        await stepTo(page, roleId, {
          handover: {
            phase: "confirming",
            phase_started_at: later(2),
            pack_sha256: rebuilt,
          },
          reply: true,
        });
        await expect(
          pack.getByText(
            "Файлы изменились, adehq собрал их заново. Проверьте ещё раз.",
          ),
        ).toBeVisible();
        await expect(
          pack.getByRole("heading", { name: "task.md" }),
        ).toBeVisible();
        await expect(launch).toBeEnabled();
        await expect(
          header.getByRole("button", { name: "Проверить и запустить" }),
        ).toHaveAttribute("aria-expanded", "true");

        await launch.click();
        await expect
          .poll(() => requests(page))
          .toEqual([
            {
              op: "agent.handover_confirm",
              args: {
                role_id: roleId,
                handover_id: handoverId,
                action: "start",
                pack_sha256: sha,
              },
            },
            {
              op: "agent.handover_confirm",
              args: {
                role_id: roleId,
                handover_id: handoverId,
                action: "start",
                pack_sha256: rebuilt,
              },
            },
          ]);
      },
    );

  test(`a failed handover says where it stopped and offers to continue at ${width}px`, async ({
    page,
  }, info) => {
    await start(page, width, {
      terminals: [exited, sandboxTerminal],
      handovers: {
        [roleId]: handover("failed", {
          failure: { code: "spawn_failed", phase: "starting" },
          running: "none",
          ended_at: later(-5),
        }),
      },
    });
    const header = await singleAgent(page);
    const result = header.locator(".handover-result");
    await expect(result).toContainText(
      "Передача не удалась на шаге «запуск нового агента»: новый агент не запустился.",
    );
    await expect(result).toContainText("Агент остановлен, новый не запущен");
    await expect(
      result.getByRole("button", { name: "Продолжить" }),
    ).toBeVisible();
    await capture(header, info.outputPath(`handover-failed-${width}.png`));
  });

  test(`the panel is reachable by keyboard with visible focus at ${width}px`, async ({
    page,
  }, info) => {
    await start(page, width, { terminals: [idle, sandboxTerminal] });
    const header = await singleAgent(page);
    const more = header.getByRole("button", { name: "Ещё действия" });
    await more.focus();
    await page.keyboard.press("Enter");
    const item = header.getByRole("button", {
      name: "Заменить агента, модель или аккаунт…",
      exact: true,
    });
    await item.focus();
    await page.keyboard.press("Enter");
    const form = header.getByRole("form", { name: "Заменить агента" });
    await expect(
      form.getByRole("combobox", { name: "Программа агента" }),
    ).toBeFocused();
    await form
      .getByRole("radio", { name: "Новая сессия с передачей контекста" })
      .focus();
    await page.keyboard.press("Space");
    await expect(
      form.getByRole("radio", { name: "Новая сессия с передачей контекста" }),
    ).toBeChecked();
    // The note's checkbox takes focus once the core's estimate has arrived.
    await expect(
      form.getByRole("checkbox", {
        name: "Попросить агента написать записку перед остановкой",
      }),
    ).toBeEnabled();

    // Tab walks every control of the panel up to «Заменить».
    const reached: string[] = [];
    for (let count = 0; count < 40; count++) {
      await page.keyboard.press("Tab");
      const focused = await page.evaluate(() => {
        const element = document.activeElement as HTMLElement | null;
        if (!element) return null;
        const style = getComputedStyle(element);
        return {
          name:
            element.getAttribute("aria-label") ??
            element.closest("label")?.textContent?.trim() ??
            element.textContent?.trim() ??
            "",
          tag: element.tagName,
          visible:
            element.matches(":focus-visible") &&
            style.outlineStyle !== "none" &&
            style.outlineWidth !== "0px",
          inside: Boolean(element.closest("form")),
        };
      });
      if (!focused?.inside) break;
      reached.push(focused.name);
      expect(focused.visible, `focus visible on ${focused.name}`).toBe(true);
      if (focused.name === "Заменить") break;
    }
    expect(reached).toEqual(
      expect.arrayContaining([
        "Попросить агента написать записку перед остановкой",
        "Показать перед запуском, что получит новый агент",
        "Показать",
        "Заменить",
      ]),
    );
    await expect(
      form.getByRole("button", { name: "Заменить", exact: true }),
    ).toBeFocused();
    await capture(header, info.outputPath(`handover-focus-${width}.png`));
    await page.keyboard.press("Escape");
    await expect(form).toHaveCount(0);
    await expect(more).toBeFocused();
  });
}

// ADE-191 B1: a handover that failed while ADE shut down says so in the
// handover's words, not with the shared «Ядро останавливается».
test(
  "a handover failed by an adehq restart names adehq, not the core",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await start(page, 1440, {
      terminals: [exited, sandboxTerminal],
      handovers: {
        [roleId]: handover("failed", {
          failure: { code: "shutting_down", phase: "starting" },
          running: "none",
          ended_at: later(-5),
        }),
      },
    });
    const header = await singleAgent(page);
    const result = header.locator(".handover-result");
    await expect(result).toContainText(
      "Передача не удалась на шаге «запуск нового агента»: adehq перезапускался.",
    );
    await expect(result).not.toContainText(/ядр/i);
  },
);

// Review B3: on a phone the pack covers the page, so Tab and Shift+Tab go
// round inside it and never reach the panel under it.
test("the estimated pack keeps the keyboard inside it on a phone", async ({
  page,
}) => {
  await start(page, 390, { terminals: [idle, sandboxTerminal] });
  const header = await singleAgent(page);
  const form = await openPanel(header);
  // The pack is shown for a new session; continuing keeps the context.
  await form
    .getByRole("radio", { name: "Новая сессия с передачей контекста" })
    .check();
  const show = form
    .getByRole("region", { name: "Что получит новый агент" })
    .getByRole("button", { name: "Показать" });
  await expect(show).toBeEnabled();
  await show.focus();
  await page.keyboard.press("Enter");
  const pack = page.getByRole("region", { name: "Файлы для нового агента" });
  const back = pack.getByRole("button", { name: "Назад" });
  const body = pack.getByRole("group", { name: "Файлы для нового агента" });
  await expect(pack.getByText("Экран замены агента: панель")).toBeVisible();
  await expect(back).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(body).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(back).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(body).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(back).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(pack).toHaveCount(0);
  await expect(show).toBeFocused();
});

test("the pack's check keeps the keyboard inside it on a phone", async ({
  page,
}) => {
  await start(page, 390, {
    terminals: [exited, sandboxTerminal],
    handovers: { [roleId]: handover("confirming") },
  });
  const header = await singleAgent(page);
  const review = header.getByRole("button", { name: "Проверить и запустить" });
  await review.focus();
  await page.keyboard.press("Enter");
  const pack = page.getByRole("region", { name: "Файлы для Codex" });
  const back = pack.getByRole("button", { name: "Назад" });
  const cancel = pack.getByRole("button", { name: "Отменить передачу" });
  await expect(
    pack.getByRole("button", { name: "Запустить Codex" }),
  ).toBeEnabled();
  await expect(back).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(cancel).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(back).toBeFocused();
  await page.keyboard.press("Shift+Tab");
  await expect(cancel).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(pack).toHaveCount(0);
  await expect(review).toBeFocused();
  expect(await requests(page)).toEqual([]);
});

// ADE-431: a refused replacement says why, at once and after the core
// admitted it, with the core's own message and what became of the old agent.
const refusals = {
  "bubblewrap-missing": {
    reason: "bubblewrap_missing",
    message: "Install Bubblewrap to use the worktree sandbox",
    ru: "Для запуска в песочнице нужен Bubblewrap (bwrap). Установите Bubblewrap или выключите песочницу.",
    en: "Worktree sandbox could not start because Bubblewrap (bwrap) is missing. Install Bubblewrap or choose Off.",
  },
  "setup-failed": {
    reason: "sandbox_setup_failed",
    message:
      "Bubblewrap could not open a PTY in a private namespace. Check user namespaces and mount permissions",
    ru: "Песочница не запускается на этом компьютере. Чаще всего система не разрешает bwrap создавать «user namespaces». Найдите в справке системы, как это разрешить, или попросите администратора. Песочницу можно и выключить.",
    en: "The sandbox does not start on this computer. Most often the system does not let bwrap create “user namespaces”. Look up in the system's documentation how to allow it, or ask the administrator. You can also turn the sandbox off.",
  },
  "no-own-text": {
    reason: "not_found",
    message: "The terminal could not start",
    ru: undefined,
    en: undefined,
  },
} as const;
/** ADE-660: the core's message stands where the words above it leave the cause open. */
const refusalDetail = (
  code: string,
  { reason, message }: (typeof refusals)[keyof typeof refusals],
) =>
  [code, ...(reason === "bubblewrap_missing" ? [] : [message]), reason].join(
    " · ",
  );
const refusalWords = {
  ru: {
    card: "Агент проекта",
    more: "Ещё действия",
    menu: "Заменить агента, модель или аккаунт…",
    title: "Заменить агента",
    fresh: "Новая сессия с передачей контекста",
    submit: "Заменить",
    sandbox: "Песочница рабочей копии",
    off: "Выключено",
    on: "Включено",
    code: "Код ответа: spawn_failed",
    unknown: "adehq ответил ошибкой spawn_failed.",
    stopping:
      "Передача не удалась на шаге «остановка агента»: новый агент не запустился.",
    starting:
      "Передача не удалась на шаге «запуск нового агента»: новый агент не запустился.",
    outgoing: "Прежний агент продолжает работать.",
    none: "Агент остановлен, новый не запущен",
    steps: {
      waiting_idle: "Ждём паузы агента…",
      stopping: "Останавливаем агента…",
    },
  },
  en: {
    card: "Project agent",
    more: "More actions",
    menu: "Replace agent, model, or account…",
    title: "Replace agent",
    fresh: "New session with the context handed over",
    submit: "Replace",
    sandbox: "Worktree sandbox",
    off: "Off",
    on: "On",
    code: "Response code: spawn_failed",
    unknown: "adehq answered with error spawn_failed.",
    stopping:
      "The handover failed at “stopping the agent”: the new agent did not start.",
    starting:
      "The handover failed at “starting the new agent”: the new agent did not start.",
    outgoing: "The previous agent keeps working.",
    none: "The agent is stopped, and no new one started",
    steps: {
      waiting_idle: "Waiting for the agent to pause…",
      stopping: "Stopping the agent…",
    },
  },
};

/** The single agent's card; the terminals tab holds a folded header too. */
async function roleHeader(page: Page, language: "ru" | "en") {
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await page.goto(`/?project=${projectId}`);
  const header = page
    .getByRole("region", { name: refusalWords[language].card })
    .getByRole("region", { name: "Агент", exact: true });
  await expect(header).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  return header;
}

async function openReplace(header: Locator, language: "ru" | "en") {
  const words = refusalWords[language];
  await header.getByRole("button", { name: words.more, exact: true }).click();
  await header.getByRole("button", { name: words.menu, exact: true }).click();
  const form = header.getByRole("form", { name: words.title });
  await expect(form).toBeVisible();
  return form;
}

/** Frames of the header at each width; its lines stay inside their block. */
async function refusalFrames(
  page: Page,
  header: Locator,
  block: Locator,
  lines: readonly string[],
  path: (width: number) => string,
) {
  for (const width of [390, 1024, 1200, 1440]) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    if (width >= 1024)
      await expect(page.locator("nav.rail .project-list")).toBeVisible();
    await expect(block).toBeVisible();
    await expect(block.locator("p")).toHaveText(lines);
    await fitsWidth(page, width);
    expect(
      await block.evaluate(
        (element) => element.scrollWidth <= element.clientWidth,
      ),
    ).toBe(true);
    await capture(header, path(width), true);
  }
}

for (const language of ["ru", "en"] as const) {
  const words = refusalWords[language];
  for (const [name, refused] of Object.entries(refusals)) {
    test(`a replacement refused at once with ${name} says why in ${language}`, async ({
      page,
    }, info) => {
      await start(page, 390, {
        terminals: [idle, sandboxTerminal],
        refusal: {
          code: "spawn_failed",
          message: refused.message,
          details: { platform_code: refused.reason },
        },
      });
      const header = await roleHeader(page, language);
      const form = await openReplace(header, language);
      await form.getByRole("radio", { name: words.fresh }).check();
      const submit = form.getByRole("button", {
        name: words.submit,
        exact: true,
      });
      await expect(submit).toBeEnabled();
      await submit.click();
      const block = header.locator(".core-error");
      const lines = [
        refused[language] ?? words.unknown,
        words.outgoing,
        refusalDetail(words.code, refused),
      ];
      await refusalFrames(page, header, block, lines, (width) =>
        info.outputPath(`ade-431-${name}-now-${language}-${width}.png`),
      );
    });

    test(`a handover that failed later with ${name} says why in ${language}`, async ({
      page,
    }, info) => {
      // Bubblewrap is checked again before the stop, so that agent still runs.
      const before = refused.reason === "bubblewrap_missing";
      await start(page, 390, {
        terminals: [before ? idle : exited, sandboxTerminal],
        handovers: {
          [roleId]: handover("failed", {
            failure: {
              code: "spawn_failed",
              phase: before ? "stopping" : "starting",
              reason: refused.reason,
              message: refused.message,
            },
            running: before ? "outgoing" : "none",
            ended_at: later(-5),
          }),
        },
      });
      const header = await roleHeader(page, language);
      const block = header.locator(".handover-result-lines");
      const reason = refused[language];
      const lines = [
        before ? words.stopping : words.starting,
        ...(reason ? [reason] : []),
        before ? words.outgoing : words.none,
        refusalDetail(words.code, refused),
      ];
      await refusalFrames(page, header, block, lines, (width) =>
        info.outputPath(`ade-431-${name}-later-${language}-${width}.png`),
      );
    });
  }

  for (const name of ["bubblewrap-missing", "setup-failed"] as const) {
    const refused = refusals[name];
    test(`an admitted replacement that fails with ${name} says why without a reload in ${language}`, async ({
      page,
    }, info) => {
      const before = name === "bubblewrap-missing";
      await start(page, 390, { terminals: [idle, sandboxTerminal] });
      const header = await roleHeader(page, language);
      const form = await openReplace(header, language);
      await form.getByRole("radio", { name: words.fresh }).check();
      const submit = form.getByRole("button", {
        name: words.submit,
        exact: true,
      });
      await expect(submit).toBeEnabled();
      await submit.click();
      await expect(form).toHaveCount(0);

      // The core admitted it: the steps run and nothing has failed.
      const line = header.locator(".handover-step").getByRole("status");
      const block = header.locator(".handover-result-lines");
      await expect(line).toHaveText(words.steps.waiting_idle);
      await expect(block).toHaveCount(0);
      await page.evaluate(() => Reflect.set(window, "ADE_SAME_PAGE", true));
      await stepTo(page, roleId, {
        handover: {
          phase: "stopping",
          phase_started_at: later(1),
          deadline_at: null,
        },
      });
      await expect(line).toHaveText(words.steps.stopping);

      // The failed record arrives before the operation's own answer, so the
      // lines come from the live update alone. After the stop the same update
      // is the first to say that nothing runs.
      await stepTo(page, roleId, {
        handover: {
          phase: "failed",
          phase_started_at: later(2),
          ended_at: later(2),
          failure: {
            code: "spawn_failed",
            phase: before ? "stopping" : "starting",
            reason: refused.reason,
            message: refused.message,
          },
          running: before ? "outgoing" : "none",
        },
        ...(before
          ? {}
          : {
              terminal: { state: "exited", exit: exited.exit },
              agent: { state: "ended" },
            }),
      });
      const lines = [
        before ? words.stopping : words.starting,
        refused[language],
        before ? words.outgoing : words.none,
        refusalDetail(words.code, refused),
      ];
      await expect(block.locator("p")).toHaveText(lines);
      await expect(line).toHaveCount(0);

      // The answer says the same of an admitted operation: no second alert.
      await stepTo(page, roleId, {
        refusal: {
          code: "spawn_failed",
          message: refused.message,
          details: { platform_code: refused.reason },
        },
      });
      await refusalFrames(page, header, block, lines, (width) =>
        info.outputPath(`ade-431-${name}-live-${language}-${width}.png`),
      );
      await expect(header.locator(".core-error")).toHaveCount(0);
      expect(
        await page.evaluate(() => Reflect.get(window, "ADE_SAME_PAGE")),
      ).toBe(true);
      expect((await requests(page)).map(({ op }) => op)).toEqual([
        "agent.relaunch",
      ]);
    });
  }

  for (const available of [true, false]) {
    const state = available ? "available" : "unavailable";
    test(`the replacement's sandbox field, ${state}, in ${language}`, async ({
      page,
    }, info) => {
      await start(page, 390, {
        terminals: [idle, sandboxTerminal],
        worktreeSandbox: available
          ? { available }
          : { available, reason: "bubblewrap_missing" },
      });
      const header = await roleHeader(page, language);
      await openReplace(header, language);
      const field = header.locator(".worktree-sandbox-field");
      const sandbox = field.getByRole("combobox", { name: words.sandbox });
      await expect(sandbox).toHaveText(words.off);
      await sandbox.click();
      const on = field.getByRole("option", { name: words.on, exact: true });
      if (available) await expect(on).toBeEnabled();
      else await expect(on).toBeDisabled();
      await sandbox.press("Escape");
      await expect(sandbox).toHaveAttribute("aria-expanded", "false");
      const hint = field.getByText(refusals["bubblewrap-missing"][language]);
      await expect(hint).toHaveCount(available ? 0 : 1);
      for (const width of [390, 1024, 1200, 1440]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await field.scrollIntoViewIfNeeded();
        await expect(sandbox).toBeInViewport();
        if (!available) await expect(hint).toBeInViewport();
        await fitsWidth(page, width);
        await shot(page, {
          path: info.outputPath(
            `ade-431-sandbox-${state}-${language}-${width}.png`,
          ),
          animations: "disabled",
        });
      }
    });
  }
}

test("the core's longest message wraps on a phone in both blocks", async ({
  page,
}) => {
  // One word as long as a stored message may be.
  const message = "m".repeat(200);
  await start(page, 390, {
    terminals: [idle, sandboxTerminal],
    refusal: {
      code: "spawn_failed",
      message,
      details: { platform_code: "not_found" },
    },
    handovers: {
      [roleId]: handover("failed", {
        failure: {
          code: "spawn_failed",
          phase: "stopping",
          reason: "not_found",
          message,
        },
        running: "outgoing",
        ended_at: later(-5),
      }),
    },
  });
  const header = await roleHeader(page, "ru");
  const form = await openReplace(header, "ru");
  await form.getByRole("radio", { name: refusalWords.ru.fresh }).check();
  await form
    .getByRole("button", { name: refusalWords.ru.submit, exact: true })
    .click();
  for (const block of [".core-error", ".handover-result-lines"]) {
    const detail = header.locator(`${block} .core-error-detail`);
    await expect(detail).toContainText(message);
    expect(
      await detail.evaluate(
        (element) => element.scrollWidth <= element.clientWidth,
      ),
    ).toBe(true);
  }
  await fitsWidth(page, 390);
});

// ADE-453: the panel's bar covers what scrolls under it, and «Песочница рабочей
// копии» stands among the fields. The longest texts are on the page. On a phone
// the fields scroll in their own region above the bar (ADE-383).
const fieldNames = {
  ru: [
    "Программа агента",
    "Аккаунт",
    "Модель",
    "Усилие",
    "Песочница рабочей копии",
    "Язык общения с вами",
    "Доступ к компьютеру",
  ],
  en: [
    "Agent program",
    "Account",
    "Model",
    "Effort",
    "Worktree sandbox",
    "Language used with you",
    "Access to this computer",
  ],
};
const listLine = {
  ru: "Из настроек Claude Code",
  en: "From Claude Code settings",
};

for (const language of ["ru", "en"] as const) {
  const words = refusalWords[language];
  /** The panel with a sandbox that cannot start and a new session chosen. */
  const longest = async (page: Page, width: number) => {
    await start(page, width, {
      terminals: [idle, sandboxTerminal],
      worktreeSandbox: { available: false, reason: "sandbox_setup_failed" },
    });
    const header = await roleHeader(page, language);
    const form = await openReplace(header, language);
    await form.getByRole("radio", { name: words.fresh }).check();
    await expect(
      form.getByRole("button", { name: words.submit, exact: true }),
    ).toBeEnabled();
    // The list's line under «Модель» comes with the account's models.
    await expect(form.locator(".model-catalog-footer")).toContainText(
      listLine[language],
    );
    const panel = header.locator(".role-options-popover");
    return { form, panel };
  };

  test(`the replacement's bar covers what scrolls under it in ${language}`, async ({
    page,
  }, info) => {
    const { form, panel } = await longest(page, 390);
    // At every step of the scroll the bar reaches the panel's edges and
    // nothing of the form is drawn over it.
    const sweep = () =>
      panel.evaluate(async (element) => {
        const bar = element.querySelector<HTMLElement>(".handover-actions")!;
        const fields = element.querySelector(".handover-columns")!;
        const drawn = () =>
          new Promise((resolve) =>
            requestAnimationFrame(() => requestAnimationFrame(resolve)),
          );
        const seen = new Set<string>();
        const last = fields.scrollHeight - fields.clientHeight;
        for (let top = 0; top < last + 40; top += 40) {
          fields.scrollTop = Math.min(top, last);
          await drawn();
          const box = bar.getBoundingClientRect();
          const frame = element.getBoundingClientRect();
          const left = frame.left + element.clientLeft;
          const bottom = frame.top + element.clientTop + element.clientHeight;
          if (
            Math.abs(box.bottom - bottom) > 1 ||
            Math.abs(box.left - left) > 1 ||
            Math.abs(box.right - left - element.clientWidth) > 1
          )
            seen.add(`${String(top)}: the bar ends before the panel's edge`);
          // Clear of the panel's round corners.
          for (let y = box.top + 4; y < box.bottom - 3; y += 6)
            for (let x = box.left + 20; x < box.right - 20; x += 10) {
              const hit = document.elementFromPoint(x, y);
              if (!hit || !bar.contains(hit))
                seen.add(`${String(top)}: ${hit?.className ?? "nothing"}`);
            }
        }
        return { scrolls: last > 0, seen: [...seen] };
      });
    expect(await sweep()).toEqual({ scrolls: true, seen: [] });
    await form.locator(".handover-columns").evaluate((element) => {
      element.scrollTop = element.scrollHeight;
    });
    await expect(form.locator(".handover-receives")).toBeInViewport();
    await fitsWidth(page, 390);
    await shot(page, {
      path: info.outputPath(`ade-453-1-end-${language}-390.png`),
      animations: "disabled",
    });

    // In a short window the first fields pass under the bar as well, the
    // line under «Модель» among them.
    await page.setViewportSize({ width: 390, height: 320 });
    await expect
      .poll(() => panel.evaluate((element) => element.clientHeight))
      .toBeLessThan(320);
    expect(await sweep()).toEqual({ scrolls: true, seen: [] });
    for (const [name, target] of [
      ["model-list", form.locator(".model-catalog-footer")],
      ["effort", form.getByRole("combobox", { name: fieldNames[language][3] })],
    ] as const) {
      const under = await target.evaluate((element) => {
        const panel = element.closest<HTMLElement>(".role-options-popover")!;
        const bar = panel.querySelector(".handover-actions")!;
        const fields = panel.querySelector(".handover-columns")!;
        fields.scrollTop = 0;
        fields.scrollTop +=
          element.getBoundingClientRect().top -
          bar.getBoundingClientRect().top -
          8;
        const line = element.getBoundingClientRect();
        const box = bar.getBoundingClientRect();
        return line.top < box.bottom && line.bottom > box.top;
      });
      expect(under, `${name} is where the bar stands`).toBe(true);
      await fitsWidth(page, 390);
      await shot(page, {
        path: info.outputPath(`ade-453-1-${name}-${language}-390.png`),
        animations: "disabled",
      });
    }
  });

  test(`the replacement's bar ends the form on a desktop in ${language}`, async ({
    page,
  }, info) => {
    const { form } = await longest(page, 1440);
    await form.locator(".handover-columns").evaluate((element) => {
      element.scrollTop = element.scrollHeight;
    });
    await expect(form.locator(".handover-actions")).toBeInViewport({
      ratio: 1,
    });
    await shot(page, {
      path: info.outputPath(`ade-453-1-end-${language}-1440.png`),
      animations: "disabled",
    });
  });

  for (const width of [390, 1440]) {
    test(`the sandbox is one of the replacement's fields in ${language} at ${width}px`, async ({
      page,
    }, info) => {
      const { form, panel } = await longest(page, width);
      const order = () =>
        panel
          .getByRole("combobox")
          .evaluateAll((fields) =>
            fields.map((field) => field.getAttribute("aria-label")),
          );
      expect(await order()).toEqual(fieldNames[language]);
      // Nothing stands over the panel's title.
      expect(
        await panel.evaluate(
          (element) =>
            element.firstElementChild?.matches("form.handover-panel") ?? false,
        ),
      ).toBe(true);
      const field = form.locator(".worktree-sandbox-field");
      await expect(field).toContainText(refusals["setup-failed"][language]);
      await field.evaluate((element) =>
        element.scrollIntoView({ block: "center", behavior: "instant" }),
      );
      await expect(field.getByRole("combobox")).toBeInViewport();
      await fitsWidth(page, width);
      await shot(page, {
        path: info.outputPath(
          `ade-453-2-sandbox-field-${language}-${width}.png`,
        ),
        animations: "disabled",
      });
    });
  }
}

// ADE-478: the title and the actions stay in view and the fields scroll between
// them, at every height and with the longest names.
const longNames = accounts.map((each, index) => ({
  ...each,
  label: `${each.label} для длинных ночных прогонов и проверок ${String(index + 1)}`,
}));
const notListed = {
  ru: "Модели нет в списке этого аккаунта. Выберите другую модель или аккаунт.",
  en: "Missing from this account’s model list. Choose another model or account.",
};
const cancelName = { ru: "Отмена", en: "Cancel" };

for (const language of ["ru", "en"] as const) {
  const words = refusalWords[language];
  for (const content of ["short", "longest"] as const)
    for (const [width, height] of [
      [390, 844],
      [1440, 900],
      [1440, 700],
    ] as const) {
      test(`the ${content} replacement keeps its actions in view in ${language} at ${width}x${height}`, async ({
        page,
      }, info) => {
        await start(page, width, {
          terminals: [idle, sandboxTerminal],
          worktreeSandbox:
            content === "short"
              ? { available: true }
              : { available: false, reason: "sandbox_setup_failed" },
          accounts: content === "short" ? accounts : longNames,
        });
        await page.setViewportSize({ width, height });
        const header = await roleHeader(page, language);
        const form = await openReplace(header, language);
        if (content === "longest")
          await form.getByRole("radio", { name: words.fresh }).check();
        await expect(form.locator(".model-catalog-footer")).toContainText(
          listLine[language],
        );
        const panel = header.locator(".role-options-popover");
        const fields = form.locator(".handover-columns");
        const inView = async () => {
          for (const target of [
            form.getByRole("heading", { name: words.title }),
            form.getByRole("button", { name: words.submit, exact: true }),
            form.getByRole("button", {
              name: cancelName[language],
              exact: true,
            }),
          ])
            await expect(target).toBeInViewport({ ratio: 1 });
        };
        await inView();
        if (content === "longest" && height !== 900)
          expect(
            await fields.evaluate(
              (element) => element.scrollHeight - element.clientHeight,
            ),
          ).toBeGreaterThan(0);
        if (width === 390) {
          const sheet = await panel.boundingBox();
          if (!sheet) throw new Error("No replacement panel");
          expect(Math.abs(sheet.y + sheet.height - height)).toBeLessThan(1);
          // The longest form takes the window but for the strip above it.
          if (content === "longest") expect(sheet.y).toBeLessThan(9);
        }
        await fitsWidth(page, width);
        const frame = (at: string) =>
          shot(page, {
            path: info.outputPath(
              `ade-478-panel-${content}-${at}-${language}-${width}x${height}.png`,
            ),
            animations: "disabled",
          });
        await frame("start");
        await fields.evaluate((element) => {
          element.scrollTop = element.scrollHeight;
        });
        await inView();
        await frame("end");
      });
    }

  for (const width of [390, 1440]) {
    test(`a model missing from the account's list says so in ${language} at ${width}px`, async ({
      page,
    }, info) => {
      await start(page, width, {
        terminals: [
          { ...idle, agent: { ...idle.agent!, model: "claude-opus-4-8" } },
          sandboxTerminal,
        ],
      });
      const header = await roleHeader(page, language);
      const form = await openReplace(header, language);
      const name = fieldNames[language][2];
      const model = form.getByRole("combobox", { name });
      await expect(form.locator(".model-catalog-footer")).toContainText(
        listLine[language],
      );
      await model.click();
      const list = form.getByRole("listbox", { name });
      const present = list.getByRole("option", { name: /^Claude Opus 4\.8/ });
      await expect(present).toHaveAttribute("aria-selected", "true");
      await expect(present).toHaveAttribute("aria-disabled", "true");
      const line = list.getByText(notListed[language], { exact: true });
      await expect(line).toHaveCount(1);
      await expect(line).toBeInViewport();
      await expect(present).toHaveAccessibleName(
        new RegExp(`${notListed[language].replaceAll(".", "\\.")}$`),
      );
      await fitsWidth(page, width);
      await shot(page, {
        path: info.outputPath(`ade-478-model-${language}-${width}.png`),
        animations: "disabled",
      });
    });
  }
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`an open picker follows the implicit account and keeps the draft at ${width}px`, async ({
    page,
  }, info) => {
    await start(page, width, {
      liveCatalog: true,
      terminals: [{ ...idle, accounts: [] }, sandboxTerminal],
    });
    const header = await singleAgent(page);
    if (width >= 1024)
      await expect(page.locator("nav.rail .project-list")).toBeVisible();
    const form = await openPanel(header);
    await form
      .getByRole("radio", { name: "Новая сессия с передачей контекста" })
      .check();
    const note = form.getByRole("textbox", {
      name: "Что передать дополнительно",
    });
    await note.fill("Keep the draft");
    const model = form.getByRole("combobox", { name: "Модель" });
    const menu = form.getByRole("listbox", { name: "Модель" });
    await model.click();
    const namedDefault = menu.getByRole("option", {
      name: /По умолчанию · Claude Opus/,
    });
    // Its second line says when the account's list lacks it (ADE-478).
    const savedModel = menu.getByRole("option", { name: /^Claude Opus 5\.5/ });
    const absent = savedModel.getByText(notListed.ru, {
      exact: true,
    });
    await expect(namedDefault).toBeVisible();
    await expect(savedModel).toHaveAttribute("aria-selected", "true");

    await page.evaluate(() => {
      (Reflect.get(window, "ADE_HANDOVER_SWITCH_CATALOG") as () => void)();
    });
    await expect(namedDefault).toHaveCount(0);
    await expect(savedModel).toHaveAttribute("aria-disabled", "true");
    await expect(form.getByText("Список моделей недоступен")).toBeVisible();
    await expect(absent).toHaveCount(0);
    await expect(model).toHaveAttribute("aria-expanded", "true");

    await page.evaluate(() => {
      (Reflect.get(window, "ADE_HANDOVER_COMPLETE_CATALOG") as () => void)();
    });
    await expect(
      menu.getByRole("option", { name: "fixture-new-model", exact: true }),
    ).toBeVisible();
    await expect(model).toHaveAttribute("aria-expanded", "true");
    await expect(savedModel).toHaveAttribute("aria-disabled", "true");
    await expect(absent).toBeVisible();
    await expect(note).toHaveValue("Keep the draft");
    await expect
      .poll(async () => {
        const button = await model.boundingBox();
        const popup = await menu.boundingBox();
        return (
          button &&
          popup &&
          Math.abs(button.x - popup.x) < 1 &&
          Math.abs(button.width - popup.width) < 1
        );
      })
      .toBe(true);
    await fitsWidth(page, width);
    await shot(page, {
      path: info.outputPath(`ade-357-open-model-picker-${width}.png`),
      animations: "disabled",
    });

    await model.press("Escape");
    const effort = form.getByRole("combobox", { name: "Усилие" });
    await effort.click();
    const savedEffort = form
      .getByRole("listbox", { name: "Усилие" })
      .getByRole("option", { name: "Высокое", exact: true });
    await expect(savedEffort).toHaveAttribute("aria-selected", "true");
    await expect(savedEffort).toBeEnabled();
    await effort.press("Escape");
    await choose(form, "Модель", /^fixture-new-model$/);
    await choose(form, "Усилие", /^fixture-new-effort$/);
    await expect(note).toHaveValue("Keep the draft");
    expect(await requests(page)).toEqual([]);
  });
}

test("legacy bundled Claude models leave the handover draft and explicit fallbacks available", async ({
  page,
}) => {
  await start(page, 1440, {
    legacyClaudeCatalog: true,
    terminals: [idle, sandboxTerminal],
  });
  const header = await singleAgent(page);
  const form = await openPanel(header);
  const fresh = form.getByRole("radio", {
    name: "Новая сессия с передачей контекста",
  });
  await fresh.check();
  const note = form.getByRole("textbox", {
    name: "Что передать дополнительно",
  });
  await note.fill("Keep this handover draft");
  const lastEstimate = () =>
    page.evaluate(() => {
      const read: unknown = Reflect.get(window, "ADE_HANDOVER_PACK_ASKS");
      if (typeof read !== "function") throw new Error("Missing estimate log");
      const asks: unknown = read();
      if (!Array.isArray(asks)) throw new Error("Invalid estimate log");
      const last: unknown = asks.at(-1);
      return last;
    });
  const scope = {
    session: "new",
    client: "claude_code",
    account_id: accountId,
  };

  const model = form.getByRole("combobox", { name: "Модель" });
  await model.click();
  const list = form.getByRole("listbox", { name: "Модель" });
  await expect(
    form.getByText("Список моделей недоступен", { exact: true }),
  ).toBeVisible();
  await expect(
    form.getByText(
      /Используйте модель по умолчанию или введите её идентификатор/,
    ),
  ).toBeVisible();
  const saved = list.getByRole("option", {
    name: "Claude Opus 5.5",
    exact: true,
  });
  await expect(saved).toHaveAttribute("title", "claude-opus-5-5");
  await expect(saved).toHaveAttribute("aria-selected", "true");
  await expect(saved).toHaveAttribute("aria-disabled", "true");
  await expect(list.getByRole("option")).toHaveCount(3);
  await expect(list.getByRole("option", { name: /Claude Sonnet/ })).toHaveCount(
    0,
  );
  const plainDefault = list.getByRole("option", {
    name: "По умолчанию",
    exact: true,
  });
  await expect(plainDefault).toBeVisible();
  await expect(
    list.getByRole("option", { name: "Другая модель…" }),
  ).toBeVisible();
  await expect(
    form.getByText(
      /Список adehq от|Список на |Из кеша Claude Code|От поставщика моделей|Из настроек Claude Code|От Claude Code/,
    ),
  ).toHaveCount(0);
  await expect(
    form.getByRole("button", { name: "Обновить", exact: true }),
  ).toHaveCount(0);
  await model.press("Escape");
  await expect(model).toHaveAttribute("title", "claude-opus-5-5");

  const effort = form.getByRole("combobox", { name: "Усилие" });
  await effort.click();
  const savedEffort = form
    .getByRole("listbox", { name: "Усилие" })
    .getByRole("option", { name: "Высокое", exact: true });
  await expect(savedEffort).toHaveAttribute("aria-selected", "true");
  await expect(savedEffort).toBeEnabled();
  await effort.press("Escape");
  await expect(fresh).toBeChecked();
  await expect(note).toHaveValue("Keep this handover draft");
  await expect.poll(lastEstimate).toEqual({
    role_id: roleId,
    target: { ...scope, model: "claude-opus-5-5", effort: "high" },
  });

  await choose(form, "Модель", /^Другая модель…$/);
  const manual = form.getByRole("textbox", { name: "Идентификатор модели" });
  await manual.fill("fixture-manual-model");
  await expect(manual).toHaveValue("fixture-manual-model");
  await expect.poll(lastEstimate).toEqual({
    role_id: roleId,
    target: { ...scope, model: "fixture-manual-model" },
  });
  await choose(form, "Модель", /^По умолчанию$/);
  await expect(model).toHaveText("По умолчанию");
  await expect(manual).toHaveCount(0);
  await expect.poll(lastEstimate).toEqual({ role_id: roleId, target: scope });
  await expect(note).toHaveValue("Keep this handover draft");
  expect(await requests(page)).toEqual([]);
});

for (const width of [390, 1024, 1200, 1440]) {
  test(`open Codex Model discovers a cache replacement through negotiated passive reads at ${width}px`, async ({
    page,
  }, info) => {
    if (!idle.agent) throw new Error("Expected the fixture's running agent");
    const codex: Common_Terminal = {
      ...idle,
      shell: { program: "/usr/bin/codex", args: [] },
      accounts: [
        { client: "codex", account_id: codexAccountId, resolved_by: "role" },
      ],
      agent: {
        ...idle.agent,
        client: "codex",
        model: "gpt-5.5-codex",
        session: { ...idle.agent.session, client: "codex" },
      },
    };
    await start(page, width, {
      passiveCodexCatalog: true,
      terminals: [codex, sandboxTerminal],
    });
    const header = await singleAgent(page);
    if (width >= 1024)
      await expect(page.locator("nav.rail .project-list")).toBeVisible();
    const form = await openPanel(header);
    await form
      .getByRole("radio", { name: "Новая сессия с передачей контекста" })
      .check();
    const note = form.getByRole("textbox", {
      name: "Что передать дополнительно",
    });
    await note.fill("Keep the Codex draft");
    const model = form.getByRole("combobox", { name: "Модель" });
    await model.click();
    const menu = form.getByRole("listbox", { name: "Модель" });
    const saved = menu.getByRole("option", { name: /^GPT-5\.5-Codex/ });
    await expect(saved).toHaveAttribute("aria-selected", "true");
    await expect(saved).not.toHaveAttribute("aria-disabled", "true");
    await page.evaluate(() => {
      const replace: unknown = Reflect.get(
        window,
        "ADE_HANDOVER_REPLACE_CODEX_CACHE",
      );
      if (typeof replace !== "function")
        throw new Error("Missing Codex cache fixture");
      replace();
    });

    const added = menu.getByRole("option", {
      name: "fixture-codex-new-model",
      exact: true,
    });
    await expect(added).toBeVisible();
    await expect(model).toHaveAttribute("aria-expanded", "true");
    await expect(saved).toHaveAttribute("aria-disabled", "true");
    await expect(saved).toHaveAccessibleName(`GPT-5.5-Codex ${notListed.ru}`);
    await expect(note).toHaveValue("Keep the Codex draft");
    await fitsWidth(page, width);
    await shot(page, {
      path: info.outputPath(`ade-357-passive-codex-picker-${width}.png`),
      animations: "disabled",
    });

    await added.click();
    await choose(form, "Усилие", /^fixture-codex-new-effort$/);
    await expect(note).toHaveValue("Keep the Codex draft");
    const calls = await page.evaluate(() => {
      const read: unknown = Reflect.get(
        window,
        "ADE_HANDOVER_CODEX_CATALOGUE_CALLS",
      );
      if (typeof read !== "function") throw new Error("Missing Codex call log");
      const calls: unknown = read();
      return calls;
    });
    const selection = {
      client: "codex",
      account_id: codexAccountId,
      project_id: projectId,
      role_id: roleId,
    };
    expect(calls).toEqual({
      foreground: [selection, selection],
      passive: expect.arrayContaining([{ ...selection, passive: true }]),
      refreshes: 0,
    });
    expect(await requests(page)).toEqual([]);
  });
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`open Codex Model discovers a cache replacement through negotiated passive reads in English at ${width}px`, async ({
    page,
  }, info) => {
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "en");
    });
    if (!idle.agent) throw new Error("Expected the fixture's running agent");
    const codex: Common_Terminal = {
      ...idle,
      title: "Agent",
      title_user: "Agent",
      shell: { program: "/usr/bin/codex", args: [] },
      accounts: [
        { client: "codex", account_id: codexAccountId, resolved_by: "role" },
      ],
      agent: {
        ...idle.agent,
        client: "codex",
        model: "gpt-5.5-codex",
        session: { ...idle.agent.session, client: "codex" },
      },
    };
    await start(page, width, {
      passiveCodexCatalog: true,
      terminals: [codex, sandboxTerminal],
    });
    await page.goto(`/?project=${projectId}`);
    const header = page
      .getByRole("region", { name: "Project agent", exact: true })
      .getByRole("region", { name: "Agent", exact: true });
    await expect(header).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    if (width >= 1024)
      await expect(page.locator("nav.rail .project-list")).toBeVisible();
    await header.getByRole("button", { name: "More actions" }).click();
    await header
      .getByRole("button", {
        name: "Replace agent, model, or account…",
        exact: true,
      })
      .click();
    const form = header.getByRole("form", {
      name: "Replace agent",
      exact: true,
    });
    await expect(form).toBeVisible();
    await form
      .getByRole("radio", { name: "New session with the context handed over" })
      .check();
    const note = form.getByRole("textbox", {
      name: "Anything else to pass on",
    });
    await note.fill("Keep the Codex draft");

    const model = form.getByRole("combobox", { name: "Model", exact: true });
    await model.click();
    const menu = form.getByRole("listbox", { name: "Model", exact: true });
    const saved = menu.getByRole("option", { name: /^GPT-5\.5-Codex/ });
    await expect(saved).toHaveAttribute("aria-selected", "true");
    await expect(saved).not.toHaveAttribute("aria-disabled", "true");
    await page.evaluate(() => {
      const replace: unknown = Reflect.get(
        window,
        "ADE_HANDOVER_REPLACE_CODEX_CACHE",
      );
      if (typeof replace !== "function")
        throw new Error("Missing Codex cache fixture");
      replace();
    });

    const added = menu.getByRole("option", {
      name: "fixture-codex-new-model",
      exact: true,
    });
    await expect(added).toBeVisible();
    await expect(model).toHaveAttribute("aria-expanded", "true");
    await expect(saved).toHaveAttribute("title", "gpt-5.5-codex");
    await expect(saved).toHaveAttribute("aria-selected", "true");
    await expect(saved).toHaveAttribute("aria-disabled", "true");
    await expect(saved).toHaveAccessibleName(`GPT-5.5-Codex ${notListed.en}`);
    await expect(note).toHaveValue("Keep the Codex draft");
    await fitsWidth(page, width);
    await expect(menu).toBeInViewport();
    await expect(added).toBeInViewport();
    await expect(saved).toBeInViewport();
    await shot(page, {
      path: info.outputPath(`ade-357-passive-codex-picker-en-${width}.png`),
      animations: "disabled",
    });

    await added.click();
    await expect(model).toHaveAttribute("title", "fixture-codex-new-model");
    await choose(form, "Effort", /^fixture-codex-new-effort$/);
    await expect(form.getByRole("combobox", { name: "Effort" })).toHaveText(
      "fixture-codex-new-effort",
    );
    await expect(note).toHaveValue("Keep the Codex draft");
    const calls = await page.evaluate(() => {
      const read: unknown = Reflect.get(
        window,
        "ADE_HANDOVER_CODEX_CATALOGUE_CALLS",
      );
      if (typeof read !== "function") throw new Error("Missing Codex call log");
      const calls: unknown = read();
      return calls;
    });
    const selection = {
      client: "codex",
      account_id: codexAccountId,
      project_id: projectId,
      role_id: roleId,
    };
    expect(calls).toEqual({
      foreground: [selection, selection],
      passive: expect.arrayContaining([{ ...selection, passive: true }]),
      refreshes: 0,
    });
    expect(await requests(page)).toEqual([]);
  });
}

/** A replacement onto the person's own server, at the step given. */
const toOwnServer = (
  phase: Common_AdapterHandover["phase"],
  address: string,
  patch: Partial<Common_AdapterHandover> = {},
) =>
  handover(phase, {
    to: {
      generation: null,
      client: "open_code2",
      model: "ade-local/work",
      effort: null,
      account_id: null,
      local: { address, model: "work" },
    },
    ...patch,
  });

test("@chromium a failed move to the person's own server says why", async ({
  page,
}) => {
  await start(page, 1440, {
    terminals: [exited, sandboxTerminal],
    handovers: {
      [roleId]: toOwnServer("failed", "http://nas:11434/v1", {
        failure: {
          code: "unavailable",
          phase: "starting",
          what: "local_role",
          reason: "local_server",
          message: "The model server did not answer",
        },
        running: "none",
        ended_at: later(-5),
      }),
    },
  });
  const header = await singleAgent(page);
  await expect(header.locator(".handover-result")).toContainText(
    "Сервер моделей не ответил. Проверьте, запущен ли он и верный ли адрес.",
  );
});

// The check before a start names the server and the model, with no user name in the address.
for (const [engine, name, address, shown] of [
  [
    // The line has to fit the width, which is the window's engine to say.
    "@webkit",
    "a long address",
    "http://the-model-server-in-the-study-upstairs.example.com:11434/openai-compatible/v1",
    "http://the-model-server-in-the-study-upstairs.example.com:11434/openai-compatible/v1",
  ],
  [
    "@chromium",
    "a user name in its address",
    "http://someone@nas:11434/v1",
    "http://nas:11434/v1",
  ],
] as const) {
  test(`${engine} the check before a start on a server with ${name} says where it goes`, async ({
    page,
  }) => {
    await start(page, 390, {
      terminals: [exited, sandboxTerminal],
      handovers: { [roleId]: toOwnServer("confirming", address) },
    });
    const header = await singleAgent(page);
    await header.getByRole("button", { name: "Проверить и запустить" }).click();
    await expect(
      page.locator(".handover-review .handover-line").first(),
    ).toHaveText(
      `Уйдёт на ваш сервер ${shown}, модель work, вместе с первым сообщением нового агента`,
    );
    await fitsWidth(page, 390);
  });
}

for (const width of [390, 1440]) {
  test(`ADE-1133 only a Claude continuation changing accounts discloses the copy at ${width}`, async ({
    page,
  }, info) => {
    await start(page, width, { managedClaude: true, terminals: [idle] });
    const form = await openPanel(await singleAgent(page));
    const disclosure = form.getByText(/Claude скопирует этот разговор/);
    await expect(disclosure).toContainText("в аккаунт «Вторая подписка»");
    await choose(form, "Аккаунт", /^Рабочий аккаунт/);
    await expect(form.getByRole("combobox", { name: "Аккаунт" })).toContainText(
      account.label,
    );
    await expect(disclosure).toHaveCount(0);
    await choose(form, "Аккаунт", /^Вторая подписка/);
    await expect(disclosure).toContainText("в аккаунт «Вторая подписка»");
    await disclosure.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-1133-replace-ru-${width}.png`),
      animations: "disabled",
    });
  });
  for (const [note, words] of [
    [
      "ownership_question",
      "Claude ждёт вашего ответа о продолжении разговора.",
    ],
    [
      "ownership_delivery_unconfirmed",
      "Проверьте, получил ли Claude сообщение в копии разговора.",
    ],
  ] as const) {
    test(`ADE-1133 the role tab shows ${note} at ${width}`, async ({
      page,
    }, info) => {
      await start(page, width, {
        terminals: [
          {
            ...working,
            agent: {
              ...working.agent!,
              state:
                note === "ownership_question" ? "waiting_approval" : "running",
              notes: [note],
            },
            ...(note === "ownership_question"
              ? {
                  waits: {
                    id: "permission:1:" + Date.parse(at),
                    reason: "permission",
                    since: at,
                  },
                }
              : {}),
          },
        ],
      });
      const header = await singleAgent(page);
      const warning = header.getByText(words, { exact: true });
      await expect(warning).toBeVisible();
      if (note === "ownership_question") {
        await expect(header.getByText("Работает", { exact: true })).toHaveCount(
          0,
        );
        await expect(
          page.getByText("Ждёт вас: ничего", { exact: true }),
        ).toHaveCount(0);
      }
      await warning.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`ade-1133-${note}-ru-${width}.png`),
        animations: "disabled",
      });
    });
  }
}

test("ADE-1133 a refused Continue opens Replace agent at the account field", async ({
  page,
}, info) => {
  await start(page, 390, {
    managedClaude: true,
    terminals: [exited],
    refusal: {
      code: "not_ready",
      message: "The copy needs approval",
      details: { reason: "claude_copy_approval", account_id: secondAccountId },
    },
  });
  const header = await singleAgent(page);
  await header.getByRole("button", { name: "Запустить", exact: true }).click();
  const refusal = page
    .getByRole("alert")
    .filter({ hasText: "Чтобы продолжить на аккаунте" });
  await expect(refusal).toContainText(
    "Чтобы продолжить на аккаунте «Вторая подписка», выберите его сами в «Заменить агента».",
  );
  const replace = refusal.getByRole("button", {
    name: "Заменить агента",
    exact: true,
  });
  await expect(replace).toBeVisible();
  await replace.scrollIntoViewIfNeeded();
  await shot(page, {
    path: info.outputPath("ade-1133-continue-refusal-ru-390.png"),
    animations: "disabled",
  });
  await replace.click();
  const form = header.getByRole("form", { name: "Заменить агента" });
  await expect(form.getByRole("combobox", { name: "Аккаунт" })).toBeFocused();
  await choose(form, "Аккаунт", /^Рабочий аккаунт/);
  await choose(form, "Аккаунт", /^Вторая подписка/);
  await expect(form.getByText(/Claude скопирует этот разговор/)).toContainText(
    "в аккаунт «Вторая подписка»",
  );
});

test("ADE-1133 Replace confirms a saved account shown in the Claude copy warning without reselecting it", async ({
  page,
}) => {
  await start(page, 1440, {
    managedClaude: true,
    savedCopyTarget: true,
    terminals: [idle],
  });
  const form = await openPanel(await singleAgent(page));
  await expect(form.getByRole("combobox", { name: "Аккаунт" })).toContainText(
    "Вторая подписка",
  );
  await expect(form.getByText(/Claude скопирует этот разговор/)).toContainText(
    "в аккаунт «Вторая подписка»",
  );
  await form.getByRole("button", { name: "Заменить", exact: true }).click();
  await expect
    .poll(async () => (await requests(page)).at(-1))
    .toMatchObject({
      op: "agent.relaunch",
      args: { session: "resume", account_id: secondAccountId },
    });
});
