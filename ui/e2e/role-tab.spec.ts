import { expect, test, type Locator, type Page } from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  holdAnswers,
  publishEvent,
  receivedTimes,
  refuseFromLoad,
  refuseNoMore,
  releaseAnswers,
  releaseNextAnswer,
  sentTimes,
} from "./support/late-answer";
import { pressInPlace } from "./support/press";
import type {
  Common_Account,
  Common_AccountProjectSettings,
  Common_AccountProjectShare,
  Common_AdapterRole,
  Common_dialogue_read_result,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";

// No case leans on another, so each free worker takes the next one: in one process this file was
// the longest of its part.
test.describe.configure({ mode: "parallel" });

const projectId = "01a254bc-f780-7001-8001-5eed00000001";
const terminalId = "01a254bc-f780-7002-8002-5eed00000002";
const roleId = "01a254bc-f780-7003-8003-5eed00000003";
const accountId = "01a254bc-f780-7004-8004-5eed00000004";
const secondAccountId = "01a254bc-f780-7005-8005-5eed00000005";
const epoch = "01a254bc-f780-7000-8000-5eed00000000";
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
const terminal: Common_Terminal = {
  id: terminalId,
  project_id: projectId,
  worktree_id: null,
  cwd: project.path,
  shell: { program: "/usr/bin/claude", args: [] },
  title: "Агент",
  title_user: "Агент",
  title_program: null,
  size: { cols: 80, rows: 24 },
  state: "exited",
  generation: 1,
  process: null,
  exit: {
    reason: "closed",
    status: { kind: "unix_code", code: 0 },
    forced: false,
    at,
  },
  survivors: "possible",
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
    model: "opus",
    effort: "high",
    state: "ended",
    state_since: at,
    session: {
      client: "claude_code",
      id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
      bound_by: "launch",
      verification: "verified",
      resumable: false,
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
    notes: ["lease_held"],
  },
};

function coreBridge({
  project,
  terminal,
  roles = [],
  epoch,
  at,
  accounts,
  resolvesDefault,
  projectSettings,
  shares,
  moveRefusal,
  billingEnded,
  failedMoveReads,
  extraTerminal,
  extraTerminals,
  createdShell,
  standaloneDialogue,
  savedEffort,
  refuseRestart,
  relaunchRefusal,
  startedElsewhere,
  modelWithoutEffort,
  catalogState,
  terminalSnapshot,
  worktreeSandbox,
  limitAnswer,
  build,
  desktop,
}: FixtureBuild & {
  project: Common_Project;
  terminal: Common_Terminal;
  roles?: Common_AdapterRole[];
  epoch: string;
  at: string;
  accounts?: Common_Account[];
  resolvesDefault?: boolean;
  projectSettings?: Common_AccountProjectSettings;
  shares?: Common_AccountProjectShare[];
  /** The details of the `no_move_target` refusal `account.move` answers with. */
  moveRefusal?: object;
  /** The billing is no longer verified: a move that relies on it is refused. */
  billingEnded?: boolean;
  /** How many reads of the move fail before one is answered. */
  failedMoveReads?: number;
  extraTerminal?: Common_Terminal;
  extraTerminals?: Common_Terminal[];
  createdShell?: Common_Terminal;
  standaloneDialogue?: string;
  savedEffort?: string;
  refuseRestart?: boolean;
  /** The details of the `account_unusable` refusal `agent.relaunch` answers with. */
  relaunchRefusal?: object;
  /** adehq has started the agent by the time the press arrives. */
  startedElsewhere?: boolean;
  modelWithoutEffort?: boolean;
  catalogState?:
    | "current"
    | "refreshing"
    | "offline"
    | "built-in"
    | "configured"
    | "documented"
    | "organization";
  terminalSnapshot?: string;
  worktreeSandbox?: boolean;
  limitAnswer?: boolean;
}) {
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
  const requests: unknown[] = [];
  // ADE-167: what the page saved as the project's accounts.
  const projectSets: unknown[] = [];
  let modelOptionsReads = 0;
  const terminals = [
    terminal,
    ...(extraTerminal ? [extraTerminal] : []),
    ...(extraTerminals ?? []),
  ];
  let rejectRestart = refuseRestart;
  let relaunchAccount: string | undefined;
  // The account move the page asked for last (accounts.md 5.4).
  let asked: { terminal_id: string; to_account_id: string } | undefined;
  let failedReads = failedMoveReads ?? 0;
  let moveReads = 0;
  const moveRecord = (state: string, outcome: string | null) => ({
    move_id: "01a254bc-f780-7006-8006-5eed00000006",
    terminal_id: asked?.terminal_id,
    role_id: terminal.agent?.role_id ?? null,
    client: "claude_code",
    from_account_id: terminal.accounts?.[0]?.account_id,
    to_account_id: asked?.to_account_id,
    trigger: "manual",
    evidence: null,
    vendor_session_id: terminal.agent?.session.id,
    state,
    outcome,
    lost: [],
    failure: null,
    created_at: at,
    updated_at: at,
  });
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
  const unsupported = (id: number, op: string) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code: "unsupported",
        message: op,
        retryable: false,
        admitted: false,
        details: {},
      },
    });
  let stream = 0;
  const updateTerminal = (next: Common_Terminal) => {
    terminal = next;
    send({
      t: "evt",
      sub: 1,
      ev: ++ev,
      name: "terminal.updated",
      data: { terminal },
    });
  };
  Object.assign(window, {
    isTauri: true,
    ADE_ROLE_REQUESTS: requests,
    ADE_PROJECT_SETS: projectSets,
    ADE_UPDATE_ROLE_TERMINAL: updateTerminal,
    ADE_CHANGE_RELAUNCH_ACCOUNT: (id: string) => {
      relaunchAccount = id;
    },
    ADE_MOVE_READS: () => moveReads,
    ADE_MODEL_OPTIONS_READS: () => modelOptionsReads,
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
              args: object;
              features?: string[];
            };
            if (frame.t === "hello") {
              if (limitAnswer && !frame.features?.includes("limit_goes_on")) {
                throw new Error("the client did not offer limit_goes_on");
              }
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: [
                  "agents",
                  "accounts",
                  "account_model_catalog",
                  ...(roles.length ? ["control"] : []),
                  ...(limitAnswer ? ["limit_goes_on"] : []),
                ],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            }
            if (frame.t !== "req") return null;
            switch (frame.op) {
              case "core.status":
                reply(frame.id, {
                  ...status,
                  limits,
                  ...(roles.length ? { control: { available: true } } : {}),
                  ...(worktreeSandbox === undefined
                    ? {}
                    : {
                        sandbox: {
                          worktree: worktreeSandbox
                            ? { available: true }
                            : {
                                available: false,
                                reason: "sandbox_launcher_pending",
                              },
                        },
                      }),
                });
                break;
              case "events.subscribe":
                reply(frame.id, {
                  sub: 1,
                  cursor: { epoch, ev },
                  snapshot: {
                    core: status,
                    projects: [project],
                    terminals,
                    operations: [],
                    worktrees: [],
                    ...(accounts ? { accounts } : {}),
                  },
                });
                break;
              case "terminal.list":
                reply(frame.id, { terminals });
                break;
              case "terminal.create": {
                if (!createdShell) {
                  unsupported(frame.id, frame.op);
                  break;
                }
                const position = terminals.length;
                const added: Common_Terminal = {
                  ...createdShell,
                  id: `01a254bc-f780-700a-800a-${String(position).padStart(12, "0")}`,
                  position,
                };
                terminals.push(added);
                send({
                  t: "evt",
                  sub: 1,
                  ev: ++ev,
                  name: "terminal.added",
                  data: { terminal: added },
                });
                reply(frame.id, { terminal: added });
                break;
              }
              case "terminal.attach": {
                if (terminalSnapshot === undefined) {
                  unsupported(frame.id, frame.op);
                  break;
                }
                stream++;
                const mode =
                  (frame.args as { mode?: string }).mode ?? "control";
                const bytes = encoder.encode(terminalSnapshot);
                reply(frame.id, {
                  stream,
                  mode,
                  mode_used: "snapshot",
                  generation: terminal.generation,
                  state: terminal.state,
                  size: terminal.size,
                  output_epoch: epoch,
                  seq_head: bytes.length,
                });
                send({
                  t: "evt",
                  stream,
                  name: "stream.snapshot",
                  data: {
                    snap: 1,
                    seq: bytes.length,
                    generation: terminal.generation,
                    ...terminal.size,
                    encoding: "vt-replay-1",
                    bytes: bytes.length,
                  },
                });
                const message = new Uint8Array(17 + bytes.length);
                message[0] = 1;
                const header = new DataView(message.buffer, 1);
                header.setUint8(0, 2);
                header.setUint8(1, 1);
                header.setUint32(4, stream);
                header.setBigUint64(8, BigInt(bytes.length));
                message.set(bytes, 17);
                channel?.({ index: index++, message });
                break;
              }
              // Never answered: the operation stays running.
              case "terminal.respawn":
                break;
              case "terminal.detach":
                reply(frame.id, {});
                break;
              case "role.list":
                reply(frame.id, { roles });
                break;
              case "control.approval.list":
                reply(frame.id, { approvals: [] });
                break;
              case "control.session.list":
                reply(frame.id, { sessions: [] });
                break;
              case "worktree.list":
                reply(frame.id, { worktrees: [] });
                break;
              case "account.model_options":
              case "account.model_options_refresh": {
                const refreshing = frame.op === "account.model_options_refresh";
                if (refreshing && catalogState === "refreshing") break;
                if (!refreshing) modelOptionsReads++;
                const builtIn = catalogState === "built-in";
                const configured =
                  catalogState === undefined || catalogState === "configured";
                const remote = !builtIn && !configured;
                const accountId =
                  (frame.args as { account_id?: string }).account_id ??
                  accounts?.[0]?.id ??
                  terminal.accounts?.[0]?.account_id ??
                  null;
                // The names of the documentation, and an account under a seen policy.
                if (
                  catalogState === "documented" ||
                  catalogState === "organization"
                ) {
                  const named = catalogState === "documented";
                  reply(frame.id, {
                    default_model: null,
                    models: (named
                      ? ["opus", "sonnet", "haiku", "fable"]
                      : []
                    ).map((id) => ({
                      id,
                      output_micros_per_mtok: null,
                      efforts: null,
                    })),
                    efforts: ["low", "medium", "high", "xhigh", "max"],
                    catalog: {
                      account_id: accountId,
                      account_kind: "subscription",
                      source: named ? "documented" : null,
                      fetched_at: null,
                      stale_at: null,
                      published_on: null,
                      refreshable: named,
                      status: named ? "stale" : "unavailable",
                      error: named ? null : "unsupported",
                      ...(named ? {} : { set_by_organization: true }),
                    },
                  });
                  break;
                }
                reply(frame.id, {
                  default_model: "claude-opus-5-5",
                  models: [
                    ...(!builtIn
                      ? [
                          {
                            id: "opus",
                            output_micros_per_mtok: null,
                            efforts:
                              catalogState === "current" ? ["high"] : null,
                          },
                        ]
                      : []),
                    {
                      id: "claude-opus-5-5",
                      output_micros_per_mtok: 25_000_000,
                      efforts: catalogState === "current" ? ["low"] : null,
                    },
                    {
                      id: "claude-sonnet-5-5",
                      output_micros_per_mtok: 15_000_000,
                      efforts: modelWithoutEffort ? [] : null,
                    },
                    ...(remote
                      ? [
                          {
                            id: "opus[1m]",
                            output_micros_per_mtok: null,
                            efforts: [],
                          },
                          {
                            id: "opusplan",
                            output_micros_per_mtok: null,
                            efforts: [],
                          },
                          {
                            id: "unpriced-fixture",
                            display_name: "Unpriced model",
                            output_micros_per_mtok: null,
                            efforts: null,
                          },
                        ]
                      : []),
                  ],
                  efforts: ["low", "medium", "high", "xhigh", "max"],
                  catalog: {
                    account_id: accountId,
                    account_kind: remote ? "api_key" : "subscription",
                    source: remote
                      ? "vendor_api"
                      : builtIn
                        ? "ade_builtin"
                        : "configured",
                    fetched_at: remote ? "2026-12-17T15:37:00.000Z" : null,
                    stale_at: remote ? "2026-12-17T15:42:00.000Z" : null,
                    published_on: builtIn ? "2026-12-17" : null,
                    refreshable: remote,
                    status:
                      catalogState === "offline"
                        ? "offline"
                        : catalogState === "refreshing"
                          ? "stale"
                          : "ready",
                    error: catalogState === "offline" ? "offline" : null,
                  },
                });
                break;
              }
              case "account.list":
                reply(frame.id, {
                  accounts: accounts ?? [
                    {
                      id: terminal.accounts?.[0]?.account_id,
                      label: "Рабочий аккаунт",
                    },
                  ],
                });
                break;
              case "account.resolve": {
                const { client, account_id } = frame.args as {
                  client: string;
                  account_id?: string;
                };
                const account = resolvesDefault
                  ? accounts?.find(
                      (row) =>
                        row.client === client &&
                        (account_id ? row.id === account_id : row.is_default),
                    )
                  : undefined;
                if (!account) {
                  unsupported(frame.id, frame.op);
                  break;
                }
                reply(frame.id, {
                  account,
                  binding: {
                    client,
                    account_id: account.id,
                    resolved_by: account_id ? "explicit" : "client_default",
                  },
                });
                break;
              }
              case "dialogue.read": {
                const { terminal_id } = frame.args as { terminal_id: string };
                if (
                  terminal_id !== terminal.id &&
                  terminal_id !== standaloneDialogue
                ) {
                  reply(frame.id, {
                    state: "unavailable",
                    client: "claude_code",
                    reason: "session_pending",
                  } satisfies Common_dialogue_read_result);
                  break;
                }
                reply(frame.id, {
                  state: "available",
                  client:
                    terminal_id === standaloneDialogue
                      ? "claude_code"
                      : (terminal.agent?.client ?? "claude_code"),
                  session_id:
                    terminal_id === standaloneDialogue
                      ? "3fd1071a-625e-4952-adaa-31bedfa2bbc2"
                      : (terminal.agent?.session?.id ?? undefined),
                  generation: terminal.generation,
                  items: [],
                  start: 0,
                  end: 0,
                  size: 0,
                  older: false,
                  more: false,
                } satisfies Common_dialogue_read_result);
                break;
              }
              case "account.project.get":
                reply(frame.id, {
                  settings: projectSettings,
                  ...(shares ? { shares } : {}),
                });
                break;
              case "account.project.set": {
                const draft = frame.args as Common_AccountProjectSettings;
                projectSets.push(draft);
                projectSettings = draft;
                send({
                  t: "evt",
                  sub: 1,
                  ev: ++ev,
                  name: "account.project.updated",
                  data: { settings: projectSettings },
                });
                reply(frame.id, { settings: projectSettings });
                break;
              }
              // S3-H5: the core's estimate for «Заменить агента» (handover.md
              // 4.2). The panel sends nothing without it. The session goes on
              // in the same client when it is resumable, moving to another
              // account of that client when one is chosen.
              case "agent.handover_pack": {
                const target = (
                  frame.args as {
                    target: { client?: string; account_id?: string };
                  }
                ).target;
                const agent = terminal.agent!;
                const own = terminal.accounts?.find(
                  (binding) => binding.client === agent.client,
                )?.account_id;
                const same = !target.client || target.client === agent.client;
                const moves = Boolean(
                  target.account_id && own && target.account_id !== own,
                );
                const turn = agent.state === "running";
                reply(frame.id, {
                  estimate: true,
                  resume:
                    same && agent.session.resumable
                      ? {
                          available: true,
                          via: moves ? "move" : "relaunch",
                          reasons: [],
                          checked: [],
                          deferred: [],
                        }
                      : {
                          available: false,
                          via: null,
                          reasons: [same ? "unverified" : "other_client"],
                          checked: [],
                          deferred: [],
                        },
                  note:
                    terminal.state === "running"
                      ? {
                          possible_after_wait: true,
                          eligible_now: !turn,
                          ...(turn ? { reason_now: "not_idle" } : {}),
                        }
                      : {
                          possible_after_wait: false,
                          eligible_now: false,
                          reason: "not_running",
                        },
                  confirm_default: !same,
                  parts: [],
                });
                break;
              }
              case "agent.relaunch": {
                requests.push(frame.args);
                const { expect_account_id } = frame.args as {
                  expect_account_id?: string;
                };
                if (
                  relaunchAccount &&
                  expect_account_id &&
                  relaunchAccount !== expect_account_id
                ) {
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "conflict",
                      message: "The account changed since it was shown",
                      retryable: true,
                      admitted: false,
                      details: {
                        reason: "account_changed",
                        expected_account_id: expect_account_id,
                        account_id: relaunchAccount,
                      },
                    },
                  });
                  break;
                }
                if (startedElsewhere) {
                  terminal.generation++;
                  terminal.state = "running";
                  if (terminal.agent) terminal.agent.state = "running";
                  updateTerminal(terminal);
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "generation_mismatch",
                      message: "The terminal generation changed",
                      retryable: false,
                      admitted: false,
                      details: { current: terminal.generation },
                    },
                  });
                  break;
                }
                // ADE-183: a start that a gate holds (accounts.md 4.4).
                if (relaunchRefusal) {
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "account_unusable",
                      // The core's sentence for the reason (accounts/gate.rs).
                      message:
                        (relaunchRefusal as { reason?: string }).reason ===
                        "ceiling_unknown"
                          ? "The account's limits are unknown, so its ceiling cannot be checked"
                          : "The account reached its subscription ceiling",
                      retryable: false,
                      admitted: false,
                      details: relaunchRefusal,
                    },
                  });
                  break;
                }
                if (rejectRestart) {
                  rejectRestart = false;
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "internal",
                      message: "Restart refused by fixture",
                      retryable: false,
                      admitted: false,
                      details: {},
                    },
                  });
                  break;
                }
                const args = frame.args as { effort?: string | null };
                terminal.generation++;
                terminal.state = "running";
                if (terminal.agent) {
                  terminal.agent.state = "running";
                  if (savedEffort !== undefined)
                    terminal.agent.effort =
                      "effort" in args ? (args.effort ?? null) : savedEffort;
                }
                updateTerminal(terminal);
                reply(frame.id, { terminal });
                break;
              }
              case "account.update": {
                requests.push(frame.args);
                const id = (frame.args as { account_id: string }).account_id;
                const account = {
                  ...accounts!.find((each) => each.id === id)!,
                  limit_ceiling_percent: undefined,
                  ceiling: undefined,
                };
                send({
                  t: "evt",
                  sub: 1,
                  ev: ++ev,
                  name: "account.updated",
                  data: { account },
                });
                reply(frame.id, { account });
                break;
              }
              case "account.move":
                requests.push(frame.args);
                if (moveRefusal) {
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      // Without a skipped account the session itself was refused.
                      code:
                        "skipped" in moveRefusal
                          ? "no_move_target"
                          : "move_not_supported",
                      message: "the move is refused",
                      retryable: true,
                      admitted: false,
                      details: moveRefusal,
                    },
                  });
                  break;
                }
                asked = frame.args as typeof asked;
                if (
                  billingEnded &&
                  Reflect.get(
                    frame.args as object,
                    "expect_billing_route_verified",
                  )
                ) {
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "conflict",
                      message: "the billing is no longer verified",
                      retryable: true,
                      admitted: false,
                      details: {
                        reason: "billing_changed",
                        account_id: asked?.to_account_id,
                        billing_route_verified: false,
                      },
                    },
                  });
                  break;
                }
                reply(frame.id, { move: moveRecord("waiting_turn_end", null) });
                break;
              case "account.move.preview":
                reply(frame.id, { billing_route_verified: false });
                break;
              case "account.move.get":
                moveReads++;
                if (failedReads > 0) {
                  failedReads--;
                  send({
                    t: "res",
                    id: frame.id,
                    ev,
                    ok: false,
                    error: {
                      code: "internal",
                      message: "the read failed",
                      retryable: false,
                      admitted: false,
                      details: {},
                    },
                  });
                  break;
                }
                reply(frame.id, { move: moveRecord("done", "moved") });
                break;
              default:
                unsupported(frame.id, frame.op);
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

const subscription: Common_Account = {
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

for (const scene of ["unproven", "openai", "new"] as const) {
  test(
    `ADE-1078 describes the payer before a ${scene} Codex start`,
    { tag: "@webkit" },
    async ({ page }) => {
      await page.setViewportSize({ width: 1200, height: 900 });
      const account: Common_Account = {
        ...subscription,
        client: "codex",
        label: "Подписка Codex",
        home: { ...subscription.home, origin: "adopted" },
        sign_in: { ...subscription.sign_in, method: "chatgpt" },
      };
      const binding = {
        client: "codex",
        account_id: accountId,
        resolved_by: "role",
      } as const;
      const stopped: Common_Terminal = {
        ...terminal,
        survivors: "none",
        accounts: [binding],
        agent: {
          ...terminal.agent!,
          client: "codex",
          model: "gpt-6.2-sol",
          notes: [],
          session: {
            ...terminal.agent!.session,
            client: "codex",
            resumable: true,
          },
        },
      };
      await addLateAnswers(page, "account.resolve");
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: stopped,
        epoch,
        at,
        accounts: [account],
      });
      await page.goto(
        `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
      );
      await answerIsLate(page);
      await answerWith(page, "account.resolve", {
        binding,
        account,
        ...(scene === "openai" ? {} : { paid_elsewhere: { kind: "way" } }),
      });
      await releaseAnswers(page);
      const tab = page.getByRole("region", { name: "Агент", exact: true });
      const firstSentence =
        "Не удалось подтвердить, что работа спишется с подписки.";
      const start = page
        .locator(".stopped-role")
        .getByRole("button", { name: "Запустить", exact: true });
      await expect(
        page.locator(".role-view-terminal .stopped-role [data-launch-account]"),
      ).toContainText(`Продолжится на «${account.label}»`);
      if (scene === "new") {
        await tab.getByRole("button", { name: "Ещё действия" }).click();
        const menu = tab.getByRole("group", { name: "Ещё действия" });
        const fresh = menu.getByRole("button", {
          name: "Перезапустить с новой сессией",
        });
        await expect(fresh).toBeEnabled();
        const action = menu.locator(".role-tab-action").filter({
          has: page.getByRole("button", {
            name: "Перезапустить с новой сессией",
          }),
        });
        await expect(action).toContainText(account.label);
        await expect(action.getByText(firstSentence)).toHaveCount(0);
      } else if (scene === "unproven") {
        const warning =
          "Не удалось подтвердить, что работа спишется с подписки. Проверьте вход в «Аккаунтах» или начните новый разговор.";
        await expect(
          page
            .locator(".role-view-terminal .stopped-role")
            .getByText(warning, { exact: true }),
        ).toBeVisible();
        await expect(start).toHaveAccessibleDescription(
          `Продолжится на «${account.label}», это аккаунт агента ${warning}`,
        );
        await expect(start).toBeEnabled();
      } else {
        await expect(start).toBeEnabled();
        await expect(tab.getByText(firstSentence)).toHaveCount(0);
        await expect(
          page
            .locator(".role-view-terminal .stopped-role")
            .getByText(firstSentence),
        ).toHaveCount(0);
      }
      expect(await sentTimes(page, "agent.relaunch")).toBe(0);
    },
  );
}

test(
  "ADE-1078 shows the known cost of resuming Codex on a key",
  {
    annotation: {
      type: "why-engines",
      description: "Check the visible payer text on both engines for ADE-1078.",
    },
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    const account: Common_Account = {
      ...subscription,
      client: "codex",
      kind: "api_key",
      label: "Ключ Codex",
      home: { ...subscription.home, origin: "adopted" },
      sign_in: { ...subscription.sign_in, method: "apiKey" },
    };
    const binding = {
      client: "codex",
      account_id: accountId,
      resolved_by: "role",
    } as const;
    const stopped: Common_Terminal = {
      ...terminal,
      survivors: "none",
      accounts: [binding],
      agent: {
        ...terminal.agent!,
        client: "codex",
        model: "gpt-6.2-sol",
        notes: [],
        session: {
          ...terminal.agent!.session,
          client: "codex",
          resumable: true,
        },
      },
    };
    await addLateAnswers(page, "account.resolve");
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: stopped,
      epoch,
      at,
      accounts: [account],
    });
    await page.goto(
      `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
    );
    await answerIsLate(page);
    await answerWith(page, "account.resolve", {
      account,
      binding,
      paid_elsewhere: { kind: "key" },
    });
    await releaseAnswers(page);

    const tab = page.getByRole("region", { name: "Агент", exact: true });
    const start = page
      .locator(".stopped-role")
      .getByRole("button", { name: "Запустить", exact: true });
    await expect(
      page.locator(".role-view-terminal .stopped-role [data-launch-account]"),
    ).toContainText(`Продолжится на «${account.label}»`);
    await expect(start).toBeEnabled();
    await expect(
      page.locator(".role-view-terminal .stopped-role"),
    ).toContainText("Аккаунт платный: работа тратит деньги.");
    await expect(tab).not.toContainText(
      "Не удалось подтвердить, что работа спишется с подписки.",
    );
    await expect(
      page.locator(".role-view-terminal .stopped-role"),
    ).not.toContainText(
      "Не удалось подтвердить, что работа спишется с подписки.",
    );
    expect(await sentTimes(page, "agent.relaunch")).toBe(0);
  },
);

test(
  "the role header shows the reported context usage",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await addCoreBridge(page, coreBridge, {
      project,
      terminal,
      epoch,
      at,
      roles: [
        {
          id: roleId,
          project_id: projectId,
          key: "agent",
          title: terminal.title,
          client: "claude_code",
          model: null,
          effort: null,
          worktree_id: null,
          terminal_id: terminalId,
          session: null,
          history: [],
          state: "ended",
          created_at: at,
          updated_at: at,
          removed_at: null,
          control: {
            set: "agent",
            started_by: { kind: "owner" },
            keep: null,
            launch: null,
            compaction: { context_used_percent: 37 },
          },
        },
      ],
    });
    await page.goto(
      `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
    );
    const details = page
      .locator(".terminal-head")
      .getByRole("button", { name: "Об агенте", exact: true });
    await expect(details).toBeVisible();
    await details.click();
    const facts = page.locator(".terminal-head .role-control");
    await expect(
      facts.getByText("Контекст 37 %", { exact: true }),
    ).toBeVisible();
  },
);

for (const width of [390, 1024, 1200, 1440]) {
  for (const locale of ["ru", "en"] as const) {
    test(`one terminal header at ${width}px in ${locale}`, async ({
      page,
    }, info) => {
      const ru = locale === "ru";
      const hasStandaloneDialogue = width !== 390;
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.addInitScript((value) => {
        localStorage.setItem("ade.ui.language.v1", value);
      }, locale);

      const role: Common_Terminal = {
        ...terminal,
        title: ru ? "Агент" : "Agent",
        title_user: ru ? "Агент" : "Agent",
        state: "running",
        exit: null,
        agent: { ...terminal.agent!, state: "running", notes: [] },
      };
      const shell: Common_Terminal = {
        ...role,
        id: "01a254bc-f780-7006-8006-5eed00000006",
        position: 1,
        shell: { program: "/bin/bash", args: [] },
        cwd: "/projects/Sample/",
        title: "user@host:~/projects/Sample",
        title_program: "user@host:~/projects/Sample",
        title_user: null,
        accounts: undefined,
        agent: undefined,
      };
      const detected: Common_Terminal = {
        ...shell,
        id: "01a254bc-f780-7007-8007-5eed00000007",
        position: 2,
        title: "✳ Claude Code",
        title_program: "✳ Claude Code",
        accounts: [
          {
            client: "claude_code",
            account_id: accountId,
            resolved_by: "project",
          },
        ],
      };
      const windows: Common_Terminal = {
        ...shell,
        id: "01a254bc-f780-7008-8008-5eed00000008",
        position: 3,
        cwd: "C:\\Projects\\Windows worktree\\",
        shell: { program: "C:\\Program Files\\PowerShell\\pwsh.exe", args: [] },
      };
      await addCoreBridge(page, coreBridge, {
        project: { ...project, agent_mode: "team" },
        terminal: role,
        extraTerminals: [shell, detected, windows],
        createdShell: { ...shell, cwd: project.path },
        standaloneDialogue: hasStandaloneDialogue ? detected.id : undefined,
        accounts: [
          {
            ...subscription,
            limits: {
              source: "claude_statusline",
              read_at: at,
              verdict: "room",
              windows: [
                {
                  name: "session",
                  used_percent: 36,
                  resets_at: null,
                  window_minutes: null,
                  reached: false,
                },
              ],
            },
          },
        ],
        terminalSnapshot: "$ git status --short\r\n",
        epoch,
        at,
      });
      await page.goto(
        `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
      );
      if (width > 390)
        await expect(page.locator(".shell > .rail")).toBeVisible();
      const header = page.locator(".terminal-head");
      const tabs = header.getByRole("tablist");
      const launchers = [
        ru ? "Новый терминал" : "New terminal",
        ru ? "Терминал с агентом" : "Terminal with an agent",
      ];
      const close = ru ? "Завершить терминал" : "Close terminal";
      const dialogue = ru ? "Диалог" : "Dialogue";
      const terminalView = ru ? "Терминал" : "Terminal";
      const standalone = ru ? "Вне роли проекта" : "Outside a project role";
      const running = ru ? "Работает" : "Running";
      let standaloneLauncherPositions: number[] | undefined;
      const cases = [
        [
          "role",
          `${role.title} · 1`,
          [
            ru ? "Остановить" : "Stop",
            ru ? "Ещё действия" : "More actions",
            ...launchers,
            terminalView,
            dialogue,
            ru ? "Письма" : "Letters",
          ],
        ],
        ["shell", "Sample · 2", [close, ...launchers]],
        [
          "detected",
          "Claude Code · 3",
          [close, ...(hasStandaloneDialogue ? [dialogue] : []), ...launchers],
        ],
      ] as const;
      for (const [kind, name, order] of cases) {
        const tab = tabs.getByRole("tab", { name, exact: true });
        await tab.click();
        await expect(tab).toHaveClass(/\bis-active\b/);
        await expect(header.locator(".terminal-tab.is-active")).toHaveCount(1);
        const accountsButton = header.locator(
          ".terminal-tabs-row > .tab-accounts-menu > button",
        );
        if (width === 390) {
          await expect(accountsButton).toHaveAccessibleName(
            ru ? "Аккаунты" : "Accounts",
          );
        } else {
          await expect(accountsButton).toHaveText(ru ? "Аккаунты" : "Accounts");
        }
        await expect(
          header.getByRole("button", {
            name: ru ? "Аккаунты" : "Accounts",
            exact: true,
          }),
        ).toHaveCount(1);
        const actionRow = header.locator(
          ".role-tab-actions, .role-tab-header > .terminals-bar, .role-tab-header > .role-views",
        );
        const detach = ru ? "Отключить" : "Detach";
        const outputActions = ru ? "Действия с выводом" : "Output actions";
        const expectedOrder =
          width === 390
            ? kind === "role"
              ? [detach, outputActions, ...order]
              : kind === "detected"
                ? [
                    close,
                    ru ? "Ещё действия" : "More actions",
                    detach,
                    ...launchers,
                  ]
                : [close, detach, ...launchers]
            : order;
        const buttons = expectedOrder.map((label) =>
          actionRow.getByRole("button", { name: label, exact: true }),
        );
        for (const button of buttons) await expect(button).toBeVisible();
        await expect(actionRow.getByRole("button")).toHaveCount(
          expectedOrder.length,
        );
        if (width === 390) {
          await expect(header).toHaveAttribute("data-compact", "");
          if (kind === "role") {
            const detailsToggle = header.locator(
              ".role-details > .more-menu-toggle",
            );
            await expect(detailsToggle).toBeVisible();
            await expect(detailsToggle).toHaveAccessibleName(
              ru ? "Об агенте, Работает" : "About the agent, Running",
            );
            await detailsToggle.click();
            const detailsState = header.locator(
              ".role-details .role-tab-state",
            );
            await expect(detailsState).toBeVisible();
            await expect(detailsState).toHaveText(running);
            await detailsToggle.click();
            await expect(buttons[0]!).toHaveClass(
              "quiet icon-button terminal-attach",
            );
            await expect(buttons[0]!.locator("svg:visible")).toHaveCount(1);
            await expect(buttons[1]!).toHaveClass(
              "quiet terminal-output-toggle",
            );
            await expect(buttons[1]!.locator("svg:visible")).toHaveCount(1);
            await expect(buttons[2]!).toHaveClass("quiet");
            await expect(
              buttons[2]!.locator("svg.role-action-short-icon:visible"),
            ).toHaveCount(1);
            await expect(buttons[3]!).toHaveClass("icon-button role-tab-more");
          } else {
            await expect(buttons[0]!).toHaveClass("quiet");
            await expect(
              buttons[0]!.locator("svg.role-action-short-icon:visible"),
            ).toHaveCount(1);
            const detachIndex = kind === "detected" ? 2 : 1;
            if (kind === "detected") {
              await expect(buttons[1]!).toHaveClass(
                "icon-button more-menu-toggle",
              );
            }
            await expect(buttons[detachIndex]!).toHaveClass(
              "quiet icon-button terminal-attach",
            );
            await expect(
              buttons[detachIndex]!.locator("svg:visible"),
            ).toHaveCount(1);
          }
        } else {
          await expect(buttons[0]!).toHaveClass("quiet");
          await expect(buttons[0]!.locator("svg:visible")).toHaveCount(0);
        }
        const bounds = await Promise.all(
          buttons.map((button) => button.boundingBox()),
        );
        if (kind === "role") {
          const firstSwitch = bounds.length - 3;
          const launcherRow = bounds[0]!;
          const switchRow = bounds[firstSwitch]!;
          const overlapsRow = (
            box: typeof launcherRow,
            row: typeof launcherRow,
          ) => box.y < row.y + row.height && row.y < box.y + box.height;
          const switchWraps = !overlapsRow(switchRow, launcherRow);
          if (width >= 1200) expect(switchWraps).toBe(false);
          for (let index = 1; index < bounds.length; index++) {
            const earlier = bounds[index - 1]!;
            const next = bounds[index]!;
            const row =
              switchWraps && index >= firstSwitch ? switchRow : launcherRow;
            expect(overlapsRow(next, row)).toBe(true);
            if (switchWraps && index === firstSwitch) {
              const launcherBottom = Math.max(
                ...bounds
                  .slice(0, firstSwitch)
                  .map((box) => box!.y + box!.height),
              );
              expect(launcherBottom).toBeLessThanOrEqual(next.y);
            } else {
              expect(earlier.x + earlier.width).toBeLessThanOrEqual(next.x);
            }
          }
        } else if (width === 390) {
          const firstBar = bounds.length - 3;
          const topRow = bounds.slice(0, firstBar);
          const barRow = bounds.slice(firstBar);
          for (let index = 1; index < topRow.length; index++) {
            const earlier = topRow[index - 1]!;
            const next = topRow[index]!;
            expect(earlier.x + earlier.width).toBeLessThanOrEqual(next.x);
          }
          const topBottom = Math.max(
            ...topRow.map((box) => box!.y + box!.height),
          );
          expect(topBottom).toBeLessThanOrEqual(barRow[0]!.y);
          for (let index = 1; index < barRow.length; index++) {
            const earlier = barRow[index - 1]!;
            const next = barRow[index]!;
            expect(earlier.x + earlier.width).toBeLessThanOrEqual(next.x);
          }
          const positionsOfLaunchers = barRow.slice(-2).map((box) => box!.x);
          if (standaloneLauncherPositions)
            expect(positionsOfLaunchers).toEqual(standaloneLauncherPositions);
          else standaloneLauncherPositions = positionsOfLaunchers;
          await expect(header.locator(".role-tab-state")).toHaveText(running);
        } else {
          const positions = bounds.map((box) => box!.x);
          expect(positions).toEqual([...positions].sort((a, b) => a - b));
          const positionsOfLaunchers = positions.slice(-2);
          if (standaloneLauncherPositions)
            expect(positionsOfLaunchers).toEqual(standaloneLauncherPositions);
          else standaloneLauncherPositions = positionsOfLaunchers;
          const gap = (index: number) =>
            bounds[index + 1]!.x - (bounds[index]!.x + bounds[index]!.width);
          const launcherGap = gap(bounds.length - 2);
          for (let index = 0; index < bounds.length - 2; index++) {
            expect(gap(index)).toBeCloseTo(launcherGap, 0);
          }
          await expect(header.locator(".role-tab-state")).toHaveText(running);
        }
        if (kind === "detected") {
          await expect(header.locator(".role-tab-title")).toContainText(
            standalone,
          );
          const standaloneToggle = header.locator(
            ".terminal-standalone-menu > .more-menu-toggle",
          );
          if (width === 390) {
            await expect(header.locator(".role-tab-state")).toHaveAttribute(
              "title",
              standalone,
            );
            await expect(header.locator(".role-tab-facts")).toBeHidden();
            await standaloneToggle.click();
            await expect(header.locator(".role-tab-facts")).toBeVisible();
          }
          await expect(header.locator(".role-tab-facts dt")).toHaveText(
            ru ? ["Аккаунт", "Лимит"] : ["Account", "Limit"],
          );
          await expect(header.locator(".role-tab-facts dd").first()).toHaveText(
            subscription.label,
          );
          await expect(header.locator(".role-tab-facts dd").last()).toHaveText(
            ru ? /^осталось 64\s*%$/ : "64% left",
          );
          if (width === 390) {
            await standaloneToggle.click();
            await expect(header.locator(".role-tab-facts")).toBeHidden();
          }
          if (hasStandaloneDialogue) {
            await actionRow
              .getByRole("button", { name: dialogue, exact: true })
              .click();
            await expect(
              page.getByRole("region", { name: dialogue, exact: true }),
            ).toBeVisible();
            if (width <= 1024) {
              await page
                .locator(".role-views")
                .getByRole("button")
                .first()
                .click();
            }
          }
        } else {
          await expect(
            header.getByText(standalone, { exact: true }),
          ).toHaveCount(0);
          if (kind === "shell") {
            const folder = header.getByRole("heading", {
              name: "Sample",
              exact: true,
            });
            await expect(folder).toBeVisible();
            await expect(folder).toHaveAttribute("title", shell.cwd);
            await expect(
              header.getByText("bash", { exact: true }),
            ).toBeVisible();
          }
        }
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await page.evaluate(() => document.fonts.ready);
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(
            `${info.project.name}-ade-288-${kind}-${width}-${locale}.png`,
          ),
          animations: "disabled",
        });
      }
      const windowsTab = tabs.getByRole("tab", {
        name: "Windows worktree · 4",
        exact: true,
      });
      await windowsTab.click();
      await expect(
        header.getByRole("heading", { name: "Windows worktree", exact: true }),
      ).toBeVisible();
      await expect(header.getByText("pwsh.exe", { exact: true })).toBeVisible();
      await expect(tabs.getByText(/user@host/)).toHaveCount(0);

      for (const [kind, name] of cases) {
        await test.step(`click both launchers on the ${kind} tab`, async () => {
          const tab = tabs.getByRole("tab", { name, exact: true });
          await tab.click();
          await expect(tab).toHaveAttribute("aria-selected", "true");
          const menu = header.getByRole("button", {
            name: launchers[1],
            exact: true,
          });
          await menu.click({ timeout: 5_000 });
          const panel = header.getByRole("group", { name: launchers[1] });
          await expect(panel).toBeVisible();
          await expect(panel.getByRole("combobox")).toBeVisible();
          await menu.click();
          await expect(panel).toBeHidden();

          const before = await tabs.getByRole("tab").count();
          await header
            .getByRole("button", { name: launchers[0], exact: true })
            .click({ timeout: 5_000 });
          await expect(tabs.getByRole("tab")).toHaveCount(before + 1);
          await expect(tabs.getByRole("tab", { selected: true })).toHaveText(
            `${project.key} · ${before + 1}`,
          );
        });
      }
    });
  }
}

const projectAccountsWidths = [390, 1024, 1200, 1440];

async function openProjectAccounts(page: Page, width: number) {
  const accounts = [
    subscription,
    {
      ...subscription,
      id: secondAccountId,
      label: "Резервная подписка",
      is_default: false,
      limit_ceiling_percent: 50,
    },
  ];
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addCoreBridge(page, coreBridge, {
    project,
    terminal,
    epoch,
    at,
    accounts,
    projectSettings: {
      project_id: projectId,
      auto_move: false,
      allowed: [
        { account_id: accountId, client: "claude_code", spend_cap: null },
      ],
    } satisfies Common_AccountProjectSettings,
  });
  await page.goto(`/?project=${projectId}&tab=settings`);
}

async function showProjectAccounts(block: Locator, note: string) {
  await block.page().evaluate(() => document.fonts.ready);
  await block.evaluate((element) =>
    element.scrollIntoView({ block: "center" }),
  );
  await expect(block.getByText(note, { exact: true })).toBeInViewport({
    ratio: 1,
  });
}

for (const width of projectAccountsWidths) {
  test(`project accounts can be ordered and saved at ${width}px`, async ({
    page,
  }, info) => {
    const viewport = { width, height: width === 390 ? 844 : 900 };
    await openProjectAccounts(page, width);
    const block = page.getByRole("region", { name: "Аккаунты проекта" });
    const autoMove = block.getByRole("switch", {
      name: "Автоматически переносить сессии",
    });
    const note =
      "При подтверждённом лимите переносит сессию на другую подписку из аккаунтов проекта без доплат.";
    await expect(autoMove).toBeEnabled();
    await expect(autoMove).toHaveAccessibleDescription(note);
    await expect(
      block.getByText(
        "При запуске из проекта adehq берёт первый аккаунт в списке для каждой программы.",
        { exact: true },
      ),
    ).toBeVisible();
    await expect(autoMove).not.toBeChecked();
    if (width !== 390) {
      await expect(
        page.getByRole("navigation", { name: "Проекты" }),
      ).toBeVisible();
    }
    await showProjectAccounts(block, note);
    await shot(page, {
      path: info.outputPath(`auto-move-off-${width}.png`),
      animations: "disabled",
    });
    await autoMove.click();
    await expect(autoMove).toBeChecked();
    await shot(page, {
      path: info.outputPath(`auto-move-on-${width}.png`),
      animations: "disabled",
    });
    // ADE-167: the share is a select; its closed list holds the same text.
    const share = block.getByRole("combobox", { name: "Предел проекта" });
    await expect(share).toHaveText("Без предела");
    await block.getByRole("button", { name: "Изменить" }).click();
    await block.getByLabel("Предел проекта (%)").fill("50");
    // ADE-73: the app's dropdown took the native select's place.
    await block.getByRole("combobox", { name: "Добавить аккаунт" }).click();
    await block
      .getByRole("option", { name: "Claude Code · Резервная подписка" })
      .click();
    await block.getByRole("button", { name: "Добавить аккаунт" }).click();
    await block
      .getByRole("button", { name: /Поднять .*Резервная подписка/ })
      .click();
    const first = block.getByRole("listitem").first();
    await expect(
      first.getByText("Claude Code · Резервная подписка"),
    ).toBeVisible();
    await first.getByRole("checkbox", { name: "Бюджет" }).check();
    await first.getByLabel("Сумма").fill("12,50");
    await first.getByLabel("Код валюты").fill("USD");
    await expect(
      block.getByRole("button", { name: "Сохранить аккаунты проекта" }),
    ).toBeEnabled();
    expect(
      await block.evaluate((element) => element.scrollWidth),
    ).toBeLessThanOrEqual(
      await block.evaluate((element) => element.clientWidth),
    );
    await page.evaluate(() => document.fonts.ready);
    // The form scrolls inside the project page at phone height. Keep the test
    // width and use a taller viewport to capture the entire editor.
    await page.setViewportSize({ width, height: 1400 });
    await first.getByLabel("Код валюты").blur();
    await shot(block, {
      path: info.outputPath(`project-accounts-edit-${width}.png`),
      animations: "disabled",
    });
    await page.setViewportSize(viewport);
    await block
      .getByRole("button", { name: "Сохранить аккаунты проекта" })
      .click();
    await expect(share).toHaveText("50 %");
    await expect(autoMove).toBeChecked();
    await autoMove.click();
    await expect(autoMove).not.toBeChecked();
    await expect(block.getByRole("listitem").first()).toContainText(
      "12,50 USD в месяц",
    );
    await expect(
      block.getByText(/работающие останавливаются в конце хода/),
    ).toBeVisible();
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await expect(autoMove).toBeEnabled();
    await shot(block, {
      path: info.outputPath(`project-accounts-${width}.png`),
      animations: "disabled",
    });
  });
}

test(
  "a project's spend cap is typed and read as an ordinary amount",
  {
    tag: "@webkit",
    annotation: [
      { type: "why-widths", description: "frames of the form and its refusal" },
      {
        type: "why-languages",
        description: "the separator follows the language",
      },
    ],
  },
  async ({ page }, info) => {
    const english = await page.context().newPage();
    for (const [view, lang, widths] of [
      [page, "ru", [390, 1440]],
      [english, "en", [390]],
    ] as const) {
      const ru = lang === "ru";
      await view.addInitScript((value) => {
        localStorage.setItem("ade.ui.language.v1", value);
      }, lang);
      await openProjectAccounts(view, widths[0]);
      const block = view.getByRole("region", {
        name: ru ? "Аккаунты проекта" : "Project accounts",
      });
      const edit = block.getByRole("button", {
        name: ru ? "Изменить" : "Edit",
        exact: true,
      });
      const save = block.getByRole("button", {
        name: ru ? "Сохранить аккаунты проекта" : "Save project accounts",
      });
      const amount = block.getByLabel(ru ? "Сумма" : "Amount");
      const frame = async (name: string) => {
        await view.evaluate(() => document.fonts.ready);
        for (const width of widths) {
          // Tall enough for the whole form, as in the case above.
          await view.setViewportSize({ width, height: 1400 });
          await shot(block, {
            path: info.outputPath(`spend-cap-${name}-${lang}-${width}.png`),
            animations: "disabled",
          });
        }
      };

      await edit.click();
      await block
        .getByRole("checkbox", { name: ru ? "Бюджет" : "Budget" })
        .check();
      await amount.fill("12,505");
      await block.getByLabel(ru ? "Код валюты" : "Currency code").fill("USD");
      await expect(amount).toHaveAccessibleDescription(
        ru
          ? "Для USD введите не больше 2 знаков после запятой."
          : "Type at most 2 digits after the decimal point for USD.",
      );
      await expect(save).toBeDisabled();
      await frame("refused");

      // The other language's separator is taken too.
      await amount.fill(ru ? "12.50" : "12,50");
      await expect(amount).not.toHaveAttribute("aria-invalid");
      await save.click();
      await expect(block.getByRole("listitem").first()).toContainText(
        ru ? "12,50 USD в месяц" : "12.50 USD per month",
      );
      expect(
        await view.evaluate(
          () =>
            (
              window as unknown as {
                ADE_PROJECT_SETS: Common_AccountProjectSettings[];
              }
            ).ADE_PROJECT_SETS.at(-1)?.allowed[0]?.spend_cap,
        ),
      ).toEqual({ amount_minor: 1250, currency: "USD", period: "month" });
      await frame("saved");
      await edit.click();
      await expect(amount).toHaveValue(ru ? "12,50" : "12.50");
    }
  },
);

test.describe("English project accounts copy", () => {
  test.use({ locale: "en-US" });

  for (const width of projectAccountsWidths) {
    test(`Settings accounts wording at ${width}px`, async ({ page }, info) => {
      await openProjectAccounts(page, width);
      const block = page.getByRole("region", { name: "Project accounts" });
      const autoMove = block.getByRole("switch", {
        name: "Automatically move sessions",
      });
      const note =
        "At a verified limit, adehq moves the session to another subscription among the project's accounts at no extra cost.";
      await expect(autoMove).toBeEnabled();
      await expect(autoMove).toHaveAccessibleDescription(note);
      await expect(
        block.getByText(
          "When you start from a project, adehq uses the first account listed for each program.",
          { exact: true },
        ),
      ).toBeVisible();
      await showProjectAccounts(block, note);
      await shot(page, {
        path: info.outputPath(`ade-237-project-accounts-en-${width}.png`),
        animations: "disabled",
      });
    });
  }
});

// ADE-718: the spaces that the amount field puts between thousands never turn an
// edit into a refusal or another sum, and the account's line reads whole.
test(
  "an account's line and a grouped amount on a phone",
  { tag: "@webkit" },
  async ({ page }, info) => {
    await openProjectAccounts(page, 390);
    const block = page.getByRole("region", { name: "Аккаунты проекта" });
    const edit = block.getByRole("button", { name: "Изменить", exact: true });
    const save = block.getByRole("button", {
      name: "Сохранить аккаунты проекта",
    });
    const currency = block.getByLabel("Код валюты").first();
    const amount = block.getByLabel("Сумма").first();
    await edit.click();
    await block.getByRole("combobox", { name: "Добавить аккаунт" }).click();
    await block
      .getByRole("option", { name: "Claude Code · Резервная подписка" })
      .click();
    await block.getByRole("button", { name: "Добавить аккаунт" }).click();
    await block
      .getByRole("button", { name: /Поднять .*Резервная подписка/ })
      .click();
    await block.getByRole("checkbox", { name: "Бюджет" }).first().check();
    await currency.fill("USD");

    // Left, the field groups; entered again, it holds the digits alone.
    await amount.fill("1250");
    await currency.focus();
    await expect(amount).toHaveValue("1\u00a0250");
    await amount.focus();
    await expect(amount).toHaveValue("1250");
    await amount.press("Home");
    await amount.press("ArrowRight");
    await amount.press("Delete");
    await expect(amount).toHaveValue("150");
    await expect(amount).not.toHaveAttribute("aria-invalid");
    await currency.focus();
    await expect(amount).toHaveValue("150");

    // Typed by a person it may mean 12,50, so it stays refused and as typed.
    await amount.fill("12 50");
    await currency.focus();
    await expect(amount).toHaveValue("12 50");
    await expect(amount).toHaveAttribute("aria-invalid", "true");
    await expect(save).toBeDisabled();

    await amount.fill("1250,50");
    await currency.focus();
    await page.evaluate(() => document.fonts.ready);
    await amount.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath("amount-field-ru-390.png"),
      animations: "disabled",
    });

    // Enter saves without leaving the field, which groups before the answer.
    await amount.focus();
    await expect(amount).toHaveValue("1250,50");
    await amount.evaluate((field: HTMLInputElement) => {
      const state = window as unknown as {
        ADE_PROJECT_SETS: Common_AccountProjectSettings[];
        ADE_SHOWN?: string;
      };
      new MutationObserver((_, observer) => {
        if (field.isConnected) return;
        state.ADE_SHOWN = field.value;
        observer.disconnect();
      }).observe(document.body, { childList: true, subtree: true });
    });
    await amount.press("Enter");
    const item = block.getByRole("listitem").first();
    const line = item.locator(".muted");
    await expect(line).toHaveText(
      "Потолок подписки 50 % · бюджет 1 250,50 USD в месяц",
    );
    expect(
      await page.evaluate(() => {
        const state = window as unknown as {
          ADE_PROJECT_SETS: Common_AccountProjectSettings[];
          ADE_SHOWN?: string;
        };
        return {
          shown: state.ADE_SHOWN,
          cap: state.ADE_PROJECT_SETS.at(-1)?.allowed[0]?.spend_cap,
        };
      }),
    ).toEqual({
      shown: "1\u00a0250,50",
      cap: { amount_minor: 125050, currency: "USD", period: "month" },
    });

    // The line stands under the name, and the word and its sum on one line.
    const name = item.locator(":scope > span").first();
    const [above, below] = [await name.boundingBox(), await line.boundingBox()];
    expect(below!.y).toBeGreaterThanOrEqual(above!.y + above!.height - 1);
    const lines = await line.evaluate((element) => {
      const text = element.firstChild as Text;
      const range = document.createRange();
      const phrase = "бюджет\u00a01\u00a0250,50\u00a0USD";
      const start = text.data.indexOf(phrase);
      range.setStart(text, start);
      range.setEnd(text, start + phrase.length);
      return new Set(
        [...range.getClientRects()].map((rect) => Math.round(rect.top)),
      ).size;
    });
    expect(lines).toBe(1);
    await line.scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath("account-line-ru-390.png"),
      animations: "disabled",
    });
  },
);

// ADE-718: some keyboards of phones delete without a key event, so nothing but
// the refusal itself can take the field's spaces out before the deletion.
test(
  "a refused save leaves the amount as plain digits to edit",
  { tag: "@webkit" },
  async ({ page }) => {
    await addLateAnswers(page);
    await refuseFromLoad(page, ["account.project.set"]);
    await openProjectAccounts(page, 390);
    const block = page.getByRole("region", { name: "Аккаунты проекта" });
    await block.getByRole("button", { name: "Изменить", exact: true }).click();
    await block.getByRole("checkbox", { name: "Бюджет" }).check();
    await block.getByLabel("Код валюты").fill("USD");
    const amount = block.getByLabel("Сумма");
    await amount.fill("1250 ");
    await amount.press("Enter");
    await expect(block.getByRole("alert")).toBeVisible();
    // No event for a field that has the focus already.
    await amount.focus();
    await expect(amount).toHaveValue("1250");
    await amount.evaluate((field: HTMLInputElement) => {
      field.setSelectionRange(2, 2);
      document.execCommand("delete");
    });
    await expect(amount).toHaveValue("150");
    await expect(amount).not.toHaveAttribute("aria-invalid");
  },
);

// ADE-167: «Предел проекта» is a select that saves at once; the saved accounts
// go back unchanged.
test(
  "the project's share saves at once with its accounts unchanged",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const allowed: Common_AccountProjectSettings["allowed"] = [
      {
        account_id: accountId,
        client: "claude_code",
        spend_cap: { amount_minor: 1250, currency: "USD", period: "month" },
      },
    ];
    await addCoreBridge(page, coreBridge, {
      project,
      terminal,
      epoch,
      at,
      accounts: [subscription],
      projectSettings: {
        project_id: projectId,
        auto_move: false,
        limit_share_percent: 40,
        allowed,
      } satisfies Common_AccountProjectSettings,
    });
    await page.goto(`/?project=${projectId}&tab=settings`);
    const block = page.getByRole("region", { name: "Аккаунты проекта" });
    const share = block.getByRole("combobox", { name: "Предел проекта" });
    // A share set in «Изменить» stays among the choices.
    await expect(share).toHaveText("40 %");
    await expect(share).toBeEnabled();
    await share.click();
    await expect(block.getByRole("option")).toHaveText([
      "Без предела",
      "75 %",
      "50 %",
      "40 %",
      "25 %",
    ]);
    await block.getByRole("option", { name: "50 %", exact: true }).click();
    await expect(share).toHaveText("50 %");
    expect(
      await page.evaluate(
        () =>
          (window as unknown as { ADE_PROJECT_SETS: unknown[] })
            .ADE_PROJECT_SETS,
      ),
    ).toEqual([
      {
        project_id: projectId,
        auto_move: false,
        limit_share_percent: 50,
        allowed,
      },
    ]);
  },
);

// At 800 px the pane is too narrow for every tab; at 1024 px they fit.
for (const width of [390, 800, 1024, 1200, 1440]) {
  for (const language of ["ru", "en"] as const) {
    test.describe(`project tab overflow at ${width}px in ${language}`, () => {
      test.use({
        viewport: { width, height: width === 390 ? 844 : 900 },
        isMobile: width === 390,
        hasTouch: width === 390,
      });

      test("the shell shows where to reach the remaining tabs", async ({
        page,
      }, info) => {
        await page.addInitScript(
          ({ locale, wideTabs }) => {
            localStorage.setItem("ade.ui.language.v1", locale);
            if (!wideTabs) return;
            // Simulate longer tabs so this case still overflows after reload.
            document.addEventListener(
              "DOMContentLoaded",
              () => {
                const style = document.createElement("style");
                style.textContent =
                  ".project-tabs > .project-tab { min-inline-size: 6.5rem; }";
                document.head.append(style);
              },
              { once: true },
            );
          },
          { locale: language, wideTabs: width === 1200 && language === "ru" },
        );
        await addCoreBridge(page, coreBridge, { project, terminal, epoch, at });
        const url = `/?project=${projectId}&tab=terminals&terminal=${terminalId}`;
        await page.goto(url);
        const ru = language === "ru";
        const row = page.getByRole("tablist", {
          name: ru ? "Разделы проекта" : "Project tabs",
          exact: true,
        });
        const selected = row.getByRole("tab", {
          name: ru ? "Терминалы" : "Terminals",
          exact: true,
        });
        const more = page.getByRole("button", {
          name: ru
            ? "Прокрутить к следующим разделам проекта"
            : "Scroll to more project tabs",
          exact: true,
        });
        const earlier = page.getByRole("button", {
          name: ru
            ? "Прокрутить к предыдущим разделам проекта"
            : "Scroll to earlier project tabs",
          exact: true,
        });
        const last = row.getByRole("tab", {
          name: ru ? "Настройки" : "Settings",
          exact: true,
        });
        await expect(selected).toHaveAttribute("aria-selected", "true");
        await page.evaluate(() => document.fonts.ready);

        const hasOverflow = () =>
          row.evaluate((el) => el.scrollWidth > el.clientWidth);
        const tabFits = (tab: Locator) =>
          tab.evaluate((el) => {
            const viewport = el
              .closest('[role="tablist"]')!
              .getBoundingClientRect();
            const box = el.getBoundingClientRect();
            return (
              box.left >= viewport.left - 1 && box.right <= viewport.right + 1
            );
          });
        if (width === 800 || (width === 1200 && ru))
          expect(
            await hasOverflow(),
            `the ${width}px regression needs clipped tabs`,
          ).toBe(true);
        if (width === 390) {
          await expect(more).toBeHidden();
          await expect(earlier).toBeHidden();
          await expect(row).toHaveCSS("overflow-x", "auto");
          await expect(row).toHaveCSS("mask-image", /linear-gradient/);
          const coversPane = await row.evaluate((el) => {
            const frame = el
              .closest(".project-tabs-frame")!
              .getBoundingClientRect();
            const box = el.getBoundingClientRect();
            return (
              Math.abs(box.left - frame.left) <= 1 &&
              Math.abs(box.right - frame.right) <= 1
            );
          });
          expect(coversPane, "the swipe row uses the full width").toBe(true);
        } else if (await hasOverflow()) {
          await expect(
            more,
            "a visible control at the clipped edge",
          ).toBeVisible();
        } else {
          await expect(more).toBeHidden();
          await expect(earlier).toBeHidden();
        }
        await expect.poll(() => tabFits(selected)).toBe(true);
        const cutLabels = () =>
          row.locator(".project-tab > span").evaluateAll((labels) => {
            const row = labels[0]?.closest(".project-tabs");
            if (!row) return [];
            const box = row.getBoundingClientRect();
            const { scrollPaddingLeft, scrollPaddingRight } =
              getComputedStyle(row);
            const left =
              box.left +
              (row.hasAttribute("data-more-start")
                ? parseFloat(scrollPaddingLeft)
                : 0);
            const right =
              box.right -
              (row.hasAttribute("data-more-end")
                ? parseFloat(scrollPaddingRight)
                : 0);
            return labels.flatMap((label) => {
              const text = document.createRange();
              text.selectNodeContents(label);
              const bounds = text.getBoundingClientRect();
              return getComputedStyle(label).visibility === "visible" &&
                (bounds.left < left - 1 || bounds.right > right + 1)
                ? [label.textContent]
                : [];
            });
          });
        await expect.poll(cutLabels).toEqual([]);
        await expect(selected.locator("span")).toBeVisible();

        if (width > 390) {
          await expect(page.locator(".shell > .rail")).toBeVisible();
          await expectColumns(page);
          // Without a column of their own the sections are in the menu's drawer.
          const drawer = width < 1200;
          if (drawer) await page.locator(".topbar-menu").click();
          const rail = page.locator(
            drawer ? "dialog.drawer[open]" : ".workspace > .sections",
          );
          await expect(rail).toBeVisible();
          await expect(
            rail.getByRole("link", {
              name: ru ? "Локальные модели" : "Local models",
              exact: true,
            }),
          ).toBeVisible();
          // The drawer slides in: its labels' boxes are exact once it rests.
          await rail.evaluate(async (sheet) => {
            await Promise.allSettled(
              sheet.getAnimations().map((animation) => animation.finished),
            );
          });
          const clipped = await rail
            .locator(".section-link > span")
            .evaluateAll((labels) =>
              labels.flatMap((label) => {
                const range = document.createRange();
                range.selectNodeContents(label);
                const [line, ...rest] = range.getClientRects();
                const box = label.getBoundingClientRect();
                return line &&
                  rest.length === 0 &&
                  line.left >= box.left - 1 &&
                  line.right <= box.right + 1
                  ? []
                  : [label.textContent];
              }),
            );
          expect(clipped, "every sections rail label fits on one line").toEqual(
            [],
          );
          if (drawer) {
            await page.keyboard.press("Escape");
            await expect(rail).toBeHidden();
          }
        }

        if (width >= 1200) {
          await expect(
            page.getByText(
              ru
                ? "В записи сессии пока нет сообщений."
                : "The session's record has no messages yet.",
              { exact: true },
            ),
          ).toBeVisible();
        }
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(
            `${info.project.name}-ade-250-${language}-${width}.png`,
          ),
          animations: "disabled",
        });

        if (width !== 390 && (await hasOverflow())) {
          const before = await row.evaluate((el) => el.scrollLeft);
          await more.click();
          await expect
            .poll(() => row.evaluate((el) => el.scrollLeft))
            .toBeGreaterThan(before);
          await expect(earlier).toBeVisible();
          await expect.poll(cutLabels).toEqual([]);
          await expect(selected).toHaveAttribute("aria-selected", "true");
        }

        await selected.focus();
        await page.keyboard.press("Home");
        const first = row.getByRole("tab").first();
        await expect(first).toBeFocused();
        await expect(earlier).toBeHidden();
        await expect.poll(cutLabels).toEqual([]);
        const startInset = await first.evaluate((el) => {
          const frame = el.closest(".project-tabs-frame")!;
          return (
            el.getBoundingClientRect().left - frame.getBoundingClientRect().left
          );
        });
        expect(
          Math.abs(startInset),
          "the first tab aligns with the pane",
        ).toBeLessThanOrEqual(1);
        if (width === 390) {
          await expect(row).toHaveAttribute("data-more-end", "");
          await expect(row).toHaveCSS("mask-image", /linear-gradient/);
          await expect(more).toBeHidden();
        }
        await page.keyboard.press("End");
        await expect(last).toBeFocused();
        await expect(last).toHaveAttribute("aria-selected", "true");
        await expect.poll(() => tabFits(last)).toBe(true);
        await expect(more).toBeHidden();
        if (width === 390) {
          await expect(row).toHaveAttribute("data-more-start", "");
          await expect(row).toHaveCSS("mask-image", /linear-gradient/);
          await expect(earlier).toBeHidden();
        } else if (await hasOverflow()) {
          await expect(earlier).toBeVisible();
        }
        await expect.poll(cutLabels).toEqual([]);
        await expect(last.locator("span")).toBeVisible();
        await page.reload();
        await expect(last).toHaveAttribute("aria-selected", "true");
        await expect.poll(() => tabFits(last)).toBe(true);

        if (width === 1200 && ru) {
          await page.setViewportSize({ width: 2200, height: 900 });
          await expect.poll(hasOverflow).toBe(false);
          await expect(more).toBeHidden();
          await expect(earlier).toBeHidden();
        }
      });
    });
  }
}

for (const width of [390, 1440]) {
  test(`a leased role hides unavailable actions and starts a new session at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await addCoreBridge(page, coreBridge, { project, terminal, epoch, at });
    await page.goto(
      `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
    );
    const header = page.getByRole("region", { name: "Агент", exact: true });
    const menu = header.getByRole("group", { name: "Ещё действия" });
    if (width === 390) {
      const details = header.getByRole("button", {
        name: "Об агенте",
        exact: true,
      });
      await expect(details).toBeVisible();
      await details.click();
      await expect(header.getByText("Рабочий аккаунт")).toBeVisible();
      await expect(
        header.getByText("Токены за запуск", { exact: true }),
      ).toBeVisible();
      await expect(header.getByText("12 500", { exact: true })).toBeVisible();
      await details.click();
    }
    // ADE-73: the header shows one action; the others are under «⋯».
    await header.getByRole("button", { name: "Ещё действия" }).click();
    await expect(
      menu.getByRole("button", { name: "Перезапустить ту же сессию" }),
    ).toHaveCount(0);
    if (width !== 390) {
      await expect(header.getByText("Рабочий аккаунт")).toBeVisible();
      await expect(
        header.getByText("Токены за запуск", { exact: true }),
      ).toBeVisible();
      await expect(header.getByText("12 500", { exact: true })).toBeVisible();
    }
    await expect(
      header.getByRole("button", {
        name: "Заменить агента, модель или аккаунт…",
      }),
    ).toBeEnabled();
    await expect(menu.getByRole("button", { name: "Остановить" })).toHaveCount(
      0,
    );
    await expect(
      menu.getByRole("button", { name: "Перезапустить с новой сессией" }),
    ).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: "Завершить терминал" }),
    ).toHaveCount(0);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await page.evaluate(() => document.fonts.ready);
    await shot(header, {
      path: info.outputPath(`role-tab-${width}.png`),
      animations: "disabled",
    });

    // The open menu can cover the stopped card at either width.
    await header.getByRole("button", { name: "Ещё действия" }).press("Escape");

    // ADE-183: «Запустить» starts a new session when Resume is unavailable.
    await page
      .locator(".stopped-role")
      .getByRole("button", { name: "Запустить", exact: true })
      .click();
    await expect
      .poll(() =>
        page.evaluate(
          () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
        ),
      )
      .toEqual([{ role_id: roleId, expect_generation: 1, session: "new" }]);
    await expect(
      header.getByRole("button", { name: "Остановить" }),
    ).toBeEnabled();
    // ADE-73: the terminals are tabs; the selected one names its terminal.
    await expect(
      page
        .getByRole("tablist", { name: "Активный терминал" })
        .getByRole("tab", { selected: true }),
    ).toHaveAttribute("data-terminal", terminalId);
  });
}

/** The role menu is placed once more on the frame after it opens. */
async function menuPlaced(page: Page) {
  await page.evaluate(
    () => new Promise<void>((done) => requestAnimationFrame(() => done())),
  );
}

/**
 * Where the panel and its rows are on the screen, with each button's place in
 * its row before its press transform.
 */
async function actionMenuLayout(menu: Locator) {
  return menu.evaluate((panel) => {
    const bounds = (element: Element) => {
      const { x, y, width, height } = element.getBoundingClientRect();
      return { x, y, width, height };
    };
    return {
      panel: bounds(panel),
      rows: Array.from(panel.querySelectorAll("button"), (button) => ({
        label: button.textContent,
        row: bounds(button.parentElement!),
        button: {
          x: button.offsetLeft - button.parentElement!.offsetLeft,
          y: button.offsetTop - button.parentElement!.offsetTop,
          width: button.offsetWidth,
          height: button.offsetHeight,
        },
      })),
    };
  });
}

test.describe("role menu during a state change", () => {
  const working: Common_Terminal = {
    ...terminal,
    state: "running",
    exit: null,
    survivors: "none",
    agent: { ...terminal.agent!, state: "running", notes: [], usage: null },
  };
  const resumable: Common_Terminal = {
    ...working,
    agent: {
      ...working.agent!,
      session: { ...working.agent!.session, resumable: true },
      usage: terminal.agent!.usage,
    },
  };

  test("the opening frame follows the toggle on the same side, then the menu stays still @webkit", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await page.setViewportSize({ width: 390, height: 844 });
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: working,
      epoch,
      at,
    });
    await page.goto(`/?project=${projectId}`);
    const header = page
      .getByRole("region", { name: "Агент проекта" })
      .getByRole("region", { name: "Агент", exact: true });
    const toggle = header.getByRole("button", { name: "Ещё действия" });
    const menu = header.getByRole("group", { name: "Ещё действия" });
    const restart = menu.getByRole("button", {
      name: "Перезапустить ту же сессию",
    });

    // Hold only the page's frames. Playwright can still wait for the live update.
    const release = await page.evaluateHandle(() => {
      const request = window.requestAnimationFrame;
      const cancel = window.cancelAnimationFrame;
      const held = new Map<number, FrameRequestCallback>();
      let next = 0;
      window.requestAnimationFrame = (callback) => {
        held.set(--next, callback);
        return next;
      };
      window.cancelAnimationFrame = (id) => {
        if (!held.delete(id)) cancel.call(window, id);
      };
      return () => {
        window.requestAnimationFrame = request;
        window.cancelAnimationFrame = cancel;
        const at = performance.now();
        for (const callback of held.values()) callback(at);
      };
    });
    await toggle.click();
    await expect(restart).toBeDisabled();
    const before = await actionMenuLayout(menu);
    const anchor = (await toggle.boundingBox())!;
    expect(before.panel.y).toBeCloseTo(anchor.y + anchor.height + 4, 1);
    const update = (next: Common_Terminal) =>
      page.evaluate((value) => {
        const send = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
          terminal: Common_Terminal,
        ) => void;
        send(value);
      }, next);
    await update(resumable);
    await expect(restart).toBeEnabled();
    const moved = (await toggle.boundingBox())!;
    expect(moved.y).toBeGreaterThan(anchor.y);
    await release.evaluate((run) => run());
    const opened = await actionMenuLayout(menu);
    expect(opened.panel.y).toBeCloseTo(moved.y + moved.height + 4, 1);
    expect(
      await toggle.evaluate((button) => {
        const { x, y, width, height } = button.getBoundingClientRect();
        return button.contains(
          document.elementFromPoint(x + width / 2, y + height / 2),
        );
      }),
    ).toBe(true);

    await update(working);
    await expect(restart).toBeDisabled();
    const after = (await toggle.boundingBox())!;
    console.log("ADE-1225 toggle y", anchor.y, moved.y, after.y);
    expect(after.y).toBeLessThan(moved.y);
    expect((await actionMenuLayout(menu)).rows).toEqual(opened.rows);
  });

  test("Restart says why it waits, and runs in the same menu once the session is ready", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: working,
      epoch,
      at,
    });
    await page.goto(`/?project=${projectId}`);
    const header = page
      .getByRole("region", { name: "Агент проекта" })
      .getByRole("region", { name: "Агент", exact: true });
    await header.getByRole("button", { name: "Ещё действия" }).click();
    const menu = header.getByRole("group", { name: "Ещё действия" });
    const restart = menu.getByRole("button", {
      name: "Перезапустить ту же сессию",
    });
    const waits =
      "Сессия ещё не записана: Claude Code сохраняет её после первого сообщения.";
    await expect(restart).toBeDisabled();
    await expect(restart).toHaveAccessibleDescription(waits);
    await expect(menu.getByText(waits, { exact: true })).toBeVisible();
    await menuPlaced(page);
    const { rows } = await actionMenuLayout(menu);
    await page.evaluate((next) => {
      const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
        terminal: Common_Terminal,
      ) => void;
      update(next);
    }, resumable);
    await expect(restart).toBeEnabled();
    await expect(restart).toHaveAccessibleDescription("");
    expect((await actionMenuLayout(menu)).rows).toEqual(rows);
    await restart.click();
    await expect(
      header.getByRole("group", { name: "Прервать работу агента?" }),
    ).toBeVisible();
  });

  test("«Заменить агента, модель или аккаунт…» in a menu opened during a start runs once the agent does (review B14)", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const starting: Common_Terminal = { ...working, state: "starting" };
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: starting,
      // With control fields, «Восстановление» follows the account item.
      roles: [
        {
          id: roleId,
          project_id: projectId,
          key: "agent",
          title: terminal.title,
          client: "claude_code",
          model: null,
          effort: null,
          worktree_id: null,
          terminal_id: terminalId,
          session: null,
          history: [],
          state: "starting",
          created_at: at,
          updated_at: at,
          removed_at: null,
          control: {
            set: "agent",
            started_by: { kind: "owner" },
            keep: null,
            launch: null,
          },
        },
      ],
      epoch,
      at,
    });
    await page.goto(`/?project=${projectId}`);
    const header = page
      .getByRole("region", { name: "Агент проекта" })
      .getByRole("region", { name: "Агент", exact: true });
    await header.getByRole("button", { name: "Ещё действия" }).click();
    const menu = header.getByRole("group", { name: "Ещё действия" });
    const account = menu.getByRole("button", {
      name: "Заменить агента, модель или аккаунт…",
    });
    const recovery = menu.getByRole("button", {
      name: "Восстановление",
      exact: true,
    });
    const change = (next: Common_Terminal) =>
      page.evaluate((state) => {
        const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
          terminal: Common_Terminal,
        ) => void;
        update(state);
      }, next);
    const placeOf = async () => {
      const box = await recovery.boundingBox();
      if (!box) throw new Error("No «Восстановление» in the menu");
      return box;
    };
    const does = "Новая сессия получит контекст прежней.";
    // In view and disabled while it starts, saying why in words a
    // sighted touch user reads, not only to a screen reader.
    const starts =
      "Агент запускается. Эти действия станут доступны, когда он запустится.";
    await expect(account).toBeVisible();
    await expect(account).toBeDisabled();
    await expect(account).toHaveAccessibleDescription(`${does} ${starts}`);
    const why = menu.getByText(starts, { exact: true });
    await expect(why).toBeVisible();
    const [row, said] = await Promise.all([
      menu.getByRole("button").first().boundingBox(),
      why.boundingBox(),
    ]);
    if (!row || !said) throw new Error("No first row or the reason");
    // Drawn once above the rows, not clipped to a pixel (ADE-483).
    expect(said.width).toBeGreaterThan(40);
    expect(said.height).toBeGreaterThan(8);
    expect(said.y + said.height).toBeLessThanOrEqual(row.y + 1);
    await expect(recovery).toBeEnabled();
    const busyPlace = await placeOf();

    // Review B9: the reason goes and comes back, and the actions under it
    // keep their place.
    await change(working);
    await expect(account).toBeEnabled();
    await expect(why).toHaveCount(0);
    expect(await placeOf()).toEqual(busyPlace);
    await change(starting);
    await expect(account).toBeDisabled();
    await expect(why).toBeVisible();
    expect(await placeOf()).toEqual(busyPlace);
    await change(working);
    await expect(account).toBeEnabled();
    await expect(why).toHaveCount(0);
    expect(await placeOf()).toEqual(busyPlace);

    await expect(account).toHaveAccessibleDescription(does);
    // ADE-482: while idle the line says, muted, the same words in view.
    // Review B24: the line is in the item's own row, the button's wrapper.
    const line = account.locator("xpath=..").locator(".role-action-reason");
    await expect(line).toHaveText(does);
    await expect(line).toBeVisible();
    const tone = (target: typeof line) =>
      target.evaluate((element) => getComputedStyle(element).color);
    expect(await tone(line)).not.toBe(await tone(account));
    // The replacement row opens the handover form.
    await account.click();
    await expect(
      header.getByRole("button", { name: "Заменить", exact: true }),
    ).toBeVisible();
  });

  const scenarios = [
    {
      name: "asks before a new session while Resume becomes available",
      action: "Перезапустить с новой сессией",
      before: working,
      after: resumable,
      outcome: "confirm",
    },
    {
      name: "opens the replace panel while Resume becomes available",
      action: "Заменить агента, модель или аккаунт…",
      before: working,
      after: resumable,
      outcome: "settings",
    },
    {
      name: "requires a fresh Start when the agent exits before its payer is shown",
      action: "Перезапустить с новой сессией",
      before: resumable,
      after: terminal,
      outcome: "disclose",
    },
    {
      name: "starts a new session without asking when the agent exits with a covered payer",
      action: "Перезапустить с новой сессией",
      before: resumable,
      after: terminal,
      outcome: "relaunch",
    },
    {
      name: "refuses Resume when it becomes unavailable under the pointer",
      action: "Перезапустить ту же сессию",
      before: resumable,
      after: terminal,
      outcome: "disabled",
    },
  ] as const;

  for (const { width, terminals } of [
    { width: 390, terminals: false },
    { width: 1440, terminals: false },
    { width: 390, terminals: true },
  ]) {
    for (const scenario of scenarios) {
      if (terminals && scenario.outcome !== "disclose") continue;
      const view = terminals ? " on the Terminals tab" : "";
      test(`${scenario.name} at ${width}px${view}`, async ({ page }, info) => {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        if (scenario.outcome === "disclose") await addLateAnswers(page);
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: scenario.before,
          epoch,
          at,
          ...(scenario.outcome === "confirm" || scenario.outcome === "relaunch"
            ? { accounts: [subscription], resolvesDefault: true }
            : {}),
        });
        const tab = terminals ? `&tab=terminals&terminal=${terminalId}` : "";
        await page.goto(`/?project=${projectId}${tab}`);
        const agent = terminals
          ? page
          : page.getByRole("region", { name: "Агент проекта" });
        const header = agent.getByRole("region", {
          name: "Агент",
          exact: true,
        });
        const more = header.getByRole("button", { name: "Ещё действия" });
        const menu = header.getByRole("group", { name: "Ещё действия" });
        const resume = menu.getByRole("button", {
          name: "Перезапустить ту же сессию",
        });
        const button = menu.getByRole("button", { name: scenario.action });
        const confirm = header.getByRole("group", {
          name: "Прервать работу агента?",
        });
        const settings = header.getByRole("button", {
          name: "Заменить",
          exact: true,
        });
        const requests = () =>
          page.evaluate(
            () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
          );

        await expect(header.locator(".role-tab-state")).toHaveAttribute(
          "data-state",
          "running",
        );
        await page.evaluate(() => document.fonts.ready);
        await more.click();
        if (scenario.before === working) {
          await expect(resume).toBeDisabled();
        } else {
          await expect(resume).toBeEnabled();
        }
        await expect(button).toBeEnabled();
        if (scenario.outcome === "disclose") {
          await expect
            .poll(() => receivedTimes(page, "account.resolve"))
            .toBeGreaterThan(0);
          await expect(button).toHaveAccessibleDescription("");
        }
        if (scenario.outcome === "relaunch") {
          const payer =
            "Начнётся на «Рабочий аккаунт», это аккаунт по умолчанию";
          await expect(button).toHaveAccessibleDescription(payer);
          await expect(menu.getByText(payer, { exact: true })).toBeVisible();
        }
        await button.scrollIntoViewIfNeeded();
        const box = await button.boundingBox();
        if (!box) throw new Error(`No visible ${scenario.action} button`);
        const layout = await actionMenuLayout(menu);

        await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
        await page.mouse.down();
        try {
          await page.evaluate((next) => {
            const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
              terminal: Common_Terminal,
            ) => void;
            update(next);
          }, scenario.after);
          if (scenario.after === resumable) {
            await expect(resume).toBeEnabled();
          } else {
            await expect(header.locator(".role-tab-state")).toHaveAttribute(
              "data-state",
              "ended",
            );
            // Greyed in its place, and the line above the rows says why.
            await expect(resume).toBeVisible();
            await expect(resume).toBeDisabled();
            await expect(resume).toHaveAccessibleDescription(
              "Сессия занята. adehq ещё не убедился, что прежний процесс агента завершён.",
            );
          }
          // An outside scroll notification used to place a shorter panel again.
          await page.evaluate(() => window.dispatchEvent(new Event("scroll")));
          const now = await actionMenuLayout(menu);
          expect(now.rows).toEqual(layout.rows);
          // The line grows the panel at its top edge only.
          expect(now.panel.y + now.panel.height).toBeCloseTo(
            layout.panel.y + layout.panel.height,
            1,
          );
          if (scenario.after === resumable)
            expect(now.panel).toEqual(layout.panel);
          else expect(now.panel.y).toBeLessThan(layout.panel.y);
          if (scenario.outcome === "confirm") {
            await shot(page, {
              path: info.outputPath(`role-menu-${width}.png`),
            });
          }
        } finally {
          await page.mouse.up();
        }

        if (scenario.outcome === "confirm") {
          await expect(
            confirm.getByRole("button", {
              name: "Да, перезапустить с новой сессией",
            }),
          ).toBeFocused();
        } else {
          await expect(confirm).toHaveCount(0);
        }
        if (scenario.outcome === "settings")
          await expect(settings).toBeVisible();
        else await expect(settings).toHaveCount(0);
        if (scenario.outcome === "relaunch") {
          await expect.poll(requests).toEqual([
            {
              role_id: roleId,
              expect_generation: 1,
              session: "new",
              expect_account_id: accountId,
            },
          ]);
        } else {
          expect(await requests()).toEqual([]);
        }
        await expect(more).toHaveAttribute(
          "aria-expanded",
          scenario.outcome === "disabled" ? "true" : "false",
        );
        if (scenario.outcome === "disclose") {
          const card = terminals ? page.locator(".stopped-role") : header;
          const start = card.getByRole("button", {
            name: "Перезапустить с новой сессией",
            exact: true,
          });
          await expect(start).toBeFocused();
          await expect(start).toBeEnabled();
          await expect(start).toHaveAccessibleDescription(
            "Аккаунт может быть платным.",
          );
          expect(await requests()).toEqual([]);
          await start.press("Enter");
          await expect
            .poll(requests)
            .toEqual([
              { role_id: roleId, expect_generation: 1, session: "new" },
            ]);
        }
      });
    }
  }
});

// ADE-483: what an agent cannot do now stays in view, grey, and says why.
test.describe("actions that wait", () => {
  test.use({ timezoneId: "UTC" });
  for (const language of ["ru", "en"] as const) {
    const ru = language === "ru";
    const more = ru ? "Ещё действия" : "More actions";
    const start = async (
      page: Page,
      width: number,
      shown: Common_Terminal,
      extraTerminals: Common_Terminal[] = [],
      open = shown.id,
    ) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.addInitScript((value) => {
        localStorage.setItem("ade.ui.language.v1", value);
      }, language);
      await addCoreBridge(page, coreBridge, {
        project: { ...project, agent_mode: "team" },
        terminal: shown,
        extraTerminals,
        epoch,
        at,
        accounts: [subscription],
      });
      await page.goto(`/?project=${projectId}&tab=terminals&terminal=${open}`);
    };
    const update = (page: Page, next: Common_Terminal) =>
      page.evaluate((state) => {
        const change = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
          terminal: Common_Terminal,
        ) => void;
        change(state);
      }, next);
    const running: Common_Terminal = {
      ...terminal,
      state: "running",
      exit: null,
      survivors: "none",
      agent: {
        ...terminal.agent!,
        state: "running",
        notes: [],
        session: { ...terminal.agent!.session, resumable: true },
      },
    };

    for (const width of [390, 1440]) {
      const frame = async (
        page: Page,
        info: { outputPath: (name: string) => string },
        name: string,
      ) => {
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await shot(page, {
          path: info.outputPath(`ade-483-${name}-${language}-${width}.png`),
          animations: "disabled",
        });
      };

      test(`a menu open through a start keeps its items, ${language} ${width}`, async ({
        page,
      }, info) => {
        await start(page, width, running);
        const header = page.locator(".project-terminals .role-tab-header");
        await header.getByRole("button", { name: more, exact: true }).click();
        await menuPlaced(page);
        const menu = header.getByRole("group", { name: more, exact: true });
        const waiting = ru
          ? "Агент запускается. Эти действия станут доступны, когда он запустится."
          : "The agent is starting. These actions will be available once it has started.";
        const line = menu.getByText(waiting, { exact: true });
        const items = (
          ru
            ? [
                "Перезапустить ту же сессию",
                "Перезапустить с новой сессией",
                "Заменить агента, модель или аккаунт…",
                "Удалить роль",
              ]
            : [
                "Restart the same session",
                "Restart with a new session",
                "Replace agent, model, or account…",
                "Remove role",
              ]
        ).map((name) => menu.getByRole("button", { name, exact: true }));
        const move = menu.getByRole("button", {
          name: ru
            ? "Перенести сессию на другой аккаунт…"
            : "Move session to another account…",
          exact: true,
        });
        await expect(move).toHaveCount(0);
        for (const item of items) await expect(item).toBeEnabled();
        await expect(line).toHaveCount(0);
        const { rows } = await actionMenuLayout(menu);
        const colours = await Promise.all(
          items.map((item) =>
            item.evaluate((button) => getComputedStyle(button).color),
          ),
        );

        const expectBusy = async () => {
          await expect(move).toHaveCount(0);
          await expect(line).toBeInViewport({ ratio: 1 });
          for (const [index, item] of items.entries()) {
            await expect(item).toBeVisible();
            await expect(item).toBeDisabled();
            await expect(item).not.toHaveCSS("color", colours[index]!);
          }
        };

        // The agent starts again under a menu opened while it worked.
        await update(page, { ...running, state: "starting" });
        await expectBusy();
        expect((await actionMenuLayout(menu)).rows).toEqual(rows);
        await frame(page, info, "menu-became-busy");

        // Opened during the start, the menu has the same items, and they
        // stay where they are when the agent runs.
        const toggle = header.getByRole("button", { name: more, exact: true });
        // The panel may cover the button now: close it from the keyboard.
        await toggle.press("Escape");
        await expect(menu).toBeHidden();
        await toggle.click();
        await expectBusy();
        await frame(page, info, "menu-busy");
        const busy = await actionMenuLayout(menu);
        await update(page, running);
        await expect(line).toHaveCount(0);
        await expect(move).toHaveCount(0);
        for (const item of items) await expect(item).toBeEnabled();
        expect((await actionMenuLayout(menu)).rows).toEqual(busy.rows);
        await frame(page, info, "menu-became-free");
      });

      test(`a low window's menu keeps its rows as the reason comes and goes, ${language} ${width}`, async ({
        page,
      }) => {
        await start(page, width, running);
        const header = page.locator(".project-terminals .role-tab-header");
        const toggle = header.getByRole("button", { name: more, exact: true });
        const menu = header.getByRole("group", { name: more, exact: true });
        const line = menu.locator(".role-menu-line");
        // The permission reply releases its reserved space at the next opening.
        await toggle.click();
        await menuPlaced(page);
        await toggle.press("Escape");
        await expect(menu).toBeHidden();
        await toggle.click();
        const { height } = (await actionMenuLayout(menu)).panel;
        await toggle.press("Escape");
        await expect(menu).toBeHidden();

        // The button stands low, so the menu opens above it with 12 px to
        // spare over the window's margin, less than the line needs. It lies
        // over the terminal's own buttons, and under the menu.
        const top = Math.ceil(height) + 24;
        await page.addStyleTag({
          content: `.role-tab-more { position: fixed; z-index: 34; inset-block-start: ${top}px; }`,
        });
        await page.setViewportSize({ width, height: top + 80 });
        await toggle.click();
        await menuPlaced(page);
        const before = await actionMenuLayout(menu);
        expect(before.panel.y + before.panel.height).toBeLessThanOrEqual(top);
        expect(before.panel.y).toBeGreaterThan(8);

        for (let round = 0; round < 2; round++) {
          await update(page, { ...running, state: "starting" });
          await expect(line).toBeInViewport({ ratio: 1 });
          const busy = await actionMenuLayout(menu);
          expect(busy.rows).toEqual(before.rows);
          expect((await line.boundingBox())!.height).toBeGreaterThan(
            before.panel.y - 8,
          );
          expect(busy.panel.y).toBeGreaterThanOrEqual(8);
          expect(busy.panel.y + busy.panel.height).toBeCloseTo(
            before.panel.y + before.panel.height,
            1,
          );
          await update(page, running);
          await expect(line).toHaveCount(0);
          expect(await actionMenuLayout(menu)).toEqual(before);
        }
      });

      // What neither a width nor a language changes runs once.
      if (language === "ru" && width === 390)
        test(`Start after the limit's reset says what still holds it, ${language} ${width}`, async ({
          page,
        }, info) => {
          await page.clock.setFixedTime(new Date("2026-12-10T10:00:00.000Z"));
          await start(page, width, {
            ...terminal,
            restore_limit: { resets_at: "2026-12-10T09:00:00.000Z" },
            agent: { ...terminal.agent!, notes: [] },
          });
          const why = "Файл сессии недоступен.";
          await expect(
            page.locator(".role-tab-limit").getByText(why, { exact: true }),
          ).toBeVisible();
          const button = page.locator(".stopped-role").getByRole("button", {
            name: "Запустить",
            exact: true,
          });
          await expect(button).toBeDisabled();
          await expect(button).toHaveAccessibleDescription(why);
          await frame(page, info, "start-after-reset");
        });

      test(`an ended terminal's restart says why it waits, ${language} ${width}`, async ({
        page,
      }, info) => {
        const ended: Common_Terminal = {
          ...terminal,
          id: "01a254bc-f780-7006-8006-5eed00000006",
          position: 1,
          title: "Claude Code",
          title_user: "Claude Code",
          accounts: undefined,
          agent: undefined,
        };
        await start(page, width, running, [ended], ended.id);
        const bar = page.locator(".project-terminals");
        const toggle = bar.getByRole("button", { name: more, exact: true });
        const again = bar.getByRole("button", {
          name: ru ? "Запустить снова" : "Start again",
          exact: true,
        });
        await toggle.click();
        await expect(again).toBeEnabled();
        await again.click();
        await toggle.click();
        await expect(again).toBeDisabled();
        const why = ru
          ? "Дождитесь завершения операции."
          : "Wait for the current operation.";
        await expect(again).toHaveAccessibleDescription(why);
        await expect(
          page
            .locator(".terminal-standalone-menu")
            .getByText(why, { exact: true }),
        ).toBeInViewport({ ratio: 1 });
        await frame(page, info, "terminal-restart");
      });
    }
  }
});

// ADE-183: a stopped role leads with «Запустить», which resumes it when it
// can; at its account's limit the header says so, with the reset time and
// «Сменить аккаунт». The reset reads the local clock, so both are fixed.
test.describe("starting a stopped role", () => {
  test.use({ timezoneId: "UTC" });
  const now = new Date("2026-12-10T10:00:00.000Z");
  const stopped: Common_Terminal = {
    ...terminal,
    agent: {
      ...terminal.agent!,
      session: { ...terminal.agent!.session, resumable: true },
      notes: [],
    },
  };
  const second: Common_Account = {
    ...subscription,
    id: secondAccountId,
    label: "Резервная подписка",
    is_default: false,
  };
  // The role's account with its five-hour window used up until 14:00, and no
  // ceiling, so nothing in ADE holds a start on it.
  const spent: Common_Account = {
    ...subscription,
    limit_ceiling_percent: undefined,
    limits: {
      source: "claude_usage_command",
      read_at: "2026-12-10T09:58:00.000Z",
      verdict: "full",
      windows: [
        {
          name: "five_hour",
          used_percent: 100,
          resets_at: "2026-12-10T14:00:00.000Z",
          window_minutes: 300,
          reached: true,
        },
        {
          name: "seven_day",
          used_percent: 64,
          resets_at: "2026-12-14T09:00:00.000Z",
          window_minutes: 10080,
          reached: false,
        },
      ],
    },
  };
  // The same account under a 90% ceiling, which holds new starts until 14:00.
  const held: Common_Account = {
    ...spent,
    limit_ceiling_percent: 90,
    ceiling: {
      state: "at",
      percent: 100,
      window: "five_hour",
      resets_at: "2026-12-10T14:00:00.000Z",
    },
  };
  const roleRequests = (page: Page) =>
    page.evaluate(() => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown);

  for (const width of [390, 1440]) {
    test(`a stopped role leads with «Запустить», which resumes it, at ${width}px`, async ({
      page,
    }, info) => {
      await page.clock.setFixedTime(now);
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: stopped,
        epoch,
        at,
        accounts: [subscription, second],
      });
      await page.goto(
        `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      const start = page.locator(".stopped-role").getByRole("button", {
        name: "Запустить",
        exact: true,
      });
      await expect(start).toBeVisible();
      await expect(
        header.getByRole("button", { name: "Запустить", exact: true }),
      ).toHaveCount(0);
      await expect(start).toBeEnabled();
      await expect(start).toHaveClass(/\bprimary\b/);
      await expect(header.locator(".role-tab-limit")).toHaveCount(0);
      // Start resumes the session. The menu offers an explicitly new session.
      const more = header.getByRole("button", { name: "Ещё действия" });
      const menu = header.getByRole("group", { name: "Ещё действия" });
      await more.click();
      await expect(
        menu.getByRole("button", { name: "Перезапустить ту же сессию" }),
      ).toHaveCount(0);
      await expect(
        menu.getByRole("button", { name: "Перезапустить с новой сессией" }),
      ).toBeEnabled();
      await more.click();
      await expect(menu).toBeHidden();
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`role-tab-stopped-${width}.png`),
        animations: "disabled",
      });

      await start.click();
      await expect
        .poll(() => roleRequests(page))
        .toEqual([
          { role_id: roleId, expect_generation: 1, session: "resume" },
        ]);
      if (width === 390) {
        await expect(
          header.locator(".role-details > .more-menu-toggle"),
        ).toHaveAccessibleName("Об агенте, Работает");
        await expect(
          header.locator(".role-tab-lead").getByRole("button").first(),
        ).toHaveAccessibleName("Остановить");
      } else {
        await expect(header.getByRole("button").first()).toHaveAccessibleName(
          "Остановить",
        );
      }
    });

    test(`a stopped role at its account's limit says when it resets and offers «Заменить агента, модель или аккаунт…» at ${width}px`, async ({
      page,
    }, info) => {
      await page.clock.setFixedTime(now);
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: stopped,
        epoch,
        at,
        accounts: [spent, second],
      });
      await page.goto(
        `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      const line = "Лимит аккаунта «Рабочий аккаунт» исчерпан, сброс в 14:00.";
      const warning = page.locator(".stopped-role .role-tab-limit > p");
      await expect(warning).toBeVisible();
      await expect(warning).toHaveText(line);
      if (width === 390) {
        const details = header.getByRole("button", {
          name: "Об агенте",
          exact: true,
        });
        await expect(details).toBeVisible();
        await expect(
          header.getByText("Достигнут", { exact: true }),
        ).toBeHidden();
        await details.click();
        await expect(
          header.getByText("Достигнут", { exact: true }),
        ).toBeVisible();
        await details.click();
      } else {
        await expect(
          header.getByText("Достигнут", { exact: true }),
        ).toBeVisible();
      }
      // «Запустить» stays first and available, described by the fact alone:
      // with usage credits the account may still work (review 2, B1).
      const start = page.locator(".stopped-role").getByRole("button", {
        name: "Запустить",
        exact: true,
      });
      await expect(start).toBeVisible();
      await expect(
        header.getByRole("button", { name: "Запустить", exact: true }),
      ).toHaveCount(0);
      await expect(start).toBeEnabled();
      await expect(start).toHaveAccessibleDescription(
        `${line} Аккаунт может быть платным.`,
      );
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`role-tab-limit-${width}.png`),
        animations: "disabled",
      });

      // A stopped session cannot move by itself, so the account choice is
      // «Заменить агента»'s, with its account field focused (S3-H5).
      const change = page.locator(".stopped-role").getByRole("button", {
        name: "Заменить агента, модель или аккаунт…",
      });
      await change.click();
      const form = header.getByRole("form", { name: "Заменить агента" });
      const account = form.getByRole("combobox", { name: "Аккаунт" });
      await expect(account).toBeFocused();
      await expect(change).toHaveAttribute("aria-expanded", "true");
      await account.click();
      await header.getByRole("option", { name: /^Резервная подписка/ }).click();
      await expect(account).toContainText("Резервная подписка");
      // ADE-191: the shot shows the answered estimate, so it waits for
      // «Заменить». At 1440 the window grows to the panel's bottom for it,
      // since only the project's body scrolls, and gets its size back after.
      const submit = form.getByRole("button", {
        name: "Заменить",
        exact: true,
      });
      await expect(submit).toBeEnabled();
      await page.evaluate(() => document.fonts.ready);
      const size = page.viewportSize();
      try {
        for (let attempt = 0; width === 1440 && attempt < 4; attempt++) {
          const bottom = await form.evaluate((element) =>
            Math.ceil(element.getBoundingClientRect().bottom),
          );
          const height = page.viewportSize()?.height ?? 0;
          if (bottom <= height) break;
          await page.setViewportSize({ width, height: bottom + 16 });
        }
        await shot(page, {
          path: info.outputPath(`role-tab-limit-account-${width}.png`),
          animations: "disabled",
        });
      } finally {
        if (size) await page.setViewportSize(size);
      }
      // The core's estimate lets the session go on on the other account
      // (handover.md 1.3, case B), which the panel then sends.
      await expect(
        form.getByRole("radio", { name: "Продолжить эту сессию" }),
      ).toBeChecked();
      await form.getByRole("button", { name: "Заменить", exact: true }).click();
      await expect
        .poll(() => roleRequests(page))
        .toEqual([
          expect.objectContaining({
            role_id: roleId,
            expect_generation: 1,
            session: "resume",
            account_id: secondAccountId,
          }),
        ]);
    });

    // Review B1: the core schedules no wait for a start. Under a ceiling that
    // holds new starts it refuses, and the header says so before and after.
    test(`«Запустить» on an account its ceiling holds shows the core's refusal at ${width}px`, async ({
      page,
    }, info) => {
      await page.clock.setFixedTime(now);
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: stopped,
        epoch,
        at,
        accounts: [held, second],
        relaunchRefusal: {
          account_id: accountId,
          reason: "ceiling_reached",
          limit_percent: 90,
          percent: 100,
          window: "five_hour",
          resets_at: "2026-12-10T14:00:00.000Z",
        },
      });
      await page.goto(
        `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await expect(header.getByRole("status")).toHaveText(
        "Потолок 90 % достигнут, сброс в 14:00",
      );
      const line =
        "Лимит аккаунта «Рабочий аккаунт» исчерпан, сброс в 14:00. Запустить на этом аккаунте сейчас не получится: смените аккаунт.";
      await expect(
        page.locator(".stopped-role .role-tab-limit > p"),
      ).toHaveText(line);
      const start = page.locator(".stopped-role").getByRole("button", {
        name: "Запустить",
        exact: true,
      });
      await expect(start).toBeVisible();
      await expect(
        header.getByRole("button", { name: "Запустить", exact: true }),
      ).toHaveCount(0);
      await expect(start).toBeEnabled();
      await expect(start).toHaveAccessibleDescription(
        `${line} Аккаунт может быть платным.`,
      );

      await start.click();
      await expect
        .poll(() => roleRequests(page))
        .toEqual([
          { role_id: roleId, expect_generation: 1, session: "resume" },
        ]);
      // The core's reason in words, and nothing started.
      await expect(
        page.getByRole("alert").filter({
          hasText:
            "Аккаунт дошёл до потолка, заданного для подписки: новые сессии на нём не запускаются до сброса лимита",
        }),
      ).toBeVisible();
      await expect(header.locator(".role-tab-state")).toHaveAttribute(
        "data-state",
        "ended",
      );
      await expect(start).toBeVisible();
      await expect(
        header.getByRole("button", { name: "Запустить", exact: true }),
      ).toHaveCount(0);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`role-tab-limit-refused-${width}.png`),
        animations: "disabled",
      });
    });
  }

  // ADE-730: a ceiling on use that nothing can measure refuses every start, and
  // the refusal itself takes it off. One engine at the phone width: the check is
  // what the tap sends and what goes.
  test(
    "the refusal of a ceiling that nothing can check takes it off",
    { tag: "@chromium" },
    async ({ page }, info) => {
      await page.clock.setFixedTime(now);
      await page.setViewportSize({ width: 390, height: 844 });
      const agent = stopped.agent!;
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: {
          ...stopped,
          accounts: [
            {
              client: "qwen_code",
              account_id: accountId,
              resolved_by: "role",
            },
          ],
          agent: {
            ...agent,
            client: "qwen_code",
            session: { ...agent.session, client: "qwen_code" },
          },
        },
        epoch,
        at,
        accounts: [
          {
            ...subscription,
            client: "qwen_code",
            limit_ceiling_percent: 50,
            ceiling: {
              state: "unknown",
              percent: null,
              window: null,
              resets_at: null,
            },
          },
        ],
        relaunchRefusal: {
          account_id: accountId,
          reason: "ceiling_unknown",
          limit_percent: 50,
        },
      });
      await page.goto(
        `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
      );
      await page
        .locator(".stopped-role")
        .getByRole("button", { name: "Запустить", exact: true })
        .click();
      const refusal = page.getByRole("alert").filter({
        hasText:
          "На аккаунте стоит потолок 50 %, а расход Qwen Code adehq измерить не может: новые сессии не запускаются.",
      });
      const remove = refusal.getByRole("button", {
        name: "Убрать потолок",
        exact: true,
      });
      await expect(remove).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      await remove.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath("ade-730-refused-ru-390.png"),
        animations: "disabled",
      });
      await remove.click();
      await expect
        .poll(() => roleRequests(page))
        .toEqual([
          { role_id: roleId, expect_generation: 1, session: "resume" },
          { account_id: accountId, limit_ceiling_percent: null },
        ]);
      // The ceiling is gone: the refusal says so and offers no button.
      await expect(
        page
          .getByRole("alert")
          .filter({ hasText: "Потолок убран. Запустите ещё раз." }),
      ).toBeVisible();
      // The core's own words about the ceiling do not stay under it.
      await expect(
        page.getByRole("alert").getByText("its ceiling cannot be checked"),
      ).toHaveCount(0);
      await expect(refusal).toHaveCount(0);
      await expect(
        page.getByRole("button", { name: "Убрать потолок", exact: true }),
      ).toHaveCount(0);
    },
  );
});

// ADE-75: a subscription ceiling and a project share that hold a role
// (accounts.md 4.4). The reset reads the local clock, so both are fixed.
test.describe("limit gates", () => {
  test.use({ timezoneId: "UTC" });
  const now = new Date("2026-12-10T10:00:00.000Z");
  const reset = "2026-12-10T14:00:00.000Z";

  test("the stopped role shows a manual start only for an explicit false answer", async ({
    page,
  }) => {
    await page.clock.setFixedTime(now);
    const stopped: Common_Terminal = {
      ...terminal,
      survivors: "none",
      agent: {
        ...terminal.agent!,
        gate_stop: {
          gate: "vendor_limit",
          limit_percent: 100,
          percent: 100,
          window: "five_hour",
          resets_at: reset,
        },
      },
    };
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: { ...stopped, limit_goes_on: false },
      epoch,
      at,
      accounts: [subscription],
      limitAnswer: true,
    });
    await page.goto(
      `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
    );
    const header = page.getByRole("region", { name: "Агент", exact: true });
    const line = header.locator(".role-tab-gate");
    const reason = "Лимит подписки исчерпан, сброс в 14:00";
    const manual = `${reason}. adehq сам не продолжит: запустите агента после сброса.`;
    await expect(line).toHaveText(manual);

    // Restore false between the two replies so both must replace the instruction.
    for (const answer of [true, false, undefined]) {
      const reply =
        answer === undefined ? stopped : { ...stopped, limit_goes_on: answer };
      await page.evaluate((next) => {
        const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
          terminal: Common_Terminal,
        ) => void;
        update(next);
      }, reply);
      await expect(line).toHaveText(answer === false ? manual : reason);
    }
  });

  // ADE-1024: after the reset nothing starts this agent, so its tab says what is
  // known of the limit and leaves the start to the person.
  for (const language of ["ru", "en"] as const) {
    const lines = {
      ru: {
        read: "Лимит сброшен. Запустите агента сами.",
        passed: "Время сброса лимита прошло. Запустите агента сами.",
      },
      en: {
        read: "The limit has reset. Start the agent yourself.",
        passed: "The limit's reset time has passed. Start the agent yourself.",
      },
    }[language];
    test(`after the reset the tab leaves the start to the person, ${language}`, async ({
      page,
    }, info) => {
      await page.clock.setFixedTime(new Date("2026-12-10T14:05:00.000Z"));
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      const stopped: Common_Terminal = {
        ...terminal,
        survivors: "none",
        agent: {
          ...terminal.agent!,
          session: { ...terminal.agent!.session, resumable: true },
          notes: [],
          gate_stop: {
            gate: "vendor_limit",
            limit_percent: 100,
            percent: 100,
            window: "five_hour",
            resets_at: reset,
          },
        },
      };
      const passed: Common_Terminal = { ...stopped, limit_goes_on: false };
      const read: Common_Terminal = { ...passed, limit_room: true };
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: passed,
        epoch,
        at,
        accounts: [subscription],
        limitAnswer: true,
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const update = (next: Common_Terminal) =>
        page.evaluate((value) => {
          const send = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
            terminal: Common_Terminal,
          ) => void;
          send(value);
        }, next);
      // The project's overview, not shown here, has the same header.
      const line = page
        .getByRole("tabpanel", {
          name: { ru: "Терминалы", en: "Terminals" }[language],
          exact: true,
        })
        .locator(".role-tab-header .role-tab-gate");
      for (const width of [390, 1200]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        for (const [state, tab] of [
          ["passed", passed],
          ["read", read],
        ] as const) {
          await update(tab);
          await expect(line).toHaveText(lines[state]);
          await expectColumns(page);
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth),
          ).toBeLessThanOrEqual(width);
          await page.evaluate(() => document.fonts.ready);
          await shot(page, {
            path: info.outputPath(`ade-1024-${language}-${width}-${state}.png`),
            animations: "disabled",
          });
        }
      }
      // A move, a recovery or a return is still due, or the core has not said.
      for (const goesOn of [
        { limit_goes_on: true },
        { limit_goes_on: true, limit_room: true },
        {},
      ] as const) {
        await update({ ...stopped, ...goesOn });
        await expect(line).toHaveCount(0);
        await update(passed);
        await expect(line).toHaveText(lines.passed);
      }
    });
  }

  test("an account at its next limit is not called free", async ({ page }) => {
    await page.clock.setFixedTime(new Date("2026-12-10T14:05:00.000Z"));
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: {
        ...terminal,
        survivors: "none",
        limit_goes_on: false,
        agent: {
          ...terminal.agent!,
          notes: [],
          gate_stop: {
            gate: "vendor_limit",
            limit_percent: 100,
            percent: 100,
            window: "five_hour",
            resets_at: reset,
          },
        },
      },
      epoch,
      at,
      accounts: [
        {
          ...subscription,
          limits: {
            source: "claude_usage_control",
            read_at: "2026-12-10T14:04:00.000Z",
            verdict: "full",
            windows: [
              {
                name: "seven_day",
                used_percent: 100,
                resets_at: "2026-12-14T09:00:00.000Z",
                window_minutes: 10080,
                reached: true,
              },
            ],
          },
        },
      ],
      limitAnswer: true,
    });
    await page.goto(
      `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
    );
    const header = page
      .getByRole("tabpanel", { name: "Терминалы", exact: true })
      .locator(".role-tab-header");
    await expect(page.locator(".stopped-role .role-tab-limit p")).toBeVisible();
    await expect(header.getByText("Запустите агента сами")).toHaveCount(0);
  });

  const projectSettings = {
    project_id: projectId,
    auto_move: false,
    allowed: [
      { account_id: accountId, client: "claude_code", spend_cap: null },
      { account_id: secondAccountId, client: "claude_code", spend_cap: null },
    ],
    limit_share_percent: 50,
  } satisfies Common_AccountProjectSettings;
  const accounts: Common_Account[] = [
    {
      ...subscription,
      ceiling: {
        state: "at",
        percent: 95,
        window: "five_hour",
        resets_at: reset,
      },
    },
    {
      ...subscription,
      id: secondAccountId,
      label: "Резервная подписка",
      is_default: false,
      limit_ceiling_percent: 80,
      ceiling: {
        state: "under",
        percent: 40,
        window: "seven_day",
        resets_at: "2026-12-14T09:00:00.000Z",
      },
    },
  ];

  // The share of the stopped role's project, under its limit.
  const underShares: Common_AccountProjectShare[] = [
    {
      account_id: accountId,
      state: "under",
      percent: 30,
      window: "five_hour",
      resets_at: reset,
    },
  ];
  const reachedShares: Common_AccountProjectShare[] = [
    {
      account_id: accountId,
      state: "at",
      percent: 52,
      window: "five_hour",
      resets_at: reset,
    },
    {
      account_id: secondAccountId,
      state: "under",
      percent: 12,
      window: "seven_day",
      resets_at: "2026-12-14T09:00:00.000Z",
    },
  ];

  test("a role that a ceiling lets wait for its command says until when", async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "webkit", "one engine draws the long line");
    await page.clock.install({ time: Date.parse("2026-12-10T10:49:30.000Z") });
    await page.setViewportSize({ width: 390, height: 844 });
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: {
        ...terminal,
        state: "running",
        exit: null,
        survivors: "none",
        agent: { ...terminal.agent!, state: "waiting_input", notes: [] },
        gate_waits_until: "2026-12-10T10:50:00.000Z",
      },
      epoch,
      at,
      accounts,
      projectSettings,
      shares: underShares,
    });
    await page.goto(
      `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
    );
    const header = page.getByRole("region", { name: "Агент", exact: true });
    const line = header.locator(".role-tab-gate");
    await expect(line).toHaveText(
      "Потолок 90 % достигнут, сброс в 14:00. Агент ждёт свою фоновую команду, adehq остановит его не позже 10:50.",
    );
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(390);
    // The core has sent nothing new when the time is over.
    await page.clock.fastForward("01:00");
    await expect(line).toHaveText("Потолок 90 % достигнут, сброс в 14:00");
  });

  for (const width of [390, 1440]) {
    test(`a role stopped at its ceiling says why at ${width}px`, async ({
      page,
    }, info) => {
      await page.clock.setFixedTime(now);
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, coreBridge, {
        project,
        terminal,
        epoch,
        at,
        accounts,
        projectSettings,
        shares: underShares,
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await expect(header.getByRole("status")).toHaveText(
        "Потолок 90 % достигнут, сброс в 14:00",
      );
      const details = header.getByRole("button", {
        name: "Об агенте",
        exact: true,
      });
      if (width === 390) {
        await details.click();
      }
      await expect(header.getByText("Рабочий аккаунт")).toBeVisible();
      if (width === 390) {
        await details.click();
      }
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(header, {
        path: info.outputPath(`role-tab-ceiling-${width}.png`),
        animations: "disabled",
      });
    });

    test(`settings show the project's share at ${width}px`, async ({
      page,
    }, info) => {
      await page.clock.setFixedTime(now);
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, coreBridge, {
        project,
        terminal,
        epoch,
        at,
        accounts,
        projectSettings,
        shares: reachedShares,
      });
      await page.goto(`/?project=${projectId}&tab=settings`);
      const block = page.getByRole("region", { name: "Аккаунты проекта" });
      const shares = block.getByRole("definition");
      // ADE-167: the share is a select, no longer a definition of its own.
      await expect(
        block.getByRole("combobox", { name: "Предел проекта" }),
      ).toHaveText("50 %");
      await expect(
        block.getByText("Предел проекта 50 % исчерпан, сброс в 14:00"),
      ).toBeVisible();
      await expect(
        block.getByText("Занято 12 % недели из 50 %, отведённых проекту.", {
          exact: true,
        }),
      ).toBeVisible();
      await expect(shares).toHaveCount(2);
      await expect(
        block.getByText(
          /Расход проекта включает и расход этого аккаунта вне adehq/,
        ),
      ).toBeVisible();
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(block, {
        path: info.outputPath(`project-share-${width}.png`),
        animations: "disabled",
      });
    });
  }
});

test.describe("account move", () => {
  const second: Common_Account = {
    ...subscription,
    id: secondAccountId,
    label: "Резервная подписка",
    is_default: false,
  };
  const waiting = "2026-12-10T14:00:00.000Z";
  const stopped: Common_Terminal = {
    ...terminal,
    state: "running",
    exit: null,
    agent: {
      ...terminal.agent!,
      session: { ...terminal.agent!.session, resumable: true },
      state: "at_limit",
      idle_confirmed_at: at,
      limit: { kind: "usage_limit", resets_at: waiting, source: "forwarder" },
      notes: [],
    },
  };

  // ADE-567: a role restored at its limit moves without a question, so a press
  // sends nothing until the person has seen what the core says of the charge.
  const restored: Common_Terminal = {
    ...terminal,
    survivors: "none",
    restore_limit: { resets_at: waiting },
    agent: {
      ...terminal.agent!,
      session: { ...terminal.agent!.session, resumable: true },
      notes: [],
    },
  };
  const third: Common_Account = {
    ...second,
    id: "01a254bc-f780-7007-8007-5eed00000007",
    label: "Третья подписка",
  };
  const movePreview = "account.move.preview";

  for (const reply of ["out of order", "during a press", "failed"] as const) {
    test(
      `ADE-1092 move preview belongs to the selected account (${reply})`,
      {
        annotation: {
          type: "why-engines",
          description:
            "The picker and the held submit gesture must agree in both engines.",
        },
      },
      async ({ page }) => {
        const fourth = {
          ...third,
          id: "01a254bc-f780-7007-8007-5eed00000008",
          label: "Четвёртая подписка",
        };
        await page.setViewportSize({ width: 390, height: 844 });
        await addLateAnswers(page);
        if (reply === "failed") await refuseFromLoad(page, [movePreview]);
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: restored,
          epoch,
          at,
          accounts: [subscription, second, third, fourth],
        });
        await page.goto(
          `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
        );
        await page
          .locator(".role-tab-limit")
          .getByRole("button", {
            name: "Перенести сессию на другой аккаунт…",
            exact: true,
          })
          .click();
        const form = page.getByRole("form", {
          name: "Перенести на другой аккаунт",
        });
        const picker = form.getByRole("combobox", { name: "Аккаунт" });
        const warning = form.getByText(/Перенос может повлечь расходы на API/);
        const retry = form.getByRole("button", {
          name: "Повторить",
          exact: true,
        });
        const move = form.getByRole("button", {
          name: "Перенести",
          exact: true,
        });
        const pick = async (account: Common_Account) => {
          await picker.click();
          await page
            .getByRole("option", { name: account.label, exact: true })
            .click();
        };
        await expect(picker).toHaveText(second.label);
        await expect.poll(() => receivedTimes(page, movePreview)).toBe(1);
        await expect(warning).toBeVisible();
        if (reply === "failed") await expect(retry).toBeVisible();

        await holdAnswers(page, movePreview);
        await pick(third);
        await answerIsLate(page);
        await expect
          .soft(picker, "The new target is drawn before its preview replies")
          .toHaveText(third.label, { timeout: 1_000 });
        await expect
          .soft(
            warning,
            "The previous account's warning is absent from the current target",
          )
          .toHaveCount(0, { timeout: 1_000 });
        await expect.soft(retry).toHaveCount(0, { timeout: 1_000 });
        await move.scrollIntoViewIfNeeded();
        const bounds = (await move.boundingBox())!;
        const point = {
          x: bounds.x + bounds.width / 2,
          y: bounds.y + bounds.height / 2,
        };
        await page.mouse.click(point.x, point.y);
        expect(
          await sentTimes(page, "account.move"),
          "A press while the selected target is pending sends nothing",
        ).toBe(0);

        let target = third;
        if (reply === "during a press") {
          await answerWith(page, movePreview, { billing_route_verified: true });
          await page.mouse.move(point.x, point.y);
          await page.mouse.down();
          try {
            await releaseAnswers(page);
            await expect.poll(() => receivedTimes(page, movePreview)).toBe(2);
          } finally {
            await page.mouse.up();
          }
          expect(
            await sentTimes(page, "account.move"),
            "An answer arriving during the press cannot authorize it",
          ).toBe(0);
        } else if (reply === "out of order") {
          // Leave B queued while C goes through the existing bridge.
          await holdAnswers(page, "account.read_limits");
          await answerWith(page, movePreview, { billing_route_verified: true });
          target = fourth;
          await pick(target);
          await expect(picker).toHaveText(target.label);
          await expect.poll(() => receivedTimes(page, movePreview)).toBe(2);
          await answerWith(page, movePreview, {
            billing_route_verified: false,
          });
          await releaseNextAnswer(page);
          await expect.poll(() => receivedTimes(page, movePreview)).toBe(3);
        } else {
          await releaseAnswers(page);
          await expect(picker).toHaveText(third.label);
          await expect(retry).toBeVisible();
          await expect(warning).toContainText("Не удалось проверить");
          expect(await sentTimes(page, "account.move")).toBe(0);
          await refuseNoMore(page, movePreview);
          await answerWith(page, movePreview, { billing_route_verified: true });
          await retry.click();
          await expect.poll(() => receivedTimes(page, movePreview)).toBe(3);
        }

        await expect(picker).toHaveText(target.label);
        await expect(warning).toHaveCount(0);
        await expect(retry).toHaveCount(0);
        expect(await sentTimes(page, "account.move")).toBe(0);
        await move.click();
        await expect
          .poll(() =>
            page.evaluate(
              () =>
                (window as unknown as { ADE_ROLE_REQUESTS: unknown[] })
                  .ADE_ROLE_REQUESTS,
            ),
          )
          .toEqual([
            {
              terminal_id: terminalId,
              expect_generation: restored.generation,
              to_account_id: target.id,
              expect_billing_route_verified: true,
            },
          ]);
      },
    );
  }

  /** The move form of a restored role, with no charge on its first target. */
  const openRestoredMove = async (
    page: Page,
    width: number,
    accounts: Common_Account[],
  ) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await addLateAnswers(page);
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: restored,
      epoch,
      at,
      accounts,
    });
    await page.goto(
      `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
    );
    await answerWith(page, movePreview, { billing_route_verified: true });
    await page
      .locator(".role-tab-limit")
      .getByRole("button", {
        name: "Перенести сессию на другой аккаунт…",
        exact: true,
      })
      .click();
    const form = page.getByRole("form", {
      name: "Перенести на другой аккаунт",
    });
    const picker = form.getByRole("combobox", { name: "Аккаунт" });
    const warning = form.getByText(/Перенос может повлечь расходы на API/);
    await expect(picker).toHaveText(second.label);
    await expect.poll(() => sentTimes(page, movePreview)).toBeGreaterThan(0);
    await expect(warning).toHaveCount(0);
    await holdAnswers(page, movePreview);
    await answerWith(page, movePreview, { billing_route_verified: false });
    return {
      picker,
      warning,
      move: form.getByRole("button", { name: "Перенести", exact: true }),
      /** The moves the core was asked for, once one went through. */
      moves: async (target: Common_Account) => {
        await expect(
          page
            .locator(".project-terminals .role-view-terminal .stopped-role")
            .getByText(`Сессия перенесена на «${target.label}».`, {
              exact: true,
            }),
        ).toBeVisible({ timeout: 5000 });
        return page.evaluate(
          () =>
            (window as unknown as { ADE_ROLE_REQUESTS: unknown[] })
              .ADE_ROLE_REQUESTS,
        );
      },
    };
  };

  async function holdNewMoveTarget(page: Page, verified: boolean) {
    const scene = await openRestoredMove(page, 390, [
      subscription,
      second,
      third,
    ]);
    await expect.poll(() => receivedTimes(page, movePreview)).toBe(1);
    await scene.picker.click();
    await page.getByRole("option", { name: third.label, exact: true }).click();
    await answerIsLate(page);
    await answerWith(page, movePreview, { billing_route_verified: verified });
    await expect(scene.picker).toHaveText(third.label);
    await expect(scene.move).toBeDisabled();
    await expect(scene.warning).toHaveCount(0);
    const form = page.getByRole("form", {
      name: "Перенести на другой аккаунт",
    });
    const checking = form.getByText("Проверяем доступность аккаунтов…", {
      exact: true,
    });
    await expect(checking).toBeVisible();
    await scene.move.scrollIntoViewIfNeeded();
    await page.evaluate(() => document.fonts.ready);
    return {
      ...scene,
      checking,
      cancel: form.getByRole("button", { name: "Отмена", exact: true }),
    };
  }

  const moveCenter = async (button: Locator) => {
    const { x, y, width, height } = (await button.boundingBox())!;
    return { x: x + width / 2, y: y + height / 2 };
  };
  const recordMoveClick = (button: Locator) =>
    button.evaluate((element) => {
      element.addEventListener(
        "click",
        () => document.documentElement.setAttribute("data-move-click", ""),
        { once: true },
      );
    });
  const followUpMoveEngines = {
    type: "why-engines",
    description:
      "Both engines must deliver the real click and hold the layout.",
  };

  test(
    "ADE-1092 a Move press cannot accept a preview after the window loses focus",
    { annotation: followUpMoveEngines },
    async ({ page }) => {
      const { checking, move, moves, picker, warning } =
        await holdNewMoveTarget(page, true);
      await recordMoveClick(move);
      const before = await moveCenter(move);
      expect(
        await move.evaluate(
          (button, { x, y }) =>
            button.contains(document.elementFromPoint(x, y)),
          before,
        ),
      ).toBe(true);
      await page.mouse.move(before.x, before.y);
      await page.mouse.down();
      try {
        await page.evaluate(
          () =>
            new Promise<void>((resolve) => {
              window.dispatchEvent(new Event("blur"));
              setTimeout(resolve, 0);
            }),
        );
        await releaseAnswers(page);
        await expect.poll(() => receivedTimes(page, movePreview)).toBe(2);
        await expect(move).toBeEnabled();
        // Keep the release on Move even if the pending row changed its position.
        const after = await moveCenter(move);
        await page.mouse.move(after.x, after.y);
      } finally {
        await page.mouse.up();
      }
      await expect(
        page.locator("html"),
        "The release clicked Move",
      ).toHaveAttribute("data-move-click", "");
      expect(
        await sentTimes(page, "account.move"),
        "The blurred Move press sends nothing on the late verified terms",
      ).toBe(0);
      await expect(picker).toHaveText(third.label);
      await expect(checking).toHaveCount(0);
      await expect(warning).toHaveCount(0);
      await move.click();
      expect(await moves(third)).toEqual([
        {
          terminal_id: terminalId,
          expect_generation: restored.generation,
          to_account_id: third.id,
          expect_billing_route_verified: true,
        },
      ]);
    },
  );

  for (const verified of [true, false]) {
    test(
      `ADE-1092 Move and Cancel stay in place during a preview reply (${verified ? "verified" : "warning"})`,
      { annotation: followUpMoveEngines },
      async ({ page }) => {
        const { cancel, checking, move, moves, picker, warning } =
          await holdNewMoveTarget(page, verified);
        await recordMoveClick(move);
        const point = await moveCenter(move);
        await page.mouse.move(point.x, point.y);
        await page.mouse.down();
        try {
          const before = {
            move: await moveCenter(move),
            cancel: await moveCenter(cancel),
          };
          await releaseAnswers(page);
          await expect.poll(() => receivedTimes(page, movePreview)).toBe(2);
          await page.evaluate(async () => {
            for (let frame = 0; frame < 3; frame++)
              await new Promise((done) => requestAnimationFrame(done));
          });
          const after = {
            move: await moveCenter(move),
            cancel: await moveCenter(cancel),
          };
          for (const button of ["move", "cancel"] as const) {
            const { x, y } = before[button];
            const next = after[button];
            expect(
              Math.hypot(next.x - x, next.y - y),
              `${button} during the held press: (${x}, ${y}) to (${next.x}, ${next.y})`,
            ).toBeLessThan(1);
          }
          await expect(checking).toBeVisible();
          await expect(warning).toHaveCount(0);
        } finally {
          await page.mouse.up();
        }
        await expect(
          page.locator("html"),
          "The release clicked Move",
        ).toHaveAttribute("data-move-click", "");
        expect(
          await sentTimes(page, "account.move"),
          "The held Move press sends nothing",
        ).toBe(0);
        await expect(checking).toHaveCount(0);
        if (verified) await expect(warning).toHaveCount(0);
        else await expect(warning).toBeVisible();
        await expect(picker).toHaveText(third.label);
        await expect(move).toBeEnabled();
        await move.click();
        expect(await moves(third)).toEqual([
          {
            terminal_id: terminalId,
            expect_generation: restored.generation,
            to_account_id: third.id,
            ...(verified && { expect_billing_route_verified: true }),
          },
        ]);
      },
    );
  }

  for (const width of [390, 1440]) {
    test(`a move pressed as the core answers sends nothing before its billing warning is seen, ${width}px`, async ({
      page,
    }, info) => {
      const { warning, move, moves } = await openRestoredMove(page, width, [
        subscription,
        second,
      ]);
      await page.evaluate(
        (next) => {
          const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
            terminal: Common_Terminal,
          ) => void;
          update(next);
        },
        {
          ...restored,
          agent: {
            ...restored.agent!,
            session: {
              ...restored.agent!.session,
              id: "261c4dd0-8780-44ac-8e5a-8da06a4b70b6",
            },
          },
        },
      );
      await answerIsLate(page);
      await page.evaluate(() => document.fonts.ready);
      await move.scrollIntoViewIfNeeded();
      await expect(move).toBeDisabled();
      const before = await moveCenter(move);
      await page.mouse.move(before.x, before.y);
      await page.mouse.down();
      let moved: number;
      try {
        await releaseAnswers(page);
        await expect.poll(() => receivedTimes(page, movePreview)).toBe(2);
        const after = await moveCenter(move);
        moved = Math.hypot(after.x - before.x, after.y - before.y);
        await expect(warning).toHaveCount(0);
        await shot(page, {
          path: info.outputPath(`ade-567-move-pressed-ru-${width}.png`),
        });
      } finally {
        await page.mouse.up();
      }
      await expect(warning).toBeVisible();
      await shot(page, {
        path: info.outputPath(`ade-567-move-released-ru-${width}.png`),
      });
      expect(await sentTimes(page, "account.move")).toBe(0);
      expect(moved).toBeLessThan(1);

      await move.click();
      expect(await moves(second)).toEqual([
        {
          terminal_id: terminalId,
          expect_generation: 1,
          to_account_id: second.id,
        },
      ]);
    });
  }

  for (const [by, width] of [
    ["mouse", 390],
    ["keyboard", 1440],
  ] as const) {
    test(`a move pressed before the core answers about a target picked by ${by} sends nothing, ${width}px`, async ({
      page,
    }, info) => {
      const { picker, warning, move, moves } = await openRestoredMove(
        page,
        width,
        [subscription, second, third],
      );
      if (by === "mouse") {
        await picker.click();
        await page.getByRole("option", { name: third.label }).click();
        await answerIsLate(page);
        await move.scrollIntoViewIfNeeded();
        const point = await moveCenter(move);
        await page.mouse.click(point.x, point.y);
      } else {
        await picker.press("ArrowDown");
        await picker.press("ArrowDown");
        await picker.press("Enter");
        await answerIsLate(page);
        await move.press("Enter");
      }
      await shot(page, {
        path: info.outputPath(`ade-567-target-early-${by}-ru-${width}.png`),
      });
      expect(await sentTimes(page, "account.move")).toBe(0);

      await releaseAnswers(page);
      await expect(picker).toHaveText(third.label);
      await expect(warning).toBeVisible();
      await shot(page, {
        path: info.outputPath(`ade-567-target-answered-${by}-ru-${width}.png`),
      });
      expect(await sentTimes(page, "account.move")).toBe(0);
      await move.click();
      expect(await moves(third)).toEqual([
        {
          terminal_id: terminalId,
          expect_generation: 1,
          to_account_id: third.id,
        },
      ]);
    });
  }

  // ADE-665: both reads turned into "nothing", so there was nowhere to move to.
  test("a refused read of the accounts and of the billing is told, and asked again by a press", async ({
    page,
    browserName,
  }, info) => {
    test.skip(browserName !== "chromium", "one browser checks the reads");
    await page.setViewportSize({ width: 390, height: 844 });
    await addLateAnswers(page);
    await refuseFromLoad(page, ["account.list", movePreview]);
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: restored,
      epoch,
      at,
      accounts: [subscription, second],
      // So that the form stays after a press of its own button.
      moveRefusal: {
        skipped: { account_id: second.id, reason: "signed_out" },
      },
    });
    await page.goto(
      `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
    );
    const head = page.locator(".terminal-head");
    const unread = (words: string) =>
      page
        .getByRole("alert")
        .filter({ hasText: words })
        .filter({ visible: true });
    const accounts = unread("Не удалось загрузить аккаунты.");
    const again = { name: "Повторить", exact: true };
    await expect(accounts).toBeVisible();
    await head.getByRole("button", { name: "Ещё действия" }).click();
    const menu = head.getByRole("group", { name: "Ещё действия" });
    const replacement = menu.getByRole("button", {
      name: "Заменить агента, модель или аккаунт…",
    });
    await expect(replacement).toBeVisible();
    await expect(replacement).toHaveAccessibleDescription(
      "Не удалось загрузить аккаунты. Новая сессия получит контекст прежней.",
    );
    await expect(
      menu.getByRole("button", {
        name: "Перенести сессию на другой аккаунт…",
        exact: true,
      }),
    ).toHaveCount(0);
    await expect(head).not.toContainText("Нет другого аккаунта");
    await page.keyboard.press("Escape");
    await shot(page, {
      path: info.outputPath("ade-665-accounts-ru-390.png"),
      animations: "disabled",
    });

    await refuseNoMore(page, "account.list");
    await accounts.getByRole("button", again).click();
    await expect(accounts).toHaveCount(0);

    await answerWith(page, movePreview, { billing_route_verified: true });
    await page
      .locator(".role-tab-limit")
      .getByRole("button", {
        name: "Перенести сессию на другой аккаунт…",
        exact: true,
      })
      .click();
    const form = page.getByRole("form", {
      name: "Перенести на другой аккаунт",
    });
    const picker = form.getByRole("combobox", { name: "Аккаунт" });
    await expect(picker).toHaveText(second.label);
    const billing = unread("Не удалось проверить, как оплачивается");
    await expect(billing).toBeVisible();
    await shot(page, {
      path: info.outputPath("ade-665-billing-ru-390.png"),
      animations: "disabled",
    });
    // The move is still the person's to press, once the notice has stood, and
    // it does not say that the core had confirmed the billing.
    const move = form.getByRole("button", { name: "Перенести", exact: true });
    await expect(move).not.toHaveAttribute("aria-disabled");
    await move.click();
    // The refused move gives the focus back to the form.
    await expect(picker).toBeFocused();
    expect(
      await page.evaluate(
        () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
      ),
    ).toEqual([pressed]);
    await expect(billing).toBeVisible();

    await refuseNoMore(page, movePreview);
    await billing.getByRole("button", again).click();
    await expect(billing).toHaveCount(0);
    await expect(form.getByText(/расходы на API/)).toHaveCount(0);
  });

  // ADE-591: the press relies on what the form shows. Where the core no longer
  // confirms the billing, it refuses, and only a press under the warning counts.
  const billingWords = {
    ru: {
      open: "Перенести сессию на другой аккаунт…",
      more: "Ещё действия",
      menu: "Перенести сессию на другой аккаунт…",
      form: "Перенести на другой аккаунт",
      picker: "Аккаунт",
      move: "Перенести",
      confirm: "Да, перенести",
      warning: /Перенос может повлечь расходы на API/,
      refused:
        "Перенос не начат: оплата по подписке больше не подтверждается. Чтобы всё равно перенести, нажмите «Перенести» ещё раз.",
      returned:
        "Перенос отменён: перед запуском оплата по подписке перестала подтверждаться. Агент вернулся на прежний аккаунт.",
      moved: `Сессия перенесена на «${second.label}».`,
    },
    en: {
      open: "Move session to another account…",
      more: "More actions",
      menu: "Move session to another account…",
      form: "Move to another account",
      picker: "Account",
      move: "Move",
      confirm: "Yes, move",
      warning: /This move may incur API charges/,
      refused:
        "The move did not start: subscription billing is no longer verified. To move anyway, press Move again.",
      moved: `The session moved to "${second.label}".`,
    },
  } as const;
  const pressed = {
    terminal_id: terminalId,
    expect_generation: 1,
    to_account_id: second.id,
  };
  const relied = { ...pressed, expect_billing_route_verified: true };

  /** The move form, with the core's word on the billing of its target. */
  const openBillingMove = async (
    page: Page,
    language: keyof typeof billingWords,
    width: number,
    verified: boolean,
    from = restored,
  ) => {
    const words = billingWords[language];
    await page.addInitScript((locale) => {
      localStorage.setItem("ade.ui.language.v1", locale);
    }, language);
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await addLateAnswers(page);
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: from,
      epoch,
      at,
      accounts: [subscription, second, third],
      billingEnded: true,
    });
    await page.goto(
      `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
    );
    await answerWith(page, movePreview, { billing_route_verified: verified });
    if (from.state === "running") {
      const head = page.locator(".terminal-head");
      await head.getByRole("button", { name: words.more }).click();
      await head
        .getByRole("group", { name: words.more })
        .getByRole("button", { name: words.menu })
        .click();
    } else {
      await page
        .locator(".role-tab-limit")
        .getByRole("button", { name: words.open, exact: true })
        .click();
    }
    const form = page.getByRole("form", { name: words.form });
    const warning = form.getByText(words.warning);
    const picker = form.getByRole("combobox", { name: words.picker });
    await expect(picker).toHaveText(second.label);
    await expect(warning).toHaveCount(verified ? 0 : 1);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    return {
      words,
      warning,
      picker,
      move: form.getByRole("button", { name: words.move, exact: true }),
      refusal: page.getByRole("alert").filter({ hasText: words.refused }),
      // The overview, not shown here, has the same lines.
      line: (text: string) =>
        page.getByText(text, { exact: true }).filter({ visible: true }),
      asked: () =>
        page.evaluate(
          () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
        ),
    };
  };

  for (const [language, width] of [
    ["ru", 390],
    ["en", 1440],
  ] as const) {
    test(`a move whose billing changed is refused in words, and a press under the warning sends it, ${language} ${width}px`, async ({
      page,
    }, info) => {
      const { words, warning, move, refusal, line, asked } =
        await openBillingMove(page, language, width, true);
      await move.click();
      await expect(refusal).toBeInViewport();
      await expect(warning).toBeInViewport();
      await expect(move).toBeEnabled();
      expect(await asked()).toEqual([relied]);
      await shot(page, {
        path: info.outputPath(`ade-591-refused-${language}-${width}.png`),
        animations: "disabled",
      });
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);

      await move.click();
      await expect(line(words.moved)).toBeVisible({ timeout: 5000 });
      expect(await asked()).toEqual([relied, pressed]);
    });

    if (language === "ru" && width === 390)
      test(
        `a move that went back for its billing says so, ${language} ${width}px`,
        { tag: "@nightly-webkit" },
        async ({ page }, info) => {
          const { move, line } = await openBillingMove(
            page,
            language,
            width,
            false,
          );
          await answerWith(page, "account.move.get", {
            move: {
              move_id: "01a254bc-f780-7006-8006-5eed00000006",
              terminal_id: terminalId,
              role_id: restored.agent!.role_id,
              client: "claude_code",
              from_account_id: accountId,
              to_account_id: second.id,
              trigger: "manual",
              evidence: null,
              vendor_session_id: restored.agent!.session.id,
              state: "failed",
              outcome: "rolled_back",
              lost: [],
              failure: {
                code: "conflict",
                message: "the billing is no longer verified",
                retryable: true,
                admitted: true,
                details: {
                  reason: "billing_changed",
                  account_id: second.id,
                  billing_route_verified: false,
                },
              },
              created_at: at,
              updated_at: at,
            },
          });
          await move.click();
          await expect(line(billingWords.ru.returned)).toBeVisible({
            timeout: 5000,
          });
          await shot(page, {
            path: info.outputPath(`ade-591-returned-${language}-${width}.png`),
            animations: "disabled",
          });
        },
      );
  }

  test(
    "a move under the billing warning relies on nothing",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const { words, move, line, asked } = await openBillingMove(
        page,
        "ru",
        390,
        false,
      );
      await move.click();
      await expect(line(words.moved)).toBeVisible({ timeout: 5000 });
      expect(await asked()).toEqual([pressed]);
    },
  );

  // ADE-746: on a phone the window stands over the page, and the reason was read behind it.
  test(
    "a refused move says why inside its window, above the buttons",
    {
      annotation: [
        {
          type: "why-widths",
          description: "the window is placed by the width, and frames of both",
        },
        {
          type: "why-languages",
          description: "the English reason wraps to other lines on a phone",
        },
        {
          type: "why-engines",
          description:
            "The task requires the refusal inside the window in both engines.",
        },
      ],
    },
    async ({ context }, info) => {
      // Four pages, and two of them go from window to window.
      test.slow();
      const reasons = {
        ru: {
          refused: /Перенести сейчас нельзя: adehq не видит/,
          restarted:
            "Пока вопрос был открыт, агента перезапустили. Ничего не отправлено.",
          cancel: "Отмена",
        },
        en: {
          refused: /It cannot be moved now: adehq does not see/,
          restarted:
            "The agent was restarted while the question was open. Nothing was sent.",
          cancel: "Cancel",
        },
      } as const;
      for (const [language, width, mode] of [
        ["ru", 390, "team"],
        ["ru", 1440, "team"],
        ["en", 390, "team"],
        ["ru", 1440, "single"],
      ] as const) {
        const words = billingWords[language];
        const { refused, restarted, cancel } = reasons[language];
        const page = await context.newPage();
        await page.addInitScript((locale) => {
          localStorage.setItem("ade.ui.language.v1", locale);
        }, language);
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await addLateAnswers(page);
        await addCoreBridge(page, coreBridge, {
          // With one agent the palette leads to «Обзор», which has a header of its own.
          project: { ...project, agent_mode: mode },
          terminal: stopped,
          epoch,
          at,
          accounts: [subscription, second],
          moveRefusal: { reason: "continuation_pending" },
          relaunchRefusal: {
            reason: "account_changed",
            expected_account_id: accountId,
            account_id: secondAccountId,
          },
        });
        await page.goto(
          `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
        );
        const head = page.locator(".terminal-head");
        const choose = async (name: string) => {
          await head.getByRole("button", { name: words.more }).click();
          await head
            .getByRole("group", { name: words.more })
            .getByRole("button", { name })
            .click();
        };
        await choose(words.menu);
        const form = page.getByRole("form", { name: words.form });
        const move = form.getByRole("button", {
          name: words.move,
          exact: true,
        });
        const confirm = page.getByRole("button", {
          name: words.confirm,
          exact: true,
        });
        const said = page.getByRole("alert");
        const inWindow = form.getByRole("alert");

        await move.click();
        await confirm.click();
        await expect(said).toContainText(refused);
        await expect(inWindow).toContainText(refused);
        await expect(said).toHaveCount(1);
        await expect(inWindow).toBeInViewport({ ratio: 1 });
        await expect(move).toBeInViewport({ ratio: 1 });
        const [reason, button] = [
          (await inWindow.boundingBox())!,
          (await move.boundingBox())!,
        ];
        expect(reason.y + reason.height).toBeLessThanOrEqual(button.y);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await shot(page, {
          path: info.outputPath(
            `ade-746-refused-${language}-${width}${mode === "single" ? "-single" : ""}.png`,
          ),
          animations: "disabled",
        });

        const replacing = "Заменить агента, модель или аккаунт…";
        const replacement = page.getByRole("form", {
          name: "Заменить агента",
        });
        // The keys alone: a press of the mouse beside a window closes it.
        const goByKeys = async (name: string) => {
          await page.keyboard.press("Control+K");
          const palette = page.getByRole("dialog", {
            name: "Палитра команд",
          });
          await palette.getByRole("combobox").fill(name);
          await expect(
            palette.getByRole("option", {
              name,
              exact: true,
              selected: true,
            }),
          ).toBeVisible();
          await page.keyboard.press("Enter");
          await expect(palette).toBeHidden();
        };

        if (mode === "single") {
          // The window of the header on «Обзор» opens and closes, and this one keeps its refusal.
          await goByKeys(replacing);
          await replacement
            .getByRole("button", { name: cancel, exact: true })
            .click();
          await expect(replacement).toHaveCount(0);
          await page
            .getByRole("tab", { name: "Терминалы", exact: true })
            .click();
          await expect(form).toBeVisible();
          await shot(page, {
            path: info.outputPath("ade-746-returned-ru-1440.png"),
            animations: "disabled",
          });
          await expect(inWindow).toContainText(refused);
          await expect(said).toHaveCount(1);
          await page.close();
          continue;
        }

        // adehq itself sends nothing when the agent was restarted under the question.
        await move.click();
        await expect(confirm).toBeVisible();
        await page.evaluate(
          (next) => {
            const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
              terminal: Common_Terminal,
            ) => void;
            update(next);
          },
          { ...stopped, generation: 2 },
        );
        await confirm.click();
        const restart = page.getByText(restarted);
        await expect(form.getByText(restarted)).toBeVisible();
        await expect(restart).toHaveCount(1);

        // Once the window is closed the page says it.
        await form.getByRole("button", { name: cancel, exact: true }).click();
        await expect(form).toHaveCount(0);
        await expect(said).toHaveCount(1);
        await expect(said).toContainText(refused);
        await expect(restart).toBeVisible();

        if (width === 1440) {
          const replaceNow = async () => {
            await replacement
              .getByRole("radio", { name: "Остановить и применить сейчас" })
              .check();
            await replacement
              .getByRole("button", { name: "Заменить", exact: true })
              .click();
          };
          const confirmReplacement = page.getByRole("button", {
            name: "Да, заменить",
            exact: true,
          });
          // A window takes its question with it: answered in the other one, it
          // would send what no open window answers for.
          await choose(words.menu);
          await move.click();
          await expect(confirm).toBeVisible();
          await goByKeys(replacing);
          await expect(replacement).toBeVisible();
          await expect.soft(confirm).toHaveCount(0);
          await replacement
            .getByRole("button", { name: cancel, exact: true })
            .click();

          await choose(replacing);
          await replaceNow();
          await expect(confirmReplacement).toBeVisible();
          await goByKeys(words.menu);
          await expect(form).toBeVisible();
          await expect.soft(confirmReplacement).toHaveCount(0);
          await form.getByRole("button", { name: cancel, exact: true }).click();

          // A refused replacement says its own reason, and the move's stays on the page.
          await answerWith(page, "account.resolve", {
            account: subscription,
            binding: {
              client: "claude_code",
              account_id: accountId,
              resolved_by: "client_default",
            },
          });
          await choose(replacing);
          await replacement
            .getByRole("radio", { name: "Новая сессия с передачей контекста" })
            .click();
          await expect(
            replacement.getByText(`Начнётся на «${subscription.label}»`),
          ).toBeVisible();
          await replaceNow();
          await confirmReplacement.click();
          const inReplacement = replacement.getByRole("alert");
          await expect(
            inReplacement.filter({ hasText: "аккаунт сменился" }),
          ).toBeVisible();
          await shot(page, {
            path: info.outputPath("ade-746-replacement-ru-1440.png"),
            animations: "disabled",
          });
          await expect
            .soft(inReplacement.filter({ hasText: refused }))
            .toHaveCount(0);
          await expect(said.filter({ hasText: refused })).toHaveCount(1);
        }
        await page.close();
      }
    },
  );

  test("two presses at once send one request, and the next counts once the warning has stood", async ({
    page,
  }) => {
    const { words, move, refusal, line, asked } = await openBillingMove(
      page,
      "ru",
      390,
      true,
    );
    await holdAnswers(page, "account.move");
    await move.click();
    // Nothing takes a press while the core is asked.
    await expect(move).toHaveAttribute("disabled");
    // The refusal comes, and the second press comes as its warning is drawn.
    const atOnce = await move.evaluate(
      (element, warning) =>
        new Promise((done) => {
          const button = element as HTMLButtonElement;
          const form = button.form!;
          const drawn = new MutationObserver(() => {
            if (button.disabled || !form.textContent.includes(warning)) return;
            drawn.disconnect();
            button.click();
            button.focus();
            done({
              barred: button.getAttribute("aria-disabled"),
              focused: document.activeElement === button,
            });
          });
          drawn.observe(form, {
            attributes: true,
            childList: true,
            subtree: true,
          });
          (
            Reflect.get(window, "ADE_LATE_ANSWERS") as { answer: () => void }
          ).answer();
        }),
      "Перенос может повлечь расходы на API",
    );
    expect(atOnce).toEqual({ barred: "true", focused: true });
    await expect(refusal).toBeVisible();
    expect(await asked()).toEqual([relied]);

    await expect(move).not.toHaveAttribute("aria-disabled");
    await move.click();
    await expect(line(words.moved)).toBeVisible({ timeout: 5000 });
    // Had the second press counted, there would be one more.
    expect(await asked()).toEqual([relied, pressed]);
  });

  /**
   * Keeps Enter down, as its repeats come, until some have met the button free
   * to be pressed more than a second after the key went down.
   */
  const holdEnter = async (page: Page, move: Locator) => {
    await move.focus();
    await move.evaluate((button) => {
      const held = { since: 0, late: 0 };
      Object.assign(window, { ADE_HELD: held });
      window.addEventListener(
        "keydown",
        (event) => {
          if (event.key !== "Enter") return;
          if (!event.repeat) held.since = event.timeStamp;
          else if (
            event.timeStamp - held.since > 1000 &&
            button.matches(":enabled:not([aria-disabled])")
          )
            held.late += 1;
        },
        true,
      );
    });
    await page.keyboard.down("Enter");
    return async () => {
      await expect
        .poll(
          async () => {
            // Down again without an up is the browser's own repeat.
            await page.keyboard.down("Enter");
            return page.evaluate(
              () => (Reflect.get(window, "ADE_HELD") as { late: number }).late,
            );
          },
          { intervals: [30], timeout: 10_000 },
        )
        .toBeGreaterThan(5);
      await page.keyboard.up("Enter");
    };
  };

  test("a held Enter that is refused sends one request", async ({ page }) => {
    const { words, move, picker, refusal, line, asked } = await openBillingMove(
      page,
      "ru",
      390,
      true,
    );
    const untilLate = await holdEnter(page, move);
    await expect(refusal).toBeVisible();
    await untilLate();
    expect(await asked()).toEqual([relied]);
    // Nor did the repeats press what the refusal gave the focus to.
    await expect(picker).toHaveAttribute("aria-expanded", "false");

    await move.press("Enter");
    await expect(line(words.moved)).toBeVisible({ timeout: 5000 });
    expect(await asked()).toEqual([relied, pressed]);
  });

  test("a held Enter does not move under a warning that came while it was down", async ({
    page,
  }) => {
    const { warning, move, picker, asked } = await openBillingMove(
      page,
      "ru",
      390,
      true,
    );
    await holdAnswers(page, movePreview);
    await answerWith(page, movePreview, { billing_route_verified: false });
    await picker.click();
    await page.getByRole("option", { name: third.label }).click();
    await answerIsLate(page);
    const untilLate = await holdEnter(page, move);
    await releaseAnswers(page);
    await expect(warning).toBeVisible();
    await untilLate();
    await expect(move).toBeFocused();
    expect(await asked()).toEqual([]);

    await page.keyboard.press("Enter");
    await expect.poll(asked).toEqual([{ ...pressed, to_account_id: third.id }]);
  });

  // ADE-621: the question about a running agent takes the focus while the key is still down.
  /** Holds Enter on the button until the answer to its question has met the key's repeats. */
  const holdEnterThrough = async (
    page: Page,
    button: Locator,
    answer: Locator,
  ) => {
    await expect(button).toBeEnabled();
    await button.focus();
    await page.keyboard.down("Enter");
    await expect(answer).toBeFocused();
    // Down again without an up is the browser's own repeat.
    for (let repeat = 0; repeat < 5; repeat++)
      await page.keyboard.down("Enter");
    await expect(answer).toBeFocused();
    await page.keyboard.up("Enter");
  };

  test("a held Enter on the move does not answer the question about a running agent", async ({
    page,
  }) => {
    const { words, move, asked } = await openBillingMove(
      page,
      "ru",
      390,
      true,
      stopped,
    );
    await holdEnterThrough(
      page,
      move,
      page.getByRole("button", { name: words.confirm, exact: true }),
    );
    expect(await asked()).toEqual([]);

    await page.keyboard.press("Enter");
    await expect.poll(asked).toEqual([relied]);
  });

  test("a held Enter on the stop does not answer the question about a running agent", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await addLateAnswers(page);
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: {
        ...stopped,
        agent: {
          ...stopped.agent!,
          state: "running",
          idle_confirmed_at: null,
          limit: null,
        },
      },
      epoch,
      at,
      accounts: [subscription, second],
    });
    await page.goto(`/?project=${projectId}`);
    const header = page.getByRole("region", { name: "Агент", exact: true });
    await holdEnterThrough(
      page,
      header.getByRole("button", { name: "Остановить", exact: true }),
      header.getByRole("button", { name: "Да, остановить", exact: true }),
    );
    expect(await sentTimes(page, "agent.stop")).toBe(0);

    await page.keyboard.press("Enter");
    await expect.poll(() => sentTimes(page, "agent.stop")).toBe(1);
  });

  test(
    "the question about a running agent ends when another target is picked",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const { words, move, picker, asked } = await openBillingMove(
        page,
        "ru",
        390,
        true,
        stopped,
      );
      await move.click();
      const confirm = page.getByRole("button", { name: words.confirm });
      await expect(confirm).toBeVisible();
      await picker.click();
      await page.getByRole("option", { name: third.label }).click();
      await expect(picker).toHaveText(third.label);
      await expect(confirm).toHaveCount(0);
      expect(await asked()).toEqual([]);

      await move.click();
      await confirm.click();
      await expect
        .poll(asked)
        .toEqual([{ ...relied, to_account_id: third.id }]);
    },
  );

  for (const width of [390, 1440]) {
    test(
      `Replace rejects a changed payer and keeps the form at ${width}px`,
      {
        annotation: {
          type: "why-engines",
          description:
            "The phone sheet and desktop form must both preserve the chosen fields after a refusal in Chromium and WebKit.",
        },
      },
      async ({ page }, info) => {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        const running: Common_Terminal = {
          ...stopped,
          agent: {
            ...stopped.agent!,
            state: "waiting_input",
            model: "claude-sonnet-5-5",
            limit: null,
          },
        };
        await addLateAnswers(page);
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: running,
          epoch,
          at,
          accounts: [
            { ...subscription, overage: "possible" },
            { ...second, overage: "possible" },
          ],
        });
        await page.goto(`/?project=${projectId}`);
        const header = page.getByRole("region", { name: "Агент", exact: true });
        await header.getByRole("button", { name: "Ещё действия" }).click();
        await header
          .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
          .click();
        const form = header.getByRole("form", { name: "Заменить агента" });
        const model = form.getByRole("combobox", { name: "Модель" });
        await model.click();
        await form.getByRole("option", { name: /^Claude Opus 5\.5/ }).click();
        const effort = form.getByRole("combobox", { name: "Усилие" });
        await effort.click();
        await form.getByRole("option", { name: "Низкое", exact: true }).click();
        const now = form.getByRole("radio", {
          name: "Остановить и применить сейчас",
        });
        await now.check();
        await form
          .getByRole("button", { name: "Заменить", exact: true })
          .click();
        const question = header.getByRole("group", {
          name: "Прервать работу агента?",
        });
        await expect(
          question.getByText(
            `Когда лимит подписки кончится, «${subscription.label}» может тратить деньги сверх неё.`,
          ),
        ).toBeVisible();
        await expect(
          question.getByRole("button", { name: "Отмена" }),
        ).toBeFocused();
        expect(await sentTimes(page, "agent.relaunch")).toBe(0);

        await page.evaluate((next) => {
          const change = Reflect.get(window, "ADE_CHANGE_RELAUNCH_ACCOUNT") as (
            id: string,
          ) => void;
          change(next);
        }, second.id);
        await question.getByRole("button", { name: "Да, заменить" }).click();
        await expect(
          page.getByText(
            `Агент не заменён и работает как раньше: пока форма была открыта, аккаунт сменился с «${subscription.label}» на «${second.label}». Нажмите ещё раз, чтобы начать на «${second.label}».`,
          ),
        ).toBeVisible();
        await expect(question).toHaveCount(0);
        await expect(form).toBeVisible();
        await expect(model).toContainText("Claude Opus 5.5");
        await expect(effort).toHaveText("Низкое");
        await expect(now).toBeChecked();
        await expect(header.locator(".role-tab-state")).toHaveAttribute(
          "data-state",
          "waiting_input",
        );
        const requests = await page.evaluate(
          () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
        );
        expect(requests).toEqual([
          expect.objectContaining({
            role_id: roleId,
            expect_generation: 1,
            session: "resume",
            model: "claude-opus-5-5",
            effort: "low",
            wait_ms: 0,
            expect_account_id: subscription.id,
          }),
        ]);
        expect(await sentTimes(page, "agent.relaunch")).toBe(1);
        expect(await sentTimes(page, "agent.stop")).toBe(0);

        // The core publishes the new binding for the same running generation.
        const updated: Common_Terminal = {
          ...running,
          accounts: [
            {
              client: "claude_code",
              account_id: second.id,
              resolved_by: "role",
            },
          ],
        };
        await page.evaluate((next) => {
          const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
            terminal: Common_Terminal,
          ) => void;
          update(next);
        }, updated);
        await expect(
          form.getByRole("combobox", { name: "Аккаунт", exact: true }),
        ).toContainText(second.label);
        const secondCost = `Когда лимит подписки кончится, «${second.label}» может тратить деньги сверх неё.`;
        await expect(form.getByText(secondCost, { exact: true })).toBeVisible();
        if (width === 390) {
          await shot(form, {
            path: info.outputPath("replace-updated-payer-ru-390.png"),
            animations: "disabled",
          });
        }
        await form
          .getByRole("button", { name: "Заменить", exact: true })
          .click();
        await expect(
          question.getByText(secondCost, { exact: true }),
        ).toBeVisible();
        await expect(
          question.getByRole("button", { name: "Отмена" }),
        ).toBeFocused();
        expect(await sentTimes(page, "agent.relaunch")).toBe(1);
        await question.getByRole("button", { name: "Да, заменить" }).click();
        await expect(form).toHaveCount(0);
        expect(
          await page.evaluate(
            () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
          ),
        ).toEqual([
          expect.objectContaining({ expect_account_id: subscription.id }),
          expect.objectContaining({
            role_id: roleId,
            expect_generation: 1,
            session: "resume",
            model: "claude-opus-5-5",
            effort: "low",
            wait_ms: 0,
            expect_account_id: second.id,
          }),
        ]);
        expect(await sentTimes(page, "agent.relaunch")).toBe(2);
        expect(await sentTimes(page, "agent.stop")).toBe(0);
      },
    );
  }

  for (const phase of ["waiting", "stopped"] as const) {
    test(
      `Replace refuses a changed payer when ${phase}`,
      {
        annotation: {
          type: "why-engines",
          description:
            "Both engines must submit the payer shown in the replacement form.",
        },
      },
      async ({ page }) => {
        await page.setViewportSize({ width: 1440, height: 900 });
        const source: Common_Terminal = {
          ...stopped,
          state: phase === "stopped" ? "exited" : "running",
          agent: {
            ...stopped.agent!,
            state: phase === "stopped" ? "ended" : "waiting_input",
            model: "claude-sonnet-5-5",
            limit: null,
          },
        };
        await addLateAnswers(page);
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: source,
          epoch,
          at,
          accounts: [{ ...subscription, overage: "possible" }, second],
        });
        await page.goto(`/?project=${projectId}`);
        const header = page.getByRole("region", { name: "Агент", exact: true });
        await header.getByRole("button", { name: "Ещё действия" }).click();
        await header
          .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
          .click();
        const form = header.getByRole("form", { name: "Заменить агента" });
        const model = form.getByRole("combobox", { name: "Модель" });
        await model.click();
        await form.getByRole("option", { name: /^Claude Opus 5\.5/ }).click();
        const effort = form.getByRole("combobox", { name: "Усилие" });
        await effort.click();
        await form.getByRole("option", { name: "Низкое", exact: true }).click();
        const pause = form.getByRole("radio", { name: "Дождаться паузы" });
        if (phase === "waiting") await pause.check();
        await expect(form.locator(".role-launch-cost")).toContainText(
          subscription.label,
        );

        await page.evaluate((next) => {
          const change = Reflect.get(window, "ADE_CHANGE_RELAUNCH_ACCOUNT") as (
            id: string,
          ) => void;
          change(next);
        }, second.id);
        await form
          .getByRole("button", { name: "Заменить", exact: true })
          .click();
        await expect(
          page.getByText(
            phase === "stopped"
              ? `Агент не запущен: пока форма была открыта, аккаунт сменился с «${subscription.label}» на «${second.label}». Нажмите ещё раз, чтобы начать на «${second.label}».`
              : `Агент не заменён и работает как раньше: пока форма была открыта, аккаунт сменился с «${subscription.label}» на «${second.label}». Нажмите ещё раз, чтобы начать на «${second.label}».`,
          ),
          "Replace refuses the account changed before the press",
        ).toBeVisible();
        await expect(form).toBeVisible();
        await expect(model).toContainText("Claude Opus 5.5");
        await expect(effort).toHaveText("Низкое");
        if (phase === "waiting") await expect(pause).toBeChecked();
        await expect(header.locator(".role-tab-state")).toHaveAttribute(
          "data-state",
          source.agent!.state,
        );
        expect(await sentTimes(page, "agent.relaunch")).toBe(1);
        expect(await sentTimes(page, "agent.stop")).toBe(0);
        expect(
          await page.evaluate(
            () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
          ),
        ).toEqual([
          expect.objectContaining({
            expect_generation: 1,
            expect_account_id: subscription.id,
            session: "resume",
            ...(phase === "waiting" ? { wait_ms: 600_000 } : {}),
          }),
        ]);
      },
    );
  }

  test(
    "Replace ignores a press across a change of payer",
    {
      annotation: {
        type: "why-engines",
        description:
          "The held pointer must not replace the agent in either engine.",
      },
    },
    async ({ page }) => {
      await page.setViewportSize({ width: 1440, height: 900 });
      const running: Common_Terminal = {
        ...stopped,
        agent: {
          ...stopped.agent!,
          state: "waiting_input",
          model: "claude-sonnet-5-5",
          limit: null,
        },
      };
      await addLateAnswers(page);
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: running,
        epoch,
        at,
        accounts: [
          { ...subscription, overage: "possible" },
          { ...second, overage: "possible" },
        ],
      });
      await page.goto(`/?project=${projectId}`);
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await header.getByRole("button", { name: "Ещё действия" }).click();
      await header
        .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
        .click();
      const form = header.getByRole("form", { name: "Заменить агента" });
      await form.getByRole("combobox", { name: "Модель" }).click();
      await form.getByRole("option", { name: /^Claude Opus 5\.5/ }).click();
      await form.getByRole("radio", { name: "Дождаться паузы" }).check();
      const cost = form.locator(".role-launch-cost");
      await expect(cost).toContainText(subscription.label);
      const replace = form.getByRole("button", {
        name: "Заменить",
        exact: true,
      });
      await expect(replace).toBeEnabled();
      await replace.scrollIntoViewIfNeeded();
      const button = await replace.boundingBox();
      if (!button) throw new Error("Replace has no pointer target");
      await page.mouse.move(
        button.x + button.width / 2,
        button.y + button.height / 2,
      );
      await page.mouse.down();
      try {
        await page.evaluate(
          async (next) => {
            const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
              terminal: Common_Terminal,
            ) => void;
            update(next);
            for (let frame = 0; frame < 3; frame++)
              await new Promise((done) => requestAnimationFrame(done));
          },
          {
            ...running,
            accounts: [
              {
                client: "claude_code",
                account_id: second.id,
                resolved_by: "role",
              },
            ],
          } satisfies Common_Terminal,
        );
      } finally {
        await page.mouse.up();
      }
      expect(
        await sentTimes(page, "agent.relaunch"),
        "An account change during the press sends no replacement",
      ).toBe(0);
      await expect(cost).toContainText(second.label);
      await replace.click();
      await expect.poll(() => sentTimes(page, "agent.relaunch")).toBe(1);
      expect(
        await page.evaluate(
          () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
        ),
      ).toEqual([expect.objectContaining({ expect_account_id: second.id })]);
    },
  );

  test(
    "Replace ignores a press across changed charges on the same account",
    {
      annotation: {
        type: "why-engines",
        description: "Both engines must reread the charge at pointer release.",
      },
    },
    async ({ page }) => {
      await page.setViewportSize({ width: 1440, height: 900 });
      const account: Common_Account = { ...subscription, overage: "none" };
      const running: Common_Terminal = {
        ...stopped,
        agent: {
          ...stopped.agent!,
          state: "waiting_input",
          model: "claude-sonnet-5-5",
          limit: null,
        },
      };
      await addLateAnswers(page);
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: running,
        epoch,
        at,
        accounts: [account, second],
      });
      await page.goto(`/?project=${projectId}`);
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await header.getByRole("button", { name: "Ещё действия" }).click();
      await header
        .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
        .click();
      const form = header.getByRole("form", { name: "Заменить агента" });
      await form.getByRole("combobox", { name: "Модель" }).click();
      await form.getByRole("option", { name: /^Claude Opus 5\.5/ }).click();
      await form.getByRole("radio", { name: "Дождаться паузы" }).check();
      const cost = form.locator(".role-launch-cost");
      await expect(cost).toHaveCount(0);
      const replace = form.getByRole("button", {
        name: "Заменить",
        exact: true,
      });
      await expect(replace).toBeEnabled();
      await replace.scrollIntoViewIfNeeded();
      const button = await replace.boundingBox();
      if (!button) throw new Error("Replace has no pointer target");
      await page.mouse.move(
        button.x + button.width / 2,
        button.y + button.height / 2,
      );
      await page.mouse.down();
      try {
        await publishEvent(page, "account.updated", 800, {
          account: { ...account, overage: "possible" },
        });
        await page.evaluate(async () => {
          for (let frame = 0; frame < 3; frame++)
            await new Promise((done) => requestAnimationFrame(done));
        });
        await expect(cost).toHaveCount(0);
      } finally {
        await page.mouse.up();
      }
      expect(
        await sentTimes(page, "agent.relaunch"),
        "A cost change during the press sends no replacement",
      ).toBe(0);
      expect(await sentTimes(page, "agent.stop")).toBe(0);
      await expect(cost).toContainText(account.label);
      await replace.click();
      await expect.poll(() => sentTimes(page, "agent.relaunch")).toBe(1);
      expect(
        await page.evaluate(
          () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
        ),
      ).toEqual([expect.objectContaining({ expect_account_id: account.id })]);
    },
  );

  for (const width of [390, 1440]) {
    // What no width changes runs at one width.
    if (width === 390)
      test(
        `a terminal update keeps the open effort list at ${width}px`,
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          const running: Common_Terminal = {
            ...stopped,
            agent: {
              ...stopped.agent!,
              state: "running",
              effort: null,
              idle_confirmed_at: null,
              limit: null,
            },
          };
          await page.setViewportSize({
            width,
            height: width === 390 ? 844 : 900,
          });
          await addCoreBridge(page, coreBridge, {
            project,
            terminal: running,
            epoch,
            at,
            accounts: [subscription, second],
          });
          await page.goto(`/?project=${projectId}`);
          const header = page.getByRole("region", {
            name: "Агент",
            exact: true,
          });
          await header.getByRole("button", { name: "Ещё действия" }).click();
          await header
            .getByRole("button", {
              name: "Заменить агента, модель или аккаунт…",
              exact: true,
            })
            .click();
          const form = header.getByRole("form", { name: "Заменить агента" });
          const effort = form.getByRole("combobox", { name: "Усилие" });
          await expect(effort).toHaveText("По умолчанию");
          await effort.click();
          const list = form.getByRole("listbox", { name: "Усилие" });
          await expect(list).toBeVisible();
          const updated: Common_Terminal = {
            ...running,
            agent: { ...running.agent!, state: "waiting_input" },
          };
          await page.evaluate((next) => {
            const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
              terminal: Common_Terminal,
            ) => void;
            update(next);
          }, updated);
          await expect(
            header.getByText("Свободен", { exact: true }),
          ).toBeVisible();
          await expect(list).toBeVisible();
          expect(
            await page.evaluate(() =>
              (
                Reflect.get(window, "ADE_MODEL_OPTIONS_READS") as () => number
              )(),
            ),
          ).toBe(1);
          await list
            .getByRole("option", { name: "Высокое", exact: true })
            .click();
          await expect(effort).toHaveText("Высокое");
        },
      );

    if (width === 390)
      test(`replace sends the effort shown and restores focus on refusal at ${width}px`, async ({
        page,
      }) => {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: {
            ...stopped,
            agent: {
              ...stopped.agent!,
              model: "claude-opus-5-5",
              effort: "max",
            },
          },
          epoch,
          at,
          accounts: [subscription, second],
          savedEffort: "high",
          refuseRestart: true,
          modelWithoutEffort: true,
        });
        await page.goto(`/?project=${projectId}`);
        const header = page.getByRole("region", { name: "Агент", exact: true });
        const more = header.getByRole("button", { name: "Ещё действия" });
        const form = header.getByRole("form", { name: "Заменить агента" });
        // S3-H5: the session continues by default; «сейчас» asks first.
        const replaceNow = async () => {
          await form
            .getByRole("radio", { name: "Остановить и применить сейчас" })
            .check();
          await form
            .getByRole("button", { name: "Заменить", exact: true })
            .click();
          await header.getByRole("button", { name: "Да, заменить" }).click();
        };
        await more.click();
        await header
          .getByRole("button", {
            name: "Заменить агента, модель или аккаунт…",
            exact: true,
          })
          .click();
        await expect(form.getByRole("combobox", { name: "Усилие" })).toHaveText(
          "Максимальное",
        );
        await expect(
          form.getByRole("radio", { name: "Продолжить эту сессию" }),
        ).toBeChecked();
        await replaceNow();
        await expect(page.getByRole("alert")).toBeVisible();
        await expect(form).toBeVisible();
        await expect(
          form.getByRole("combobox", { name: "Программа агента" }),
        ).toBeFocused();
        expect(
          await page.evaluate(
            () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
          ),
        ).toEqual([
          {
            role_id: roleId,
            expect_generation: 1,
            session: "resume",
            expect_account_id: subscription.id,
            model: "claude-opus-5-5",
            effort: "max",
            wait_ms: 0,
          },
        ]);
        await page.keyboard.press("Escape");
        await expect(form).toHaveCount(0);
        await expect(more).toBeFocused();
        await more.click();
        await header
          .getByRole("button", {
            name: "Заменить агента, модель или аккаунт…",
            exact: true,
          })
          .click();
        await replaceNow();
        await expect(form).toHaveCount(0);
        await expect(
          header.getByText("Максимальное", { exact: true }),
        ).toBeVisible();
        await more.click();
        await header
          .getByRole("button", {
            name: "Заменить агента, модель или аккаунт…",
            exact: true,
          })
          .click();
        await form.getByRole("combobox", { name: "Модель" }).click();
        await form.getByRole("option", { name: /^Claude Sonnet 5\.5/ }).click();
        await expect(
          form.getByRole("combobox", { name: "Усилие" }),
        ).toHaveCount(0);
        await replaceNow();
        await expect(form).toHaveCount(0);
        expect(
          await page.evaluate(() =>
            (Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown[]).at(-1),
          ),
        ).toEqual({
          role_id: roleId,
          expect_generation: 2,
          session: "resume",
          expect_account_id: subscription.id,
          model: "claude-sonnet-5-5",
          effort: null,
          wait_ms: 0,
        });
      });

    test(`switching role tabs closes replace and move options at ${width}px`, async ({
      page,
    }) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: stopped,
        extraTerminal: {
          ...stopped,
          id: "01a254bc-f780-7008-8008-5eed00000008",
          title: "Другая роль",
          position: 2,
          agent: {
            ...stopped.agent!,
            role_id: "01a254bc-f780-7009-8009-5eed00000009",
          },
        },
        epoch,
        at,
        accounts: [subscription, second],
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const header = page
        .getByRole("tabpanel")
        .getByRole("region", { name: "Агент", exact: true });
      for (const [action, name] of [
        ["Заменить агента, модель или аккаунт…", "Заменить агента"],
        ["Перенести сессию на другой аккаунт…", "Перенести на другой аккаунт"],
      ]) {
        await header.getByRole("button", { name: "Ещё действия" }).click();
        await header
          .getByRole("group", { name: "Ещё действия" })
          .getByRole("button", { name: action, exact: true })
          .click();
        const form = header.getByRole("form", { name, exact: true });
        await expect(form).toBeVisible();
        // On a phone the replacement's sheet covers the tabs (ADE-478).
        const other = page.getByRole("tab", { name: /Другая роль/ });
        await (width === 390 ? other.press("Enter") : other.click());
        await expect(form).toHaveCount(0);
        await page
          .getByRole("tab", { name: new RegExp(stopped.title) })
          .click();
        await expect(form).toHaveCount(0);
        if (width !== 390) continue;

        // By touch: the cross closes the panel, then both are in reach.
        await header.getByRole("button", { name: "Ещё действия" }).click();
        await header
          .getByRole("group", { name: "Ещё действия" })
          .getByRole("button", { name: action, exact: true })
          .click();
        await form.getByRole("button", { name: "Закрыть параметры" }).click();
        await expect(form).toHaveCount(0);
        await other.click();
        await expect(other).toHaveAttribute("aria-selected", "true");
        const otherRole = page
          .getByRole("tabpanel")
          .getByRole("region", { name: "Другая роль", exact: true });
        const more = otherRole.getByRole("button", { name: "Ещё действия" });
        await more.click();
        await expect(
          otherRole.getByRole("group", { name: "Ещё действия" }),
        ).toBeVisible();
        await more.click();
        await page
          .getByRole("tab", { name: new RegExp(stopped.title) })
          .click();
      }
    });

    test(`replace and move panels can be dismissed at ${width}px`, async ({
      page,
    }) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: stopped,
        epoch,
        at,
        accounts: [subscription, second],
      });
      await page.goto(`/?project=${projectId}`);
      const header = page.getByRole("region", { name: "Агент", exact: true });
      const more = header.getByRole("button", { name: "Ещё действия" });
      const menu = header.getByRole("group", { name: "Ещё действия" });
      for (const [action, name] of [
        ["Заменить агента, модель или аккаунт…", "Заменить агента"],
        ["Перенести сессию на другой аккаунт…", "Перенести на другой аккаунт"],
      ]) {
        const form = header.getByRole("form", { name, exact: true });
        const dismiss = [
          () => form.getByRole("button", { name: "Отмена" }).click(),
          () => form.getByRole("button", { name: "Закрыть параметры" }).click(),
          () => page.keyboard.press("Escape"),
          // On a phone the replacement's sheet covers the button (ADE-478).
          () => (width === 390 ? more.press("Enter") : more.click()),
          () => form.getByRole("button", { name, exact: true }).click(),
        ];
        for (const close of dismiss) {
          await more.click();
          await menu.getByRole("button", { name: action, exact: true }).click();
          await expect(form).toBeVisible();
          await expect(form.getByRole("combobox").first()).toBeFocused();
          await close();
          await expect(form).toHaveCount(0);
          await expect(more).toBeFocused();
        }
      }

      await more.click();
      await menu
        .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
        .click();
      const restart = header.getByRole("form", {
        name: "Заменить агента",
      });
      await restart.getByRole("combobox", { name: "Модель" }).click();
      await restart
        .getByRole("listbox", { name: "Модель" })
        .getByRole("option", {
          name: "По умолчанию · Claude Opus 5.5",
          exact: true,
        })
        .click();
      await restart.getByRole("combobox", { name: "Усилие" }).click();
      await restart.getByRole("option", { name: "По умолчанию" }).click();
      await restart
        .getByRole("radio", { name: "Остановить и применить сейчас" })
        .check();
      await restart
        .getByRole("button", { name: "Заменить", exact: true })
        .click();
      await expect(restart).toBeVisible();
      await header.getByRole("button", { name: "Да, заменить" }).click();
      await expect(restart).toHaveCount(0);
      expect(
        await page.evaluate(
          () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
        ),
      ).toEqual([
        {
          role_id: roleId,
          expect_generation: 1,
          session: "resume",
          expect_account_id: subscription.id,
          model: null,
          effort: null,
          wait_ms: 0,
        },
      ]);
    });

    test(`a session at the limit prompt moves to another account at ${width}px`, async ({
      page,
    }, info) => {
      const thirdAccountId = "01a254bc-f780-7007-8007-5eed00000007";
      const third: Common_Account = {
        ...subscription,
        id: thirdAccountId,
        label: "Третья подписка",
        is_default: false,
      };
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: stopped,
        epoch,
        at,
        accounts: [subscription, second, third],
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      // ADE-73: the header shows one action; the move is under «⋯».
      const more = header.getByRole("button", { name: "Ещё действия" });
      const move = header
        .getByRole("group", { name: "Ещё действия" })
        .getByRole("button", { name: "Перенести сессию на другой аккаунт…" });
      await more.click();
      await expect(move).toBeVisible();
      // ADE-281: the item says under it that the session moves, and that
      // line describes it.
      const moveLine = move.locator("xpath=..").locator(".role-action-reason");
      await expect(moveLine).toHaveText(
        "Разговор продолжится с того же места.",
      );
      await expect(move).toHaveAccessibleDescription(
        "Разговор продолжится с того же места.",
      );
      const headerHeight = await header.evaluate(
        (element) => element.getBoundingClientRect().height,
      );
      await move.click();
      const moveDialog = header.getByRole("dialog", {
        name: "Перенести на другой аккаунт",
      });
      await expect(moveDialog).toBeVisible();
      expect(
        await header.evaluate(
          (element) => element.getBoundingClientRect().height,
        ),
      ).toBe(headerHeight);
      // ADE-96: the app's dropdown names the first target.
      const picker = moveDialog.getByRole("combobox", { name: "Аккаунт" });
      await expect(picker).toHaveText("Резервная подписка");
      await expect(
        header.getByText(/Перенос может повлечь расходы на API/),
      ).toBeVisible();
      await expect(
        header.getByRole("button", { name: "Перенести", exact: true }),
      ).toBeEnabled();
      await page.evaluate(() => document.fonts.ready);
      await shot(header, {
        path: info.outputPath(`role-tab-move-${width}.png`),
        animations: "disabled",
      });
      // The keyboard alone: Tab from «⋯» reaches the picker, the arrows
      // change the choice, Escape keeps it, Enter takes it.
      const moveForm = header.getByRole("form", {
        name: "Перенести на другой аккаунт",
      });
      await more.focus();
      await page.keyboard.press("Tab");
      await expect(
        moveForm.getByRole("button", { name: "Перенести на другой аккаунт" }),
      ).toBeFocused();
      await page.keyboard.press("Tab");
      await expect(
        moveForm.getByRole("button", { name: "Закрыть параметры" }),
      ).toBeFocused();
      await page.keyboard.press("Tab");
      await expect(picker).toBeFocused();
      await page.keyboard.press("ArrowDown");
      const list = header.getByRole("listbox", { name: "Аккаунт" });
      await expect(list).toBeVisible();
      // The current account is not offered.
      await expect(list.getByRole("option")).toHaveText([
        "Резервная подписка",
        "Третья подписка",
      ]);
      await page.keyboard.press("ArrowDown");
      const choice = list.getByRole("option", { name: "Третья подписка" });
      await expect(picker).toHaveAttribute(
        "aria-activedescendant",
        (await choice.getAttribute("id")) ?? "no option id",
      );
      await page.keyboard.press("Escape");
      await expect(list).toBeHidden();
      await expect(picker).toBeFocused();
      await expect(picker).toHaveText("Резервная подписка");
      await page.keyboard.press("ArrowDown");
      await page.keyboard.press("ArrowDown");
      await expect(picker).toHaveAttribute(
        "aria-activedescendant",
        (await choice.getAttribute("id")) ?? "no option id",
      );
      await shot(page, {
        path: info.outputPath(`role-tab-move-open-${width}.png`),
        animations: "disabled",
      });
      await page.keyboard.press("Enter");
      await expect(list).toBeHidden();
      await expect(picker).toBeFocused();
      await expect(picker).toHaveText("Третья подписка");
      // Tab reaches «Перенести», and Enter sends the move.
      await page.keyboard.press("Tab");
      const applyMove = header.getByRole("button", {
        name: "Перенести",
        exact: true,
      });
      await expect(applyMove).toBeFocused();
      await expect(applyMove).toBeEnabled();
      await page.keyboard.press("Enter");
      await expect(
        header.getByRole("button", { name: "Да, перенести" }),
      ).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(
        header.getByText("Сессия перенесена на «Третья подписка»."),
      ).toBeVisible({ timeout: 5000 });
      await expect(moveForm).toHaveCount(0);
      expect(
        await page.evaluate(
          () =>
            (window as unknown as { ADE_ROLE_REQUESTS: unknown[] })
              .ADE_ROLE_REQUESTS,
        ),
      ).toEqual([
        {
          terminal_id: terminalId,
          expect_generation: 1,
          to_account_id: thirdAccountId,
        },
      ]);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
    });
  }

  for (const width of [390, 1440]) {
    test(`a line that may be unsent is named while it holds the account's change at ${width}px`, async ({
      context,
    }, info) => {
      const why =
        "Возможно, в терминале неотправленный текст. Аккаунт сменится сам, когда вы его отправите.";
      const loss =
        "Если в терминале остался неотправленный текст, он пропадёт.";
      const resets_at = new Date(Date.now() + 3_600_000).toISOString();
      const open = async (unsent: boolean, auto_move: boolean) => {
        const page = await context.newPage();
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: {
            ...stopped,
            ...(unsent ? { unsent_line: true } : {}),
            agent: {
              ...stopped.agent!,
              limit: { ...stopped.agent!.limit!, resets_at },
            },
          },
          epoch,
          at,
          accounts: [subscription, second],
          projectSettings: {
            project_id: projectId,
            auto_move,
            allowed: [
              {
                account_id: secondAccountId,
                client: "claude_code",
                spend_cap: null,
              },
            ],
          } satisfies Common_AccountProjectSettings,
        });
        await page.goto(
          `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
        );
        const header = page.getByRole("region", { name: "Агент", exact: true });
        const form = header.getByRole("form", {
          name: "Перенести на другой аккаунт",
        });
        return { page, limit: header.locator(".role-tab-limit"), form };
      };

      const held = await open(true, true);
      await expect(held.limit).toContainText(why);
      await held.page.evaluate(() => document.fonts.ready);
      await shot(held.page, {
        path: info.outputPath(`ade-531-header-ru-${width}.png`),
        animations: "disabled",
      });
      await held.limit
        .getByRole("button", { name: "Перенести сессию на другой аккаунт…" })
        .click();
      await expect(held.form.getByText(loss)).toBeVisible();
      expect(
        await held.page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(held.page, {
        path: info.outputPath(`ade-531-move-ru-${width}.png`),
        animations: "disabled",
      });
      await expect(
        held.form.getByRole("button", { name: "Перенести", exact: true }),
      ).toBeEnabled();

      // Where no account changes by itself the header promises nothing, and
      // the form still says what the move costs.
      for (const unsent of [true, false]) {
        const other = await open(unsent, !unsent);
        await other.limit
          .getByRole("button", {
            name: "Перенести сессию на другой аккаунт…",
            exact: true,
          })
          .click();
        await expect(other.form).toBeVisible();
        await expect(other.form.getByText(loss)).toHaveCount(unsent ? 1 : 0);
        await expect(other.limit).not.toContainText(why);
      }
    });

    if (width === 390)
      test(
        `a session at its limit moves without the idle report, or shows why the core refuses at ${width}px`,
        { tag: "@nightly-webkit" },
        async ({ context }, info) => {
          const move = async (moveRefusal?: object) => {
            const page = await context.newPage();
            await page.setViewportSize({ width, height: 844 });
            await addCoreBridge(page, coreBridge, {
              project,
              // Claude Code never says at a limit that it is idle.
              terminal: {
                ...stopped,
                agent: { ...stopped.agent!, idle_confirmed_at: null },
              },
              epoch,
              at,
              accounts: [subscription, second],
              moveRefusal,
            });
            await page.goto(
              `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
            );
            const header = page.getByRole("region", {
              name: "Агент",
              exact: true,
            });
            await header.getByRole("button", { name: "Ещё действия" }).click();
            const change = header
              .getByRole("group", { name: "Ещё действия" })
              .getByRole("button", {
                name: "Перенести сессию на другой аккаунт…",
              });
            await expect(change).toHaveAccessibleDescription(
              "Разговор продолжится с того же места.",
            );
            await change.click();
            await header
              .getByRole("button", { name: "Перенести", exact: true })
              .click();
            await header.getByRole("button", { name: "Да, перенести" }).click();
            return { page, header };
          };

          const moved = await move();
          await expect(
            moved.header.getByText(
              "Сессия перенесена на «Резервная подписка».",
            ),
          ).toBeVisible({ timeout: 5000 });

          for (const [reason, said] of [
            [
              "limit_just_reached",
              "Лимит только что исчерпан. Перенести можно будет через несколько секунд.",
            ],
            [
              "continuation_pending",
              "Перенести сейчас нельзя: adehq не видит, что агент закончил ход. Откройте терминал: там видно, продолжит ли Claude Code сам после сброса лимита.",
            ],
          ] as const) {
            const { page } = await move({ reason });
            await expect(page.getByRole("alert")).toContainText(said);
            expect(
              await page.evaluate(() => document.documentElement.scrollWidth),
            ).toBeLessThanOrEqual(width);
            await page.evaluate(() => document.fonts.ready);
            await shot(page, {
              path: info.outputPath(`role-tab-move-${reason}-${width}.png`),
              animations: "disabled",
            });
          }
        },
      );

    if (width === 390)
      test(
        `a session whose file is unavailable cannot be moved at ${width}px`,
        { tag: "@nightly-webkit" },
        async ({ page }, info) => {
          await page.setViewportSize({
            width,
            height: width === 390 ? 844 : 900,
          });
          await addCoreBridge(page, coreBridge, {
            project,
            terminal: {
              ...stopped,
              agent: {
                ...stopped.agent!,
                session: { ...stopped.agent!.session, resumable: false },
              },
            },
            epoch,
            at,
            accounts: [subscription, second],
          });
          await page.goto(
            `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
          );
          const header = page.getByRole("region", {
            name: "Агент",
            exact: true,
          });
          await header.getByRole("button", { name: "Ещё действия" }).click();
          const menu = header.getByRole("group", { name: "Ещё действия" });
          const move = menu.getByRole("button", {
            name: "Заменить агента, модель или аккаунт…",
          });
          await expect(
            menu.getByRole("button", {
              name: "Перенести сессию на другой аккаунт…",
              exact: true,
            }),
          ).toHaveCount(0);
          // ADE-281: the account still changes, by the handover; the item says why.
          await expect(move).toBeEnabled();
          await expect(move).toHaveAccessibleDescription(
            "Файл сессии недоступен. Новая сессия получит контекст прежней.",
          );
          await page.evaluate(() => document.fonts.ready);
          await shot(page, {
            path: info.outputPath(`role-tab-move-no-file-${width}.png`),
            animations: "disabled",
          });
        },
      );

    if (width === 390)
      test(`a refused target shows the core's reason for it at ${width}px`, async ({
        page,
      }, info) => {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: stopped,
          epoch,
          at,
          accounts: [subscription, second],
          moveRefusal: {
            skipped: { account_id: secondAccountId, reason: "signed_out" },
          },
        });
        await page.goto(
          `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
        );
        const header = page.getByRole("region", { name: "Агент", exact: true });
        await header.getByRole("button", { name: "Ещё действия" }).click();
        await header
          .getByRole("group", { name: "Ещё действия" })
          .getByRole("button", { name: "Перенести сессию на другой аккаунт…" })
          .click();
        await header
          .getByRole("button", { name: "Перенести", exact: true })
          .click();
        await header.getByRole("button", { name: "Да, перенести" }).click();
        const refusal = page.getByRole("alert");
        await expect(refusal).toContainText(
          "В этом аккаунте не выполнен вход.",
        );
        await expect(refusal).not.toContainText(
          "Этот аккаунт сейчас не подходит для переноса",
        );
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(`role-tab-move-refused-${width}.png`),
          animations: "disabled",
        });
        const form = header.getByRole("form", {
          name: "Перенести на другой аккаунт",
        });
        await expect(
          form.getByRole("combobox", { name: "Аккаунт" }),
        ).toBeFocused();
        await page.keyboard.press("Escape");
        await expect(form).toHaveCount(0);
        await expect(
          header.getByRole("button", { name: "Ещё действия" }),
        ).toBeFocused();
      });
  }

  // ADE-95: a Qwen Code session stopped by its subscription's 402. It has no
  // wait to cancel and nothing to copy: the history is in the shared folder.
  const qwenAccount = (
    id: string,
    label: string,
    isDefault: boolean,
  ): Common_Account => ({
    ...subscription,
    id,
    client: "qwen_code",
    label,
    is_default: isDefault,
    sign_in: {
      state: "configured",
      source: "credential_present",
      method: null,
      identity: null,
      plan: null,
      expires_at: null,
      checked_at: at,
    },
  });
  const qwenStopped: Common_Terminal = {
    ...stopped,
    shell: { program: "/usr/bin/qwen", args: [] },
    accounts: [
      { client: "qwen_code", account_id: accountId, resolved_by: "role" },
    ],
    agent: {
      ...stopped.agent!,
      client: "qwen_code",
      model: "qwen3-coder-plus",
      session: {
        ...stopped.agent!.session,
        client: "qwen_code",
        id: "00000000-0000-4000-8000-000000000001",
      },
      idle_confirmed_at: null,
      limit: { kind: "usage_limit", resets_at: null, source: "session_file" },
    },
  };

  for (const width of [390, 1440]) {
    test(`a Qwen Code session stopped at its quota moves to another account at ${width}px`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: qwenStopped,
        epoch,
        at,
        accounts: [
          qwenAccount(accountId, "Рабочий Qwen", true),
          qwenAccount(secondAccountId, "Резервный Qwen", false),
        ],
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await header.getByRole("button", { name: "Ещё действия" }).click();
      const action = header
        .getByRole("group", { name: "Ещё действия" })
        .getByRole("button", { name: "Перенести сессию на другой аккаунт…" });
      // No confirmed idle and no wait to cancel: the action is open.
      await expect(action).toBeEnabled();
      await action.click();
      // ADE-96: the app's dropdown, chosen with the pointer here.
      const picker = header.getByRole("combobox", { name: "Аккаунт" });
      await expect(picker).toHaveText("Резервный Qwen");
      await page.evaluate(() => document.fonts.ready);
      await shot(header, {
        path: info.outputPath(`role-tab-move-qwen-${width}.png`),
        animations: "disabled",
      });
      await picker.click();
      const list = header.getByRole("listbox", { name: "Аккаунт" });
      await expect(list).toBeVisible();
      await expect(list.getByRole("option")).toHaveText(["Резервный Qwen"]);
      await shot(page, {
        path: info.outputPath(`role-tab-move-qwen-open-${width}.png`),
        animations: "disabled",
      });
      await list.getByRole("option", { name: "Резервный Qwen" }).click();
      await expect(list).toBeHidden();
      await expect(picker).toHaveText("Резервный Qwen");
      await header
        .getByRole("button", { name: "Перенести", exact: true })
        .click();
      await header.getByRole("button", { name: "Да, перенести" }).click();
      await expect(
        header.getByText("Сессия перенесена на «Резервный Qwen»."),
      ).toBeVisible({ timeout: 5000 });
      expect(
        await page.evaluate(
          () =>
            (window as unknown as { ADE_ROLE_REQUESTS: unknown[] })
              .ADE_ROLE_REQUESTS,
        ),
      ).toEqual([
        {
          terminal_id: terminalId,
          expect_generation: 1,
          to_account_id: secondAccountId,
        },
      ]);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
    });
  }

  // ADE-95 review N1: an account the owner already had keeps its sessions in its own
  // folder, so the core refuses it; the dialog does not offer it.
  test(
    "a Qwen Code move dialog leaves out accounts the owner already had and ones that cannot sign in",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const thirdAccountId = "c3b7b3b0-6a2d-4f4a-9d51-000000000003";
      const fourthAccountId = "c3b7b3b0-6a2d-4f4a-9d51-000000000004";
      const fifthAccountId = "c3b7b3b0-6a2d-4f4a-9d51-000000000005";
      const withSignIn = (
        id: string,
        label: string,
        state: "expired" | "signed_out",
      ): Common_Account => {
        const account = qwenAccount(id, label, false);
        return { ...account, sign_in: { ...account.sign_in, state } };
      };
      const expired = (id: string, label: string) =>
        withSignIn(id, label, "expired");
      const signedOut = (id: string, label: string) =>
        withSignIn(id, label, "signed_out");
      const adopted = (id: string, label: string): Common_Account => {
        const account = qwenAccount(id, label, false);
        return { ...account, home: { ...account.home, origin: "adopted" } };
      };
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: qwenStopped,
        epoch,
        at,
        accounts: [
          qwenAccount(accountId, "Рабочий Qwen", true),
          adopted(secondAccountId, "Старый Qwen"),
          qwenAccount(thirdAccountId, "Резервный Qwen", false),
          expired(fourthAccountId, "Вышедший Qwen"),
          signedOut(fifthAccountId, "Без входа Qwen"),
        ],
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await header.getByRole("button", { name: "Ещё действия" }).click();
      await header
        .getByRole("group", { name: "Ещё действия" })
        .getByRole("button", { name: "Перенести сессию на другой аккаунт…" })
        .click();
      await header.getByRole("combobox", { name: "Аккаунт" }).click();
      await expect(
        header.getByRole("listbox", { name: "Аккаунт" }).getByRole("option"),
      ).toHaveText(["Резервный Qwen"]);
    },
  );

  test(
    "a Qwen Code session on an account the owner already had has no move target",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      const adopted: Common_Account = {
        ...qwenAccount(accountId, "Рабочий Qwen", true),
      };
      adopted.home = { ...adopted.home, origin: "adopted" };
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: qwenStopped,
        epoch,
        at,
        accounts: [
          adopted,
          qwenAccount(secondAccountId, "Резервный Qwen", false),
        ],
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await header.getByRole("button", { name: "Ещё действия" }).click();
      const menu = header.getByRole("group", { name: "Ещё действия" });
      const action = menu.getByRole("button", {
        name: "Заменить агента, модель или аккаунт…",
      });
      await expect(
        menu.getByRole("button", {
          name: "Перенести сессию на другой аккаунт…",
          exact: true,
        }),
      ).toHaveCount(0);
      await expect(action).toBeEnabled();
      await expect(action).toHaveAccessibleDescription(
        "Эту сессию нельзя перенести: её аккаунт создан не в adehq и хранит сессии в своей папке. Новая сессия получит контекст прежней.",
      );
    },
  );

  test(
    "a Qwen Code session that has not stopped at its quota cannot be moved",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: {
          ...qwenStopped,
          agent: { ...qwenStopped.agent!, state: "waiting_input", limit: null },
        },
        epoch,
        at,
        accounts: [
          qwenAccount(accountId, "Рабочий Qwen", true),
          qwenAccount(secondAccountId, "Резервный Qwen", false),
        ],
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await header.getByRole("button", { name: "Ещё действия" }).click();
      const menu = header.getByRole("group", { name: "Ещё действия" });
      const action = menu.getByRole("button", {
        name: "Заменить агента, модель или аккаунт…",
      });
      await expect(
        menu.getByRole("button", {
          name: "Перенести сессию на другой аккаунт…",
          exact: true,
        }),
      ).toHaveCount(0);
      await expect(action).toBeEnabled();
      await expect(action).toHaveAccessibleDescription(
        "Новая сессия получит контекст прежней.",
      );
    },
  );

  test(
    "a Codex session stopped at its limit can open the move dialog",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: {
          ...qwenStopped,
          shell: { program: "/usr/bin/codex", args: [] },
          accounts: [
            { client: "codex", account_id: accountId, resolved_by: "role" },
          ],
          agent: {
            ...qwenStopped.agent!,
            client: "codex",
            session: { ...qwenStopped.agent!.session, client: "codex" },
          },
        },
        epoch,
        at,
        accounts: [
          {
            ...subscription,
            client: "codex",
            sign_in: { ...subscription.sign_in, method: "chatgpt" },
          },
          {
            ...second,
            client: "codex",
            sign_in: { ...second.sign_in, method: "chatgpt" },
          },
        ],
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await header.getByRole("button", { name: "Ещё действия" }).click();
      const action = header
        .getByRole("group", { name: "Ещё действия" })
        .getByRole("button", { name: "Перенести сессию на другой аккаунт…" });
      await expect(action).toBeEnabled();
      await action.click();
      await expect(
        header.getByRole("combobox", { name: "Аккаунт" }),
      ).toBeVisible();
    },
  );

  test(
    "one failed read of the move does not stop the line following it",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: stopped,
        epoch,
        at,
        accounts: [subscription, second],
        failedMoveReads: 1,
      });
      await page.goto(
        `/?project=${projectId}&tab=worktree&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await header.getByRole("button", { name: "Ещё действия" }).click();
      await header
        .getByRole("group", { name: "Ещё действия" })
        .getByRole("button", { name: "Перенести сессию на другой аккаунт…" })
        .click();
      await header
        .getByRole("button", { name: "Перенести", exact: true })
        .click();
      await header.getByRole("button", { name: "Да, перенести" }).click();
      // While it runs, the line says the terminal takes no input.
      await expect(header.getByText(/ввод в терминал закрыт/)).toBeVisible();
      await expect(
        header.getByText("Сессия перенесена на «Резервная подписка»."),
      ).toBeVisible({ timeout: 8000 });
      expect(
        await page.evaluate(() =>
          (
            window as unknown as { ADE_MOVE_READS: () => number }
          ).ADE_MOVE_READS(),
        ),
      ).toBe(2);
    },
  );

  // ADE-1125: the windows that save a setting at once stand over the page as the move window does.
  test(
    "ADE-1125 a refused setting says why inside its window",
    {
      tag: "@webkit",
      annotation: [
        {
          type: "why-widths",
          description: "the window is placed by the width, and frames of both",
        },
      ],
    },
    async ({ context }, info) => {
      const role: Common_AdapterRole = {
        id: roleId,
        project_id: projectId,
        key: "agent",
        title: stopped.title,
        client: "claude_code",
        model: null,
        effort: null,
        worktree_id: null,
        terminal_id: terminalId,
        session: null,
        history: [],
        state: "running",
        created_at: at,
        updated_at: at,
        removed_at: null,
        control: {
          set: "agent",
          started_by: { kind: "owner" },
          keep: null,
          launch: null,
        },
      };
      const { more } = billingWords.ru;
      for (const width of [390, 1440]) {
        const page = await context.newPage();
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        // The fixture knows neither request, so the core refuses both by their names.
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: stopped,
          roles: [role],
          epoch,
          at,
          accounts: [subscription],
          worktreeSandbox: true,
        });
        await page.goto(
          `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
        );
        const head = page.locator(".terminal-head");
        for (const [kind, name, option, op] of [
          [
            "sandbox",
            "Песочница рабочей копии",
            "Включено",
            "role.set_sandbox",
          ],
          ["language", "Язык общения с вами", "Английский", "role.set_profile"],
          [
            "permission",
            "Доступ к компьютеру",
            "Полный доступ",
            "role.set_profile",
          ],
        ] as const) {
          await head.getByRole("button", { name: more }).click();
          await head
            .getByRole("group", { name: more })
            .getByRole("button", { name })
            .click();
          const panel = page.getByRole("dialog", { name, exact: true });
          const field = panel.getByRole("combobox", { name, exact: true });
          await field.click();
          await page.getByRole("option", { name: option, exact: true }).click();
          const said = page.getByRole("alert").filter({ hasText: op });
          const inWindow = panel.getByRole("alert").filter({ hasText: op });
          await expect(inWindow).toBeInViewport({ ratio: 1 });
          await expect(said).toHaveCount(1);
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth),
          ).toBeLessThanOrEqual(width);
          await page.evaluate(() => document.fonts.ready.then(() => undefined));
          await shot(page, {
            path: info.outputPath(`ade-1125-${kind}-ru-${width}.png`),
            animations: "disabled",
          });
          // Once the window is closed the page says it.
          await field.press("Escape");
          await expect(panel).toHaveCount(0);
          await expect(said).toHaveCount(1);
          await expect(said).toBeVisible();
        }
        await page.close();
      }
    },
  );

  // ADE-1125: the replacement window takes its question, so it says that nothing was sent.
  test(
    "ADE-1125 an agent restarted under the replacement's question is said in the form",
    {
      tag: "@webkit",
      annotation: [
        {
          type: "why-widths",
          description:
            "on a phone the form is a sheet over the page, and frames of both",
        },
      ],
    },
    async ({ context }, info) => {
      const restarted =
        "Пока вопрос был открыт, агента перезапустили. Ничего не отправлено.";
      const { more } = billingWords.ru;
      for (const width of [390, 1440]) {
        const page = await context.newPage();
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: stopped,
          epoch,
          at,
          accounts: [subscription, second],
        });
        await page.goto(
          `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
        );
        const head = page.locator(".terminal-head");
        await head.getByRole("button", { name: more }).click();
        await head
          .getByRole("group", { name: more })
          .getByRole("button", {
            name: "Заменить агента, модель или аккаунт…",
          })
          .click();
        const form = page.getByRole("form", { name: "Заменить агента" });
        await form
          .getByRole("radio", { name: "Остановить и применить сейчас" })
          .check();
        await form
          .getByRole("button", { name: "Заменить", exact: true })
          .click();
        const confirm = page.getByRole("button", {
          name: "Да, заменить",
          exact: true,
        });
        await expect(confirm).toBeVisible();
        await page.evaluate(
          (next) => {
            const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
              terminal: Common_Terminal,
            ) => void;
            update(next);
          },
          { ...stopped, generation: 2 },
        );
        await confirm.click();
        await expect(form.getByText(restarted)).toBeInViewport({ ratio: 1 });
        await expect(page.getByText(restarted)).toHaveCount(1);
        expect(
          await page.evaluate(
            () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
          ),
        ).toEqual([]);
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await shot(page, {
          path: info.outputPath(`ade-1125-restarted-ru-${width}.png`),
          animations: "disabled",
        });
        // Once the form is closed the page says it.
        await form.getByRole("button", { name: "Отмена", exact: true }).click();
        await expect(form).toHaveCount(0);
        await expect(page.getByText(restarted)).toBeVisible();
        await page.close();
      }
    },
  );
});

for (const width of [390, 1024, 1200, 1440]) {
  test(`return stop and queued mail at ${width}px`, async ({ page }, info) => {
    const returned: Common_Terminal = {
      ...terminal,
      state: "running",
      exit: null,
      survivors: "none",
      return_stop_pending: true,
      unread_mail: true,
      agent: { ...terminal.agent!, state: "running" },
    };
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: returned,
      epoch,
      at,
    });
    await page.goto(
      `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
    );
    const header = page.getByRole("region", { name: "Агент", exact: true });
    await expect(header.getByText("Ожидает остановки")).toBeVisible();
    await expect(header.locator(".unread-mail-mark")).toHaveCount(0);
    if (width !== 390) {
      await expect(
        page.getByRole("navigation", { name: "Проекты" }),
      ).toBeVisible();
    }
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await page.evaluate(() => document.fonts.ready);
    await shot(page, {
      path: info.outputPath(`return-stop-unread-${width}.png`),
      animations: "disabled",
    });
    if (width === 1024) {
      await page.getByRole("button", { name: "Меню", exact: true }).click();
      const menu = page.getByRole("dialog", { name: "Меню", exact: true });
      await expect(menu).toBeVisible();
      await shot(page, {
        path: info.outputPath("return-stop-unread-1024-drawer.png"),
        animations: "disabled",
      });
      await page.keyboard.press("Escape");
      await expect(menu).toBeHidden();
    }

    const stop = header.getByRole("button", {
      name: "Остановить сейчас",
      exact: true,
    });
    if (!(await stop.isVisible())) {
      await header.getByRole("button", { name: "Ещё действия" }).click();
    }
    await stop.click();
    await expect(
      header.getByText(
        "При остановке сейчас черновик или запрос из очереди может потеряться.",
      ),
    ).toBeVisible();

    await page.goto("/?section=agents");
    await expect(
      page.locator('.agent-row[data-role="' + terminal.agent!.role_id + '"]'),
    ).toBeVisible();
    await expect(page.locator(".unread-mail-mark")).toHaveCount(0);
    await shot(page, {
      path: info.outputPath(`agents-unread-${width}.png`),
      animations: "disabled",
    });
    if (width === 1024) {
      await page.getByRole("button", { name: "Меню", exact: true }).click();
      await expect(
        page.getByRole("dialog", { name: "Меню", exact: true }),
      ).toBeVisible();
      await shot(page, {
        path: info.outputPath("agents-unread-1024-drawer.png"),
        animations: "disabled",
      });
    }
  });
}

async function expectStartLabelFits(start: Locator, name: string) {
  const label = start.locator(".role-action-label");
  await expect(label).toHaveText(name);
  await expect(label).toBeVisible();
  const fits = await label.evaluate((element) => {
    const text = document.createRange();
    text.selectNodeContents(element);
    const lines = text.getClientRects();
    const button = element.closest("button")!.getBoundingClientRect();
    return (
      lines.length === 1 &&
      lines[0]!.left >= button.left - 1 &&
      lines[0]!.right <= button.right + 1
    );
  });
  expect(fits).toBe(true);
}

for (const language of ["ru", "en"] as const) {
  test.describe(`the stopped role in ${language}`, () => {
    test.use({ timezoneId: "UTC" });

    test("keeps the role layout and transcript across running and stopped states", async ({
      page,
    }, info) => {
      const ru = language === "ru";
      await page.addInitScript((locale) => {
        localStorage.setItem("ade.ui.language.v1", locale);
      }, language);
      await addCoreBridge(page, coreBridge, {
        project,
        terminal,
        epoch,
        at,
        terminalSnapshot:
          "Earlier output\r\n\x1b[?1049h\x1b[HFull-screen output",
      });
      await page.goto(
        `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
      );
      const panel = page.locator(".project-terminals");
      const header = panel.locator(".role-tab-header");
      const menuName = ru ? "Ещё действия" : "More actions";
      const more = header.getByRole("button", { name: menuName, exact: true });
      const menu = header.getByRole("group", { name: menuName, exact: true });
      const dialogue = panel.locator(".role-view-dialogue");
      const terminalPane = panel.locator(".role-view-terminal");
      const stoppedCard = terminalPane.locator(".stopped-role");
      const startName = ru ? "Запустить" : "Start";
      const showOutput = ru ? "Показать вывод" : "Show output";
      const hideOutput = ru ? "Скрыть вывод" : "Hide output";
      const running: Common_Terminal = {
        ...terminal,
        state: "running",
        exit: null,
        survivors: "none",
        agent: {
          ...terminal.agent!,
          state: "running",
          notes: [],
          session: { ...terminal.agent!.session, resumable: true },
        },
      };
      const changeState = (next: Common_Terminal) =>
        page.evaluate((state) => {
          const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
            terminal: Common_Terminal,
          ) => void;
          update(state);
        }, next);
      const stopped = stoppedCard.getByText(
        ru ? "Агент остановлен в 04:00" : "Agent stopped at 04:00",
        { exact: true },
      );
      const output = panel.getByRole("region", {
        name: ru ? "Запись терминала" : "Terminal transcript",
      });

      for (const width of [390, 1024, 1200, 1440]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        const base = `ade-289-${language}-${width}`;
        const capture = async (state: string) => {
          await expectColumns(page);
          await shot(page, {
            path: info.outputPath(`${base}-${state}.png`),
            animations: "disabled",
          });
        };
        if (width !== 390) {
          await expect(
            page.getByRole("navigation", { name: ru ? "Проекты" : "Projects" }),
          ).toBeVisible();
        }
        await expectColumns(page);
        await changeState(running);
        const views = header.locator(".role-views");
        const terminalTab = views.getByRole("button", {
          name: ru ? "Терминал" : "Terminal",
          exact: true,
        });
        const dialogueTab = views.getByRole("button", {
          name: ru ? "Диалог" : "Dialogue",
          exact: true,
        });
        // Test the split explicitly after the earlier narrow Terminal choice.
        if (width >= 1120) await dialogueTab.click();
        await expect(stoppedCard).toHaveCount(0);
        await expect(terminalPane).toBeVisible();
        await page.evaluate(() => document.fonts.ready);
        await capture("running");
        await more.click();
        const remove = ru ? "Удалить роль" : "Remove role";
        const stop = ru ? "Остановить" : "Stop";
        const move = ru
          ? "Перенести сессию на другой аккаунт…"
          : "Move session to another account…";
        const account = ru
          ? "Заменить агента, модель или аккаунт…"
          : "Replace agent, model, or account…";
        // Neither state can move the session: the account changes by the
        // handover, and the item says so (ADE-281, review B20).
        const handover = ru
          ? "Новая сессия получит контекст прежней."
          : "The new session will receive the previous session’s context.";
        const restart = ru
          ? "Перезапустить ту же сессию"
          : "Restart the same session";
        await expect(
          header.getByRole("button", { name: stop, exact: true }),
        ).toBeEnabled();
        await expect(
          menu.getByRole("button", { name: stop, exact: true }),
        ).toHaveCount(0);
        await expect(
          menu.getByRole("button", { name: restart, exact: true }),
        ).toBeEnabled();
        await expect(
          menu.getByRole("button", { name: move, exact: true }),
        ).toHaveCount(0);
        await expect(
          menu.getByRole("button", { name: account, exact: true }),
        ).toBeEnabled();
        await expect(
          menu.getByRole("button", { name: account, exact: true }),
        ).toHaveAccessibleDescription(handover);
        await expect(menu.getByRole("button").last()).toHaveAccessibleName(
          remove,
        );
        await expect(menu.getByRole("button").last()).toHaveClass(/\bdanger\b/);
        await capture("running-menu");
        await more.click();

        // Below the split breakpoint, measure Dialogue with its view selected.
        if (width < 1120) await dialogueTab.click();
        await expect(dialogue).toBeVisible();
        const runningWidth = (await dialogue.boundingBox())!.width;

        await changeState(terminal);
        await expect(
          header.getByRole("button", { name: stop, exact: true }),
        ).toHaveCount(0);
        await expect(dialogue).toBeVisible();
        expect((await dialogue.boundingBox())!.width).toBeCloseTo(
          runningWidth,
          0,
        );
        if (width === 1024) {
          const headerStart = header.getByRole("button", {
            name: startName,
            exact: true,
          });
          await expectStartLabelFits(headerStart, startName);
        }
        if (width < 1120) await terminalTab.click();
        await expect(stopped).toBeVisible();
        // ADE-1226: keep the controls at the top as the lines below them change.
        await expect
          .poll(async () => {
            const [pane, card] = await Promise.all([
              terminalPane.boundingBox(),
              stoppedCard.boundingBox(),
            ]);
            if (!pane || !card) return Number.POSITIVE_INFINITY;
            const top = Math.abs(card.y - pane.y);
            if (width < 1120) return top;
            return Math.max(
              top,
              Math.abs(card.x + card.width / 2 - (pane.x + pane.width / 2)),
            );
          })
          .toBeLessThanOrEqual(1);
        const start = stoppedCard.getByRole("button", {
          name: startName,
          exact: true,
        });
        await expect(start).toBeEnabled();
        await expectStartLabelFits(start, startName);
        if (width === 390) {
          const box = (await start.boundingBox())!;
          expect(box.y + box.height).toBeLessThan(740);
        }
        await expect(
          stoppedCard.getByRole("button", { name: showOutput }),
        ).toBeEnabled();
        await expect(
          panel.getByRole("button", { name: startName, exact: true }),
        ).toHaveCount(1);
        await capture("stopped");

        await more.click();
        await expect(
          menu.getByRole("button", { name: stop, exact: true }),
        ).toHaveCount(0);
        await expect(
          menu.getByRole("button", { name: move, exact: true }),
        ).toHaveCount(0);
        await expect(
          menu.getByRole("button", { name: account, exact: true }),
        ).toBeEnabled();
        await expect(
          menu.getByRole("button", { name: account, exact: true }),
        ).toHaveAccessibleDescription(handover);
        await expect(
          menu.getByRole("button", { name: restart, exact: true }),
        ).toHaveCount(0);
        await expect(
          menu.getByRole("button", { name: startName, exact: true }),
        ).toHaveCount(0);
        await expect(menu.getByRole("button").last()).toHaveAccessibleName(
          remove,
        );
        await capture("stopped-menu");
        await more.click();
        await expect(output).toHaveCount(0);
        await stoppedCard.getByRole("button", { name: showOutput }).click();
        await expect(output).toContainText("Full-screen output");
        await expect(output).toContainText("Earlier output");
        await expect(panel.locator(".xterm")).toHaveCount(0);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(`ade-279-${language}-${width}-transcript.png`),
          animations: "disabled",
        });
        if (width === 1024) {
          const name = ru ? "Меню" : "Menu";
          await page.getByRole("button", { name, exact: true }).click();
          await expect(
            page.getByRole("dialog", { name, exact: true }),
          ).toBeVisible();
          await shot(page, {
            path: info.outputPath(`ade-279-${language}-1024-drawer.png`),
            animations: "disabled",
          });
          await page.keyboard.press("Escape");
        }
        await stoppedCard.getByRole("button", { name: hideOutput }).click();
      }
    });
  });
}

// ADE-585: a new session began with a message and ended before the agent's first report. The stopped
// card and the Dialogue both have the line, and one of them shows it.
for (const language of ["ru", "en"] as const) {
  test(`an unreported session is told of in one place at every width in ${language}`, async ({
    page,
  }, info) => {
    const ru = language === "ru";
    await page.addInitScript((locale) => {
      localStorage.setItem("ade.ui.language.v1", locale);
    }, language);
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: {
        ...terminal,
        survivors: "none",
        agent: { ...terminal.agent!, notes: ["ended_unreported"] },
      },
      epoch,
      at,
    });
    await page.goto(
      `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
    );
    const panel = page.locator(".project-terminals");
    const card = panel.locator(".stopped-role");
    const dialogue = panel.locator(".role-view-dialogue");
    const line = ru
      ? "Новая сессия закончилась раньше, чем агент прислал первый отчёт. Роль вернулась к прежней сессии. Агент мог поработать над сообщением, с которым его запустили. Его вывод остался в терминале, посмотрите его, прежде чем отправлять сообщение снова."
      : "The new session ended before the agent sent its first report. The role is back at its earlier session. The agent may have worked on the message it was started with. Its output is still in the terminal: read it before you send the message again.";
    const shownIn = async (place: Locator) => {
      await expect(place.getByText(line, { exact: true })).toBeVisible();
      await expect(
        panel.getByText(line, { exact: true }).filter({ visible: true }),
      ).toHaveCount(1);
      // What a screen reader finds.
      await expect(
        panel.getByRole("status").filter({ hasText: line }),
      ).toHaveCount(1);
    };
    for (const width of [390, 1024, 1200, 1440]) {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const capture = async (place: string) => {
        await expectColumns(page);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(`ade-585-${language}-${width}-${place}.png`),
          animations: "disabled",
        });
      };
      if (width >= 1120) {
        await expect(dialogue).toBeVisible();
        await shownIn(card);
        await capture("split");
        continue;
      }
      await panel
        .locator(".terminal-head .role-views")
        .getByRole("button", {
          name: ru ? "Терминал" : "Terminal",
          exact: true,
        })
        .click();
      await shownIn(card);
      await capture("card");
      await panel
        .locator(".terminal-head .role-views")
        .getByRole("button", { name: ru ? "Диалог" : "Dialogue", exact: true })
        .click();
      await shownIn(dialogue);
      await expect(dialogue.getByText(line, { exact: true })).toBeInViewport({
        ratio: 1,
      });
      await capture("dialogue");
    }
  });
}

for (const language of ["ru", "en"] as const) {
  for (const catalogState of [
    "current",
    "refreshing",
    "offline",
    "built-in",
  ] as const) {
    test.describe(`model catalogue in ${language}, ${catalogState}`, () => {
      test.use({ timezoneId: "UTC" });

      test("keeps the model menu on its field and shows catalogue status", async ({
        page,
      }, info) => {
        const ru = language === "ru";
        await page.clock.setFixedTime(new Date("2026-12-17T15:40:00.000Z"));
        await page.addInitScript((locale) => {
          localStorage.setItem("ade.ui.language.v1", locale);
        }, language);
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: {
            ...terminal,
            state: "running",
            exit: null,
            agent: { ...terminal.agent!, state: "waiting_input" },
          },
          epoch,
          at,
          accounts: [subscription],
          catalogState,
        });
        const visibleLabel = ru
          ? "Список моделей недоступен"
          : "Model list unavailable";
        for (const width of [390, 1024, 1200, 1440]) {
          await page.setViewportSize({
            width,
            height: width === 390 ? 844 : 900,
          });
          await page.goto(
            `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
          );
          if (width !== 390) {
            await expect(
              page.getByRole("navigation", {
                name: ru ? "Проекты" : "Projects",
              }),
            ).toBeVisible();
          }
          const header = page.getByRole("region", {
            name: terminal.title,
            exact: true,
          });
          await header
            .getByRole("button", { name: ru ? "Ещё действия" : "More actions" })
            .click();
          await header
            .getByRole("button", {
              name: ru
                ? "Заменить агента, модель или аккаунт…"
                : "Replace agent, model, or account…",
            })
            .click();
          const form = page.getByRole("form", {
            name: ru ? "Заменить агента" : "Replace agent",
            exact: true,
          });
          const name = ru ? "Модель" : "Model";
          const picker = form.getByRole("combobox", { name });
          if (catalogState === "built-in")
            await expect(
              form.getByText(visibleLabel, { exact: true }),
            ).toBeVisible();
          else {
            await expect(form.getByText(/Список на |List as of/)).toHaveCount(
              0,
            );
            const details = form.locator(".model-catalog-details");
            await details.locator("summary").click();
            await expect(
              details.getByText(
                ru ? "От поставщика моделей" : "From the model provider",
                { exact: true },
              ),
            ).toBeVisible();
            await details.locator("summary").click();
          }
          await expect(picker).toHaveAttribute("title", "opus");
          await picker.click();
          const list = form.getByRole("listbox", { name });
          await expect(list).toBeVisible();
          const opus = list.getByRole("option", {
            name: "Claude Opus",
            exact: true,
          });
          const concrete = list.getByRole("option", {
            name: /^Claude Opus 5\.5/,
          });
          await expect(opus).toHaveAttribute("aria-selected", "true");
          await expect(opus).toHaveAttribute("title", "opus");
          await expect(
            list.getByText(
              ru ? /всегда последняя Opus/ : /always the latest Opus/,
            ),
          ).toHaveCount(0);
          await expect(
            list.getByRole("option").filter({
              has: page.getByText(
                (ru ? "По умолчанию" : "Default") +
                  (catalogState === "built-in" ? "" : " · Claude Opus 5.5"),
                { exact: true },
              ),
            }),
          ).toBeVisible();
          await expect
            .poll(async () => {
              const field = await picker.boundingBox();
              const popup = await list.locator("xpath=..").boundingBox();
              if (!field || !popup) return Number.POSITIVE_INFINITY;
              return Math.max(
                Math.abs(field.x - popup.x),
                Math.abs(field.width - popup.width),
                Math.abs(field.y + field.height + 4 - popup.y),
              );
            })
            .toBeLessThanOrEqual(1);
          await expect(picker).toBeFocused();

          if (catalogState === "built-in") {
            await expect(opus).toHaveAttribute("aria-disabled", "true");
            await expect(concrete).toHaveCount(0);
            await expect(list.getByRole("option")).toHaveCount(3);
            await expect(
              form.getByText(
                ru
                  ? /Используйте модель по умолчанию или введите её идентификатор/
                  : /Use Default or enter a model ID/,
              ),
            ).toBeVisible();
            await expect(
              form.getByText(ru ? /Список adehq от/ : /adehq list from/),
            ).toHaveCount(0);
            await expect(
              form.getByRole("button", {
                name: ru ? "Обновить" : "Refresh",
                exact: true,
              }),
            ).toHaveCount(0);
          } else {
            await expect(opus).not.toHaveAttribute("aria-disabled", "true");
            await expect(concrete).toHaveAttribute("aria-selected", "false");
            await expect(concrete).toHaveAttribute("title", "claude-opus-5-5");
            await expect(
              list.getByRole("option", {
                name: "Claude Opus (1M)",
                exact: true,
              }),
            ).toHaveAttribute("title", "opus[1m]");
            await expect(
              list.getByRole("option", {
                name: "Claude Opus Plan",
                exact: true,
              }),
            ).toHaveAttribute("title", "opusplan");
            await expect(
              list.getByText(
                ru
                  ? "15 $ за 1 млн токенов вывода"
                  : "$15 per 1M output tokens",
                { exact: true },
              ),
            ).toBeVisible();
            await expect(
              list.getByRole("option", { name: "Unpriced model", exact: true }),
            ).toBeVisible();
          }
          if (catalogState === "refreshing") {
            await expect(
              form.getByRole("button", {
                name: ru ? "Обновляем…" : "Refreshing…",
              }),
            ).toHaveAttribute("aria-disabled", "true");
          }
          if (catalogState === "offline") {
            await expect(
              form.getByText(
                ru
                  ? "Нет связи · показываем последний список моделей"
                  : "Offline · showing the last model list",
              ),
            ).toBeVisible();
          }
          await page.evaluate(() => document.fonts.ready);
          await expectColumns(page);
          await shot(page, {
            path: info.outputPath(
              `ade-294-${language}-${width}-${catalogState}.png`,
            ),
            animations: "disabled",
          });
          if (
            width === 1440 &&
            (catalogState === "built-in" || catalogState === "current")
          ) {
            let selected = "claude-opus-5-5";
            if (catalogState === "built-in") {
              await page.keyboard.press("End");
              await page.keyboard.press("Enter");
              const manual = form.getByRole("textbox", {
                name: ru ? "Идентификатор модели" : "Model ID",
              });
              await expect(manual).toBeFocused();
              selected = "fixture-provider/custom[1m]";
              await manual.fill(selected);
            } else {
              await concrete.click();
              await expect(picker).toHaveAttribute("title", selected);
              const effort = form.getByRole("combobox", {
                name: ru ? "Усилие" : "Effort",
              });
              await effort.click();
              await expect(
                form.getByRole("option", {
                  name: ru ? "Низкое" : "Low",
                  exact: true,
                }),
              ).toBeVisible();
              await expect(
                form.getByRole("option", {
                  name: ru ? "Высокое" : "High",
                  exact: true,
                }),
              ).toHaveCount(0);
              await page.keyboard.press("Escape");
            }
            await form
              .getByRole("button", {
                name: ru ? "Заменить" : "Replace",
                exact: true,
              })
              .click();
            await expect
              .poll(() =>
                page.evaluate(
                  () => Reflect.get(window, "ADE_ROLE_REQUESTS") as unknown,
                ),
              )
              .toEqual([
                expect.objectContaining({ model: selected, effort: null }),
              ]);
          }
        }
      });
    });
  }
}

test("keeps the model menu aligned after a held press", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "en");
  });
  await addCoreBridge(page, coreBridge, {
    project,
    terminal: {
      ...terminal,
      state: "running",
      exit: null,
      agent: { ...terminal.agent!, state: "waiting_input" },
    },
    epoch,
    at,
    accounts: [subscription],
    catalogState: "configured",
  });
  await page.goto(
    `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
  );
  await page.evaluate(() => document.fonts.ready);
  const header = page.getByRole("region", {
    name: terminal.title,
    exact: true,
  });
  await header.getByRole("button", { name: "More actions" }).click();
  await header
    .getByRole("button", { name: "Replace agent, model, or account…" })
    .click();
  const form = page.getByRole("form", { name: "Replace agent", exact: true });
  const picker = form.getByRole("combobox", { name: "Model", exact: true });
  const list = form.getByRole("listbox", { name: "Model", exact: true });

  // Hold through the 160 ms button press transition before opening on release.
  await picker.click({ delay: 200 });
  await expect(list).toBeVisible();
  await form.locator(".model-catalog-details summary").click();
  await expect(
    form.getByText("From Claude Code settings", { exact: true }),
  ).toBeVisible();
  await expect(form.getByText(/List as of|adehq list from/)).toHaveCount(0);
  await expect(
    list.getByRole("option", {
      name: "Claude Opus",
      exact: true,
      selected: true,
    }),
  ).toHaveAttribute("title", "opus");
  await expect
    .poll(
      async () => {
        const field = await picker.boundingBox();
        const popup = await list.locator("xpath=..").boundingBox();
        if (!field || !popup) return Number.POSITIVE_INFINITY;
        return Math.max(
          Math.abs(field.x - popup.x),
          Math.abs(field.width - popup.width),
          Math.abs(field.y + field.height + 4 - popup.y),
        );
      },
      { message: "held-press model menu geometry" },
    )
    .toBeLessThanOrEqual(1);
  await shot(page, { path: info.outputPath("ade-301-en-1440-held-press.png") });
});

// ADE-726: both stand for their focus alone by the time of the press. One width
// and one engine: the press that takes the focus decides.
for (const field of ["effort", "refresh button"] as const)
  test(
    `a press under the ${field} of a replacement lands as it goes`,
    { tag: "@chromium" },
    async ({ page }, info) => {
      const effortless = field === "effort";
      await page.setViewportSize({ width: 1440, height: 900 });
      await addLateAnswers(page);
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: {
          ...terminal,
          agent: {
            ...terminal.agent!,
            session: { ...terminal.agent!.session, resumable: true },
            notes: [],
            ...(effortless
              ? { model: "claude-sonnet-5-5", effort: "max" }
              : {}),
          },
        },
        epoch,
        at,
        accounts: [subscription],
        ...(effortless
          ? { modelWithoutEffort: true }
          : { catalogState: "current" as const }),
      });
      await page.goto(
        `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
      );
      const header = page.getByRole("region", { name: "Агент", exact: true });
      await header.getByRole("button", { name: "Ещё действия" }).click();
      await header
        .getByRole("button", {
          name: "Заменить агента, модель или аккаунт…",
          exact: true,
        })
        .click();
      const form = header.getByRole("form", { name: "Заменить агента" });
      const fresh = form.getByRole("radio", {
        name: "Новая сессия с передачей контекста",
        exact: true,
      });
      await expect(fresh).not.toBeChecked();

      const going = effortless
        ? form.getByRole("combobox", { name: "Усилие", exact: true })
        : // While it refreshes, it goes by the other name.
          form.getByRole("button", { name: /^(Обновить|Обновляем…)$/ });
      if (effortless) {
        // The model takes no effort, and the one it was started with is let go.
        await expect(going).toHaveText("Максимальное");
        await going.click();
        await form
          .getByRole("option", { name: "По умолчанию", exact: true })
          .click();
        await expect(going).toHaveText("По умолчанию");
      } else {
        // The core could not get the list, and then finds the account signed
        // out: the second answer leaves the words as they are and only takes
        // the refresh away.
        const unread = (refreshable: boolean) => ({
          default_model: null,
          models: [],
          efforts: [],
          catalog: {
            account_id: accountId,
            account_kind: "subscription",
            source: null,
            fetched_at: null,
            stale_at: null,
            published_on: null,
            refreshable,
            status: "unavailable",
            error: refreshable ? "offline" : "auth_required",
          },
        });
        const frame = (name: string) =>
          shot(page, {
            path: info.outputPath(`ade-726-refresh-${name}-ru-1440.png`),
            animations: "disabled",
          });
        await page.evaluate(() => document.fonts.ready);
        await answerWith(page, "account.model_options_refresh", unread(true));
        await expect(going).toBeVisible();
        await form
          .getByRole("combobox", { name: "Модель", exact: true })
          .focus();
        await page.keyboard.press("Tab");
        await expect(going).toBeFocused();
        await frame("asked");
        await page.keyboard.press("Enter");
        await expect(
          form.getByText("Список моделей недоступен", { exact: true }),
        ).toBeVisible();
        await expect(going).toBeVisible();
        await frame("answered");
        await answerWith(page, "account.model_options_refresh", unread(false));
        await going.click();
        await expect(going).toHaveAttribute("aria-disabled", "true");
        await expect(going).toHaveText("Обновить");
      }
      await expect(going).toBeFocused();
      const moved = await pressInPlace(page, fresh);
      expect.soft(moved, "how far the choice went").toBeLessThan(1);
      await expect(fresh).toBeChecked();
      await expect(going).toHaveCount(0);
    },
  );

// WebKit: the focus decides, in the engine of the window on Linux and Mac. No
// width changes it.
test(
  "a model list refreshed by a key keeps the focus on its button (ADE-726)",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await addLateAnswers(page);
    await addCoreBridge(page, coreBridge, {
      project,
      terminal: {
        ...terminal,
        agent: {
          ...terminal.agent!,
          session: { ...terminal.agent!.session, resumable: true },
          notes: [],
        },
      },
      epoch,
      at,
      accounts: [subscription],
      catalogState: "current",
    });
    await page.goto(
      `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
    );
    const header = page.getByRole("region", { name: "Агент", exact: true });
    await header.getByRole("button", { name: "Ещё действия" }).click();
    await header
      .getByRole("button", {
        name: "Заменить агента, модель или аккаунт…",
        exact: true,
      })
      .click();
    const form = header.getByRole("form", { name: "Заменить агента" });
    const time = form.getByText(/^Список на /);
    // While it refreshes, it goes by the other name.
    const refresh = form.getByRole("button", {
      name: /^(Обновить|Обновляем…)$/,
    });
    await expect(refresh).toBeVisible();
    await expect(time).toHaveCount(0);

    // A new list arrived and its version is visible after opening the picker.
    await answerWith(page, "account.model_options_refresh", {
      default_model: "claude-opus-5-6",
      models: [
        {
          id: "opus",
          resolved_id: "claude-opus-5-6",
          output_micros_per_mtok: null,
          efforts: ["high"],
        },
      ],
      efforts: ["high"],
      catalog: {
        account_id: accountId,
        account_kind: "api_key",
        source: "vendor_api",
        fetched_at: "2026-12-17T15:47:00.000Z",
        stale_at: "2026-12-17T15:52:00.000Z",
        published_on: null,
        refreshable: true,
        status: "ready",
        error: null,
      },
    });
    await form.getByRole("combobox", { name: "Модель", exact: true }).focus();
    await page.keyboard.press("Tab");
    await expect(refresh).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(refresh).toHaveText("Обновить");
    await expect(refresh).toBeFocused();
    await expect(time).toHaveCount(0);
    await expect(
      form.getByRole("combobox", { name: "Модель", exact: true }),
    ).toHaveText("Claude Opus 5.6");
  },
);

for (const width of [390, 1024, 1200, 1440, 1974]) {
  test(`replacement lists align below their fields at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await addCoreBridge(page, coreBridge, {
      project,
      terminal,
      epoch,
      at,
      accounts: [subscription],
    });
    await page.goto(
      `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
    );
    const header = page.getByRole("region", { name: "Агент", exact: true });
    const body = page.locator(".project-terminals .role-view");
    await page.evaluate(() => document.fonts.ready);
    const before = await body.boundingBox();
    await header.getByRole("button", { name: "Ещё действия" }).click();
    await header
      .getByRole("button", { name: "Заменить агента, модель или аккаунт…" })
      .click();
    const popover = header.getByRole("dialog", { name: "Заменить агента" });
    await expect(popover).toBeVisible();
    expect(await body.boundingBox()).toEqual(before);

    for (const name of ["Программа агента", "Аккаунт", "Модель", "Усилие"]) {
      const field = popover.getByRole("combobox", { name, exact: true });
      const list = popover.getByRole("listbox", { name, exact: true });
      await field.click();
      await expect(list).toBeVisible();
      await expect
        .poll(async () => {
          const input = (await field.boundingBox())!;
          const popup = (await (
            name === "Модель" ? list.locator("xpath=..") : list
          ).boundingBox())!;
          return Math.max(
            Math.abs(popup.x - input.x),
            Math.abs(popup.width - input.width),
            Math.abs(popup.y - (input.y + input.height + 4)),
          );
        })
        .toBeLessThanOrEqual(1);
      await expect(
        list.getByRole("option", { selected: true }),
      ).toBeInViewport();
      if (name === "Модель")
        await shot(page, {
          path: info.outputPath(`ade-289-ru-${width}-replacement-model.png`),
          animations: "disabled",
        });
      await page.keyboard.press("Escape");
      await expect(list).toBeHidden();
      await expect(field).toBeFocused();
    }
    await page.keyboard.press("Escape");
    await expect(popover).toHaveCount(0);
    await expect(
      header.getByRole("button", { name: "Ещё действия" }),
    ).toBeFocused();
  });
}

for (const language of ["ru", "en"] as const) {
  for (const available of [false, true]) {
    test(`worktree sandbox start option and role mark in ${language} with capability ${available}`, async ({
      page,
    }, info) => {
      const ru = language === "ru";
      const heading = ru ? "Добавить роль" : "Add role";
      const field = ru ? "Песочница рабочей копии" : "Worktree sandbox";
      const mark = ru ? "В песочнице" : "Sandboxed";
      const active: Common_Terminal = {
        ...terminal,
        state: "running",
        exit: null,
        agent: { ...terminal.agent!, state: "running", sandbox: "worktree" },
      };
      await page.addInitScript((locale) => {
        localStorage.setItem("ade.ui.language.v1", locale);
      }, language);
      await page.setViewportSize({ width: 390, height: 844 });
      await addCoreBridge(page, coreBridge, {
        project: { ...project, agent_mode: "team" },
        terminal: active,
        epoch,
        at,
        worktreeSandbox: available,
      });
      await page.goto(`/?project=${projectId}&tab=agents`);
      await expect(
        page.locator(".agent-row .worktree-sandbox-mark"),
      ).toHaveText(mark);
      if (available) {
        // ADE-422: frames of the mark in the roster, back at 390 after them.
        for (const width of [1024, 1200, 1440, 390]) {
          await page.setViewportSize({
            width,
            height: width === 390 ? 844 : 900,
          });
          // WebKit's picture does not wait for the frame in which the bar measures itself.
          await page.evaluate(
            () =>
              new Promise<void>((done) =>
                requestAnimationFrame(() =>
                  requestAnimationFrame(() => done()),
                ),
              ),
          );
          await page.evaluate(() => document.fonts.ready);
          await shot(page, {
            path: info.outputPath(
              `ade-422-roster-mark-${language}-${width}.png`,
            ),
            animations: "disabled",
          });
        }
      }
      await page.getByRole("button", { name: heading, exact: true }).click();
      const sandbox = page.getByRole("combobox", { name: field });
      await expect(sandbox).toHaveText(ru ? "Выключено" : "Off");
      const on = page.getByRole("option", {
        name: ru ? "Включено" : "On",
        exact: true,
      });
      await sandbox.click();
      if (available) {
        await expect(on).toBeEnabled();
        await on.click();
        await expect(
          page.getByRole("button", {
            name: ru ? "Запустить" : "Start",
            exact: true,
          }),
        ).toBeDisabled();
      } else {
        await expect(on).toBeDisabled();
        await sandbox.press("Escape");
        await sandbox.blur();
        await expect(sandbox).toHaveAccessibleDescription(
          ru
            ? "Запуск в песочнице рабочей копии пока недоступен на Linux."
            : "The worktree sandbox launcher is not available on Linux yet.",
        );
      }
      for (const width of [390, 1024, 1200, 1440]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        if (width > 390)
          await expect(page.locator(".shell > .rail")).toBeVisible();
        await sandbox.scrollIntoViewIfNeeded();
        await expect(sandbox).toBeInViewport();
        if (available) {
          await expect(sandbox).toHaveText(ru ? "Включено" : "On");
          await sandbox.click();
          await expect(on).toBeEnabled();
          await sandbox.press("Escape");
          await expect(sandbox).toHaveAttribute("aria-expanded", "false");
          await sandbox.blur();
        }
        await page.evaluate(() => document.fonts.ready);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await expectColumns(page);
        await shot(page, {
          path: info.outputPath(
            `ade-324-start-${language}-${width}-${available ? "available" : "unavailable"}.png`,
          ),
          animations: "disabled",
        });
      }
      if (available) {
        await page.goto(
          `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
        );
        await expect(
          page.locator(".role-tab-header .worktree-sandbox-mark"),
        ).toHaveText(mark);
        for (const width of [390, 1024, 1200, 1440]) {
          await page.setViewportSize({
            width,
            height: width === 390 ? 844 : 900,
          });
          if (width > 390)
            await expect(page.locator(".shell > .rail")).toBeVisible();
          const sandboxMark = page.locator(
            ".role-tab-header .worktree-sandbox-mark",
          );
          const detailsToggle = page.locator(
            ".role-tab-header .role-details > .more-menu-toggle",
          );
          if (width === 390) {
            await expect(detailsToggle).toBeVisible();
            await expect(detailsToggle).toHaveAccessibleName(
              ru ? "Об агенте, Работает" : "About the agent, Running",
            );
            await expect(sandboxMark).toBeHidden();
            await detailsToggle.click();
          }
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth),
          ).toBeLessThanOrEqual(width);
          await expect(sandboxMark).toHaveText(mark);
          await expect(sandboxMark).toBeInViewport();
          await expectColumns(page);
          await shot(page, {
            path: info.outputPath(`ade-324-mark-${language}-${width}.png`),
            animations: "disabled",
          });
          if (width === 390) {
            await detailsToggle.click();
            await expect(sandboxMark).toBeHidden();
          }
        }
      }
    });
  }
}

for (const language of ["ru", "en"] as const) {
  for (const catalogState of ["documented", "organization"] as const) {
    test(`says where the names come from, ${catalogState}, in ${language}`, async ({
      page,
    }, info) => {
      const ru = language === "ru";
      const named = catalogState === "documented";
      const sentence = named
        ? ru
          ? "Названия из описания Claude Code: каждое означает новейшую модель"
          : "Names from Claude Code's documentation: each stands for the newest model"
        : ru
          ? "Модели этого аккаунта задаёт организация"
          : "The organization sets the models for this account";
      await page.addInitScript((locale) => {
        localStorage.setItem("ade.ui.language.v1", locale);
      }, language);
      await addCoreBridge(page, coreBridge, {
        project,
        terminal: {
          ...terminal,
          state: "running",
          exit: null,
          agent: { ...terminal.agent!, state: "waiting_input" },
        },
        epoch,
        at,
        accounts: [subscription],
        catalogState,
      });
      for (const [width, height] of [
        [1440, 900],
        [800, 600],
        [390, 844],
      ] as const) {
        await page.setViewportSize({ width, height });
        await page.goto(
          `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
        );
        const header = page.getByRole("region", {
          name: terminal.title,
          exact: true,
        });
        await header
          .getByRole("button", { name: ru ? "Ещё действия" : "More actions" })
          .click();
        await header
          .getByRole("button", {
            name: ru
              ? "Заменить агента, модель или аккаунт…"
              : "Replace agent, model, or account…",
          })
          .click();
        const form = page.getByRole("form", {
          name: ru ? "Заменить агента" : "Replace agent",
          exact: true,
        });
        const footer = form.locator(".model-catalog-footer");
        if (named)
          await footer.locator(".model-catalog-details summary").click();
        await expect(footer.getByText(sentence, { exact: true })).toBeVisible();
        if (named)
          await footer.locator(".model-catalog-details summary").click();
        // The core calls these names stale; the person is not told that they are old.
        await expect(footer).not.toContainText(
          ru
            ? /устар|Нет связи|Список моделей недоступен|Используйте модель/i
            : /out of date|stale|Offline|unavailable|Use Default/i,
        );
        await expect(
          footer.getByRole("button", {
            name: ru ? "Обновить" : "Refresh",
            exact: true,
          }),
        ).toHaveCount(named ? 1 : 0);
        const name = ru ? "Модель" : "Model";
        await form.getByRole("combobox", { name }).click();
        const list = form.getByRole("listbox", { name });
        for (const alias of ["Sonnet", "Haiku", "Fable"]) {
          await expect(
            list.getByRole("option", { name: `Claude ${alias}`, exact: true }),
          ).toHaveCount(named ? 1 : 0);
        }
        // The agent's own model stays in sight; where nothing is listed it cannot be picked.
        const own = list.getByRole("option", {
          name: "Claude Opus",
          exact: true,
        });
        await expect(own).toHaveAttribute("aria-selected", "true");
        if (named) {
          await expect(own).not.toHaveAttribute("aria-disabled", "true");
        } else {
          await expect(own).toHaveAttribute("aria-disabled", "true");
        }
        await expect(
          list.getByRole("option").filter({
            has: page.getByText(ru ? "По умолчанию" : "Default", {
              exact: true,
            }),
          }),
        ).toBeVisible();
        await expect(
          list.getByRole("option", {
            name: ru ? "Другая модель…" : "Other model…",
          }),
        ).toBeVisible();
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(
            `ade-818-${language}-${width}-${catalogState}.png`,
          ),
          animations: "disabled",
        });
      }
    });
  }
}

// ADE-835: the stopped agent's panel on a short screen and on the smallest window.
for (const [width, height] of [
  [390, 740],
  [800, 600],
] as const)
  test(`a stopped agent's start is whole in sight at ${width}x${height}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height });
    await addCoreBridge(page, coreBridge, { project, terminal, epoch, at });
    await page.goto(
      `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
    );
    const start = page
      .locator(".stopped-role")
      .getByRole("button", { name: "Запустить", exact: true });
    await expect(start).toBeEnabled();
    // Neither check scrolls to the button first.
    await expect(start).toBeInViewport({ ratio: 1 });
    await page.evaluate(() => document.fonts.ready);
    await shot(page, {
      path: info.outputPath(`stopped-start-${width}x${height}.png`),
      animations: "disabled",
    });
  });

test("a press that comes after adehq's own start shows the running agent and no error", async ({
  page,
}) => {
  await addCoreBridge(page, coreBridge, {
    project,
    terminal,
    epoch,
    at,
    startedElsewhere: true,
  });
  await page.goto(
    `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
  );
  const start = page
    .locator(".stopped-role")
    .getByRole("button", { name: "Запустить", exact: true });
  await expect(start).toBeEnabled();
  // Every alert that is on screen for a moment is kept, not only one that stays.
  await page.evaluate(() => {
    const seen: string[] = [];
    Object.assign(window, { ADE_ALERTS: seen });
    new MutationObserver(() => {
      for (const alert of document.querySelectorAll('[role="alert"]'))
        if (alert.textContent && alert.checkVisibility())
          seen.push(alert.textContent);
    }).observe(document.body, {
      subtree: true,
      childList: true,
      characterData: true,
    });
  });
  await start.click();
  await expect(
    page
      .locator(".role-tab-header")
      .getByRole("button", { name: "Остановить" }),
  ).toBeVisible();
  await expect(page.locator(".stopped-role")).toHaveCount(0);
  await expect(page.getByRole("alert")).toHaveCount(0);
  expect(
    await page.evaluate(() => Reflect.get(window, "ADE_ALERTS") as unknown),
  ).toEqual([]);
});

// A share or a ceiling on an account whose limits cannot be asked: the refusal
// says what the person can do, the same on every system.
for (const [reason, words] of [
  [
    "share_unknown",
    "Для этого аккаунта задан предел проекта, а его лимиты adehq узнать не может. Уберите предел в «Настройках» проекта или выберите другой аккаунт.",
  ],
  [
    "ceiling_unknown",
    "Для этого аккаунта задан предел, а его лимиты adehq узнать не может. Снимите предел в настройках аккаунта или выберите другой аккаунт.",
  ],
] as const)
  for (const [width, height] of [
    [390, 844],
    [800, 600],
    [1440, 900],
  ] as const)
    test(
      `a start refused for ${reason} on an account that cannot be asked, ${width}px`,
      {
        annotation: {
          type: "why-widths",
          description:
            "the refusal is read on a phone and on the smallest window",
        },
      },
      async ({ page }, info) => {
        const now = new Date("2026-12-10T10:00:00.000Z");
        const stopped: Common_Terminal = {
          ...terminal,
          agent: {
            ...terminal.agent!,
            session: { ...terminal.agent!.session, resumable: true },
            notes: [],
          },
        };
        await page.clock.setFixedTime(now);
        await page.setViewportSize({ width, height });
        await addCoreBridge(page, coreBridge, {
          project,
          terminal: stopped,
          epoch,
          at,
          accounts: [subscription],
          relaunchRefusal: {
            account_id: accountId,
            reason,
            limit_percent: 50,
            unaskable: true,
          },
        });
        await page.goto(
          `/?project=${projectId}&tab=terminals&terminal=${terminalId}`,
        );
        await page
          .locator(".stopped-role")
          .getByRole("button", { name: "Запустить", exact: true })
          .click();
        const refusal = page.getByRole("alert").filter({ hasText: words });
        await expect(refusal).toBeVisible();
        await page.evaluate(() => document.fonts.ready);
        // Nothing scrolls first: the frame is what a person sees after the press.
        await shot(page, {
          path: info.outputPath(`unaskable-${reason}-${width}.png`),
          animations: "disabled",
        });
      },
    );

// The core cases prove the old-Qwen launch route. WebKit checks the resulting solo card at phone width.
test("a chosen internal document language that could not be sent is shown on the solo card @webkit", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "ru");
  });
  const solo: Common_Terminal = {
    ...terminal,
    state: "running",
    exit: null,
    survivors: "none",
    shell: { program: "/usr/bin/qwen", args: [] },
    accounts: [],
    agent: {
      ...terminal.agent!,
      client: "qwen_code",
      model: "qwen3-coder-plus",
      effort: null,
      session: {
        client: "qwen_code",
        id: terminal.agent!.session.id,
        bound_by: null,
        verification: "pending",
        resumable: false,
      },
      state: "running",
      notes: ["unsupported_version"],
      document_language_delivery: "not_sent",
    },
  };
  await addCoreBridge(page, coreBridge, {
    project: { ...project, agent_mode: "single" },
    terminal: solo,
    epoch,
    at,
  });
  await page.goto(`/?project=${projectId}`);
  const detail = page.locator(".single-agent .role-tab-facts dd").filter({
    hasText:
      /^Не передан\. Напишите агенту сами, на каком языке вести документы$/,
  });
  await expect(detail).toBeVisible();
  const row = page.locator(".single-agent .role-tab-document-language");
  await expect(row.locator("dt")).toBeVisible();
  await expect
    .poll(() =>
      row.locator("dt").evaluate((label) => label.getClientRects().length),
    )
    .toBe(1);
  await expect
    .poll(() => row.evaluate((line) => line.scrollWidth <= line.clientWidth))
    .toBe(true);
  await detail.scrollIntoViewIfNeeded();
  await shot(page, {
    path: info.outputPath("ade-1152-solo-document-language-not-sent-390.png"),
    animations: "disabled",
  });
  await page.evaluate(
    (next) => {
      const update = Reflect.get(window, "ADE_UPDATE_ROLE_TERMINAL") as (
        state: Common_Terminal,
      ) => void;
      update(next);
    },
    {
      ...solo,
      agent: { ...solo.agent!, document_language_delivery: "launch" },
    } satisfies Common_Terminal,
  );
  await expect(row).toHaveCount(0);
});
