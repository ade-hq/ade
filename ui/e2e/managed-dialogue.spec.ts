import { expect, test, type Page } from "@playwright/test";
import { ru } from "../src/i18n/ru";
import type { Args, Result } from "../src/ipc/wire";
import type {
  Common_Account,
  Common_AdapterNote,
  Common_Project,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import {
  accounts,
  agentTerminal,
  epoch,
  leadRole,
  singleProject,
  teamProject,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { heldEnterProof, repeatEnterOn } from "./support/held-enter";

type Setup = FixtureBuild & {
  project: Common_Project;
  terminal: Common_Terminal;
  alternate?: Common_Terminal;
  locale: "ru" | "en";
  /** The client runs and has not come online. */
  offline?: boolean;
  waiting?: WaitingMessage[];
  unknownLimit?: { offerId: string; accountName: string };
  stoppedLimit?: StoppedLimit;
};

type StoppedLimit = {
  account: Common_Account;
  readAt: string;
  resetsAt: string;
  savedRefusal: boolean;
  startAccount?: Common_Account;
  thresholdOfferIds?: readonly [string, string];
  fallbackSession?: "new" | "resume";
};

/** A message that waits at a limit until 18:40 today: the answer to its first withdrawal can get lost, or it went out. */
type WaitingMessage = {
  id: string;
  text: string;
  meanwhile?: "lost" | "lost_then_moving" | "moving" | "sent";
  previous?: boolean;
  cut?: boolean;
  /** Defaults to a limit hold in the older queue cases. */
  held?: boolean;
};

const longPreviousMessage =
  "Сравни вывод последнего запуска с отчётом за вчера. Если в журнале есть новые ошибки, выпиши их вместе с номерами строк и укажи, на каком шаге они появились.";

function bridge({
  build,
  desktop,
  project,
  terminal: initialTerminal,
  alternate,
  locale,
  offline = false,
  waiting = [],
  unknownLimit,
  stoppedLimit,
}: Setup) {
  localStorage.setItem("ade.ui.language.v1", locale);
  let terminal = initialTerminal;
  const listedAccounts = stoppedLimit
    ? [
        stoppedLimit.account,
        ...(stoppedLimit.startAccount ? [stoppedLimit.startAccount] : []),
      ]
    : [];
  let ev = 1;
  const at = "2026-12-16T04:00:00Z";
  const core = {
    version: "0.1.0",
    instance_id: terminal.output_epoch,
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
    limits,
    store: {
      state: "ok",
      schema_version: 19,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  const openTerminals = alternate ? [terminal, alternate] : [terminal];
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let next = 0;
  let omitReceipt = false;
  let current: Result<"dialogue.turn">["current"] = null;
  let approval: Result<"dialogue.turn">["approval"] = null;
  const relaunches: Args<"agent.relaunch">[] = [];
  const thresholdCalls: string[] = [];
  let thresholdOffers = 0;
  const permissionReplies: string[] = [];
  let managedReply: number | undefined;
  let verifyTerminalFallback = false;
  let refuseTerminalRelaunch = false;
  let statusReads = 0;
  let statusRead: Result<"dialogue.turn"> | undefined;
  let deferModeRelaunch = false;
  let admitModeRelaunch = false;
  let pendingModeRelaunch:
    { id: number; args: Args<"agent.relaunch"> } | undefined;
  let completedModeReply: number | undefined;
  let queue = [...waiting];
  const removed = (id: string) =>
    localStorage.getItem(`fixture-removed-${id}`) === "yes";
  const reset = new Date();
  reset.setHours(18, 40, 0, 0);
  const submitted = new Map<
    string,
    NonNullable<Result<"dialogue.turn">["submission"]>
  >();
  const send = (frame: object) => {
    const body = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(body.length + 1);
    message.set(body, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const failure = (id: number, code: string, details: object = {}) =>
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
  const updateTerminal = (updated: Common_Terminal) => {
    terminal = updated;
    openTerminals[0] = updated;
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
    ADE_MANAGED_RELAUNCHES: relaunches,
    ADE_THRESHOLD_MODE_CALLS: () => thresholdCalls,
    ADE_MANAGED_PERMISSION_REPLIES: permissionReplies,
    ADE_REFUSE_TERMINAL_RELAUNCH() {
      refuseTerminalRelaunch = true;
    },
    ADE_SWITCH_STATUS_READS: () => statusReads,
    ADE_SWITCH_STATUS: () => statusRead,
    ADE_SWITCH_DEFER_REPLY(admit = false) {
      deferModeRelaunch = true;
      admitModeRelaunch = admit;
    },
    ADE_SWITCH_TERMINAL: () => terminal,
    ADE_SWITCH_COMPLETE(holdReply = false) {
      if (!pendingModeRelaunch || !terminal.agent)
        throw new Error("Missing pending mode relaunch");
      const { id, args } = pendingModeRelaunch;
      pendingModeRelaunch = undefined;
      updateTerminal({
        ...terminal,
        generation: terminal.generation + 1,
        state: "running",
        agent: {
          ...terminal.agent,
          ...(stoppedLimit?.thresholdOfferIds ? { gate_stop: undefined } : {}),
          state: "waiting_input",
          idle_confirmed_at: null,
          session: {
            ...terminal.agent.session,
            verification: "pending",
            resumable: false,
          },
          notes: [
            ...terminal.agent.notes.filter(
              (note) => note !== "managed_dialogue",
            ),
            ...(args.managed ? (["managed_dialogue"] as const) : []),
          ],
        },
      });
      if (holdReply) completedModeReply = id;
      else reply(id, { terminal });
    },
    ADE_SWITCH_REPLY() {
      const id = completedModeReply;
      if (id === undefined) throw new Error("Missing completed mode relaunch");
      completedModeReply = undefined;
      reply(id, { terminal });
    },
    ADE_SWITCH_VERIFY() {
      if (terminal.agent?.session.verification !== "pending")
        throw new Error("Missing pending session verification");
      updateTerminal({
        ...terminal,
        agent: {
          ...terminal.agent,
          idle_confirmed_at: terminal.agent.notes.includes("managed_dialogue")
            ? null
            : at,
          session: {
            ...terminal.agent.session,
            verification: "verified",
            resumable: true,
          },
        },
      });
    },
    ADE_SWITCH_ACTIVITY(
      state: "running" | "waiting_input" | "at_limit",
      sent?: string,
    ) {
      if (!terminal.agent) throw new Error("Missing Claude tab fixture");
      if (sent) queue = queue.filter((message) => message.id !== sent);
      current =
        state === "running"
          ? {
              id: sent ?? "01a254bc-f780-7000-8000-5eed00000011",
              state: "running",
              mail: false,
            }
          : null;
      updateTerminal({
        ...terminal,
        agent: {
          ...terminal.agent,
          state,
          idle_confirmed_at: null,
        },
      });
    },
    ADE_MANAGED_REFUSE(
      reason: "package_unavailable" | "client_version",
      terminalResumeSupported?: boolean,
    ) {
      if (managedReply === undefined) throw new Error("Missing managed launch");
      verifyTerminalFallback = reason === "client_version";
      failure(
        managedReply,
        reason === "client_version" ? "unsupported" : "unavailable",
        {
          what: "managed_dialogue",
          reason,
          ...(terminalResumeSupported !== undefined && {
            terminal_resume_supported: terminalResumeSupported,
          }),
        },
      );
      managedReply = undefined;
    },
    /** The core downloads the copy for the pressed launch, or has ended that. */
    ADE_MANAGED_DOWNLOAD(runs: boolean) {
      updateTerminal({ ...terminal, dialogue_downloading: runs || undefined });
    },
    /** The copy has come, and another launch has taken the generation. */
    ADE_MANAGED_TOO_LATE() {
      if (managedReply === undefined) throw new Error("Missing managed launch");
      updateTerminal({ ...terminal, dialogue_downloading: undefined });
      failure(managedReply, "generation_mismatch");
      managedReply = undefined;
    },
    ADE_MANAGED_EXIT(notes: Common_AdapterNote[] = []) {
      if (!terminal.agent) throw new Error("Missing Claude tab fixture");
      updateTerminal({
        ...terminal,
        state: "exited",
        process: null,
        ...(stoppedLimit?.savedRefusal
          ? {
              refused_starts: [
                {
                  refusal_id: "01a254bc-f780-7000-8000-5eed00000019",
                  asker: {
                    role_id: "01a254bc-f780-7003-8003-5eed00000007",
                    title: "Лид",
                  },
                  action: "relaunch",
                  reason: "vendor_limit_reached",
                  account_id: stoppedLimit.account.id,
                  account_label: stoppedLimit.account.label,
                  generation: terminal.generation,
                  at: stoppedLimit.readAt,
                  resets_at: stoppedLimit.resetsAt,
                  can_start: false,
                  needs_person: false,
                },
              ],
            }
          : {}),
        agent: {
          ...terminal.agent,
          state: "ended",
          ...(stoppedLimit?.thresholdOfferIds
            ? {
                gate_stop: {
                  gate: "project_threshold",
                  limit_percent: 99,
                  percent: 99,
                  window: "five_hour",
                  resets_at: stoppedLimit.resetsAt,
                } as const,
              }
            : {}),
          ...(stoppedLimit && !stoppedLimit.thresholdOfferIds
            ? {
                limit: {
                  kind: "usage_limit",
                  resets_at: stoppedLimit.resetsAt,
                  source: "account_reading",
                },
              }
            : {}),
          notes: [...terminal.agent.notes, ...notes],
        },
      });
    },
    /** The tab is told anew: the same tab, another state of its agent. */
    ADE_MANAGED_UPDATE() {
      if (!terminal.agent) throw new Error("Missing Claude tab fixture");
      updateTerminal({
        ...terminal,
        agent: { ...terminal.agent, state: "running" },
      });
    },
    ADE_MANAGED_MAIL() {
      current = {
        id: "01a254bc-f780-7000-8000-5eed00000011",
        state: "running",
        mail: true,
      };
      approval = {
        request_id: "approval",
        tool: "Read",
        input: '{"file_path":"notes.md"}',
        can_allow: true,
      };
    },
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        callbacks.set(++next, callback);
        return next;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        if (command === "desktop_build") return desktop;
        if (command === "list_repositories") return [];
        if (command === "core_open") {
          channel = callbacks.get(
            (args as { channel: { id: number } }).channel.id,
          );
          index = 0;
          return { conn: 1 };
        }
        if (command !== "core_send") return null;
        const frame = JSON.parse(
          decoder.decode((args as Uint8Array).subarray(1)),
        ) as {
          t: string;
          id: number;
          op: string;
          op_id?: string;
          args: unknown;
        };
        if (frame.t === "hello") {
          send({
            t: "welcome",
            protocol: 1,
            core,
            features: [
              "agents",
              "accounts",
              ...(unknownLimit || stoppedLimit?.thresholdOfferIds
                ? ["confirm_unknown_limit"]
                : []),
              ...(stoppedLimit?.thresholdOfferIds
                ? ["account_limit_policy"]
                : []),
              ...(stoppedLimit && !stoppedLimit.thresholdOfferIds
                ? ["confirm_full_limit"]
                : []),
              ...(stoppedLimit?.startAccount ? ["account_plan"] : []),
            ],
            limits,
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
          return null;
        }
        if (frame.t !== "req") return null;
        switch (frame.op) {
          case "core.status":
            reply(frame.id, status);
            break;
          case "events.subscribe":
            reply(frame.id, {
              sub: 1,
              cursor: { epoch: core.instance_id, ev },
              snapshot: {
                core: status,
                projects: [project],
                terminals: openTerminals,
                operations: [],
                worktrees: [],
                accounts: listedAccounts,
              },
            });
            break;
          case "terminal.list":
            reply(frame.id, { terminals: openTerminals });
            break;
          case "account.list":
            reply(frame.id, { accounts: listedAccounts });
            break;
          case "account.read_limits": {
            if (!stoppedLimit?.thresholdOfferIds) {
              failure(frame.id, "unsupported");
              break;
            }
            const args = frame.args as Args<"account.read_limits">;
            thresholdCalls.push(`limits:${args.account_id}`);
            reply(frame.id, {
              account_id: args.account_id,
              reading: null,
            } satisfies Result<"account.read_limits">);
            break;
          }
          case "account.plan.get": {
            const destination = stoppedLimit?.startAccount;
            if (!destination) {
              failure(frame.id, "unsupported");
              break;
            }
            reply(frame.id, {
              revision: 1,
              mode: "managed",
              plan: {
                auto_move: false,
                allowed: [
                  {
                    account_id: destination.id,
                    client: destination.client,
                    spend_cap: null,
                    limit_share_percent: null,
                    five_hour_share_percent: null,
                  },
                ],
                overflow: [],
              },
              roles: [],
              limits: [],
            } satisfies Result<"account.plan.get">);
            break;
          }
          case "account.plan.preview": {
            const destination = stoppedLimit?.startAccount;
            if (!destination) {
              failure(frame.id, "unsupported");
              break;
            }
            const args = frame.args as Args<"account.plan.preview">;
            reply(frame.id, {
              outcome: null,
              active: null,
              next:
                "session" in args && args.session === "resume"
                  ? {
                      account_id: destination.id,
                      client: destination.client,
                      model: terminal.agent?.model ?? "",
                      transition: "resume",
                    }
                  : null,
              reason: null,
              retry_at: null,
              limits: [],
              auto_move: false,
              skipped: [],
            } satisfies Result<"account.plan.preview">);
            break;
          }
          case "account.resolve": {
            const binding = terminal.accounts?.[0];
            if (stoppedLimit && binding) {
              const account = stoppedLimit.startAccount ?? stoppedLimit.account;
              const answer = {
                binding: { ...binding, account_id: account.id },
                account,
              } satisfies Result<"account.resolve">;
              reply(frame.id, answer);
            } else {
              failure(frame.id, "unsupported");
            }
            break;
          }
          case "worktree.list":
            reply(frame.id, { worktrees: [] });
            break;
          case "dialogue.read": {
            if (terminal.agent?.client === "open_code2") {
              reply(frame.id, {
                state: "unavailable",
                client: terminal.agent.client,
                reason: "unsupported_client",
              });
              break;
            }
            const { after } = frame.args as Args<"dialogue.read">;
            if (after !== undefined && after > 0) {
              if (after > 100) {
                failure(frame.id, "cursor_expired");
                break;
              }
              reply(frame.id, {
                state: "available",
                client: "claude_code",
                session_id: terminal.agent?.session.id,
                generation: terminal.generation,
                start: after,
                end: 100,
                size: 100,
                older: true,
                more: false,
                items: [],
              });
              break;
            }
            reply(frame.id, {
              state: "available",
              client: "claude_code",
              session_id: terminal.agent?.session.id,
              generation: terminal.generation,
              start: 0,
              end: 100,
              size: 100,
              older: false,
              more: false,
              items: [
                {
                  kind: "message",
                  offset: 0,
                  n: 0,
                  at,
                  role: "assistant",
                  truncated: false,
                  text:
                    locale === "ru"
                      ? "Я проверил последний запуск."
                      : "I checked the last run.",
                },
              ],
            });
            break;
          }
          case "agent.relaunch": {
            const args = frame.args as Args<"agent.relaunch">;
            relaunches.push(args);
            let freshFallback: Common_Account | undefined;
            if (
              stoppedLimit?.fallbackSession &&
              terminal.state === "exited" &&
              args.managed !== false
            ) {
              managedReply = frame.id;
              break;
            }
            if (
              stoppedLimit?.fallbackSession === "new" &&
              terminal.state === "exited"
            ) {
              if (
                args.session !== "new" ||
                args.managed !== false ||
                args.expect_account_id !== undefined ||
                args.account_id !== undefined ||
                !stoppedLimit.startAccount
              ) {
                failure(frame.id, "invalid_argument");
                break;
              }
              freshFallback = stoppedLimit.startAccount;
            } else if (
              stoppedLimit?.thresholdOfferIds &&
              terminal.state === "exited"
            ) {
              if (
                args.role_id !== terminal.agent?.role_id ||
                args.expect_generation !== terminal.generation ||
                args.session !== "resume" ||
                args.managed !== false ||
                args.expect_account_id !== stoppedLimit.account.id ||
                args.account_id !== undefined ||
                args.wait_ms !== undefined ||
                args.confirm_full_limit !== undefined
              ) {
                failure(frame.id, "invalid_argument");
                break;
              }
              const { confirm_unknown_limit: confirm } = args;
              if (!confirm) {
                const offerId =
                  stoppedLimit.thresholdOfferIds[thresholdOffers++];
                if (!offerId)
                  throw new Error("An extra charge question was requested");
                thresholdCalls.push("offer");
                failure(frame.id, "account_unusable", {
                  account_id: stoppedLimit.account.id,
                  client: "claude_code",
                  reason: "vendor_limit_unknown",
                  confirm_unknown_limit: {
                    account_name: stoppedLimit.account.label,
                    offer_id: offerId,
                    may_charge_extra: true,
                    used_percent: 99,
                  },
                });
                break;
              }
              if (
                confirm.offer_id !==
                  stoppedLimit.thresholdOfferIds[thresholdOffers - 1] ||
                confirm.confirm_extra_charge !== true
              ) {
                failure(frame.id, "invalid_argument");
                break;
              }
              thresholdCalls.push("yes");
            } else if (stoppedLimit && !stoppedLimit.thresholdOfferIds) {
              if (!args.confirm_full_limit) {
                failure(frame.id, "account_unusable", {
                  account_id: stoppedLimit.account.id,
                  client: "claude_code",
                  reason: "vendor_limit_reached",
                  resets_at: stoppedLimit.resetsAt,
                  confirm_full_limit: {
                    read_at: stoppedLimit.readAt,
                    may_charge_extra: true,
                  },
                });
                break;
              }
              if (
                args.expect_account_id !== stoppedLimit.account.id ||
                args.confirm_full_limit.read_at !== stoppedLimit.readAt ||
                args.confirm_full_limit.confirm_extra_charge !== true
              ) {
                failure(frame.id, "invalid_argument");
                break;
              }
            }
            if (unknownLimit && args.managed === false) {
              const accountId = terminal.accounts?.[0]?.account_id;
              if (!accountId) throw new Error("Missing Claude account fixture");
              if (!args.confirm_unknown_limit) {
                failure(frame.id, "account_unusable", {
                  account_id: accountId,
                  client: "claude_code",
                  reason: "vendor_limit_unknown",
                  limit_percent: 100,
                  confirm_unknown_limit: {
                    account_name: unknownLimit.accountName,
                    offer_id: unknownLimit.offerId,
                    may_charge_extra: false,
                  },
                });
                break;
              }
              if (
                args.expect_account_id !== accountId ||
                args.confirm_unknown_limit.offer_id !== unknownLimit.offerId ||
                args.confirm_unknown_limit.confirm_extra_charge !== undefined
              ) {
                failure(frame.id, "invalid_argument");
                break;
              }
            }
            if (deferModeRelaunch) {
              if (pendingModeRelaunch || completedModeReply !== undefined) {
                failure(frame.id, "conflict", {
                  reason: "duplicate_mode_relaunch",
                });
                break;
              }
              if (
                args.session !== "resume" ||
                args.managed === undefined ||
                args.expect_generation !== terminal.generation ||
                args.role_id !== terminal.agent?.role_id
              ) {
                failure(frame.id, "invalid_argument");
                break;
              }
              pendingModeRelaunch = { id: frame.id, args };
              if (admitModeRelaunch) {
                if (!frame.op_id) throw new Error("Missing relaunch operation");
                send({
                  t: "evt",
                  sub: 1,
                  ev: ++ev,
                  name: "operation.updated",
                  data: {
                    operation: {
                      op_id: frame.op_id,
                      op: frame.op,
                      state: "running",
                      phase: "relaunching",
                      created_at: at,
                      updated_at: at,
                    },
                  },
                });
              }
              break;
            }
            if (args.managed !== false) {
              managedReply = frame.id;
              break;
            }
            if (refuseTerminalRelaunch) {
              refuseTerminalRelaunch = false;
              failure(frame.id, "not_resumable", { reason: "client_too_old" });
              break;
            }
            if (!terminal.agent) throw new Error("Missing Claude tab fixture");
            const fallback = freshFallback;
            updateTerminal({
              ...terminal,
              generation: terminal.generation + 1,
              state: "running",
              ...(fallback && {
                accounts: terminal.accounts?.map((binding) => ({
                  ...binding,
                  account_id: fallback.id,
                })),
              }),
              agent: {
                ...terminal.agent,
                ...(fallback && {
                  gate_stop: undefined,
                  session_mode: "new" as const,
                }),
                state: "running",
                notes: terminal.agent.notes.filter(
                  (note) => note !== "managed_dialogue",
                ),
                session: fallback
                  ? {
                      ...terminal.agent.session,
                      id: "9da1fa11-fa47-4c59-abd5-7e52f8763837",
                    }
                  : verifyTerminalFallback
                    ? {
                        ...terminal.agent.session,
                        verification: "pending",
                        resumable: false,
                      }
                    : terminal.agent.session,
              },
            });
            verifyTerminalFallback = false;
            reply(frame.id, { terminal });
            break;
          }
          case "dialogue.turn": {
            const { action } = frame.args as Args<"dialogue.turn">;
            // Two windows share the core's removals, but keep their own last view.
            queue = queue.filter((item) => !removed(item.id));
            if (action.kind === "forget_waiting") {
              if (!queue.some((item) => item.id === action.id)) {
                failure(frame.id, "conflict", { reason: "turn_changed" });
                break;
              }
              localStorage.setItem(`fixture-removed-${action.id}`, "yes");
              queue = queue.filter((item) => item.id !== action.id);
            }
            if (action.kind === "send_waiting") {
              const message = queue.find((item) => item.id === action.id);
              if (message?.meanwhile === "sent") {
                queue = queue.filter((item) => item !== message);
                failure(frame.id, "conflict", { reason: "turn_changed" });
                break;
              }
              if (message) {
                queue = queue.filter((item) => item !== message);
                submitted.set(action.id, {
                  id: action.id,
                  state: "complete",
                  mail: false,
                });
                sessionStorage.setItem("fixture-sent-waiting", message.text);
              }
            }
            if (action.kind === "submit") {
              const accepted = {
                id: action.id,
                state: "queued",
                mail: false,
              } as const;
              submitted.set(action.id, accepted);
              sessionStorage.setItem(
                "fixture-managed-receipt",
                JSON.stringify(accepted),
              );
              omitReceipt = true;
              failure(frame.id, "interrupted");
              break;
            }
            if (action.kind === "decide") {
              permissionReplies.push(action.request_id);
              approval = null;
            }
            let withdrawn: { id: string; text: string } | undefined;
            if (action.kind === "withdraw" || action.kind === "take_waiting") {
              const message = waiting.find(({ id }) => id === action.id);
              queue = queue.filter((queued) => queued !== message);
              if (!message || message.meanwhile === "sent") {
                failure(frame.id, "conflict", { reason: "turn_changed" });
                break;
              }
              if (message.meanwhile === "lost") {
                delete message.meanwhile;
                failure(frame.id, "interrupted");
                break;
              }
              if (
                action.kind === "take_waiting" &&
                message.meanwhile === "lost_then_moving"
              ) {
                message.meanwhile = "moving";
                sessionStorage.setItem("fixture-take-claim", action.claim);
                failure(frame.id, "interrupted");
                break;
              }
              if (
                action.kind === "take_waiting" &&
                message.meanwhile === "moving"
              ) {
                delete message.meanwhile;
                failure(frame.id, "conflict", { state: "moving" });
                break;
              }
              if (
                action.kind === "take_waiting" &&
                sessionStorage.getItem("fixture-take-claim") &&
                sessionStorage.getItem("fixture-take-claim") !== action.claim
              ) {
                failure(frame.id, "conflict", { reason: "turn_changed" });
                break;
              }
              withdrawn = { id: message.id, text: message.text };
            }
            const saved = sessionStorage.getItem("fixture-managed-receipt");
            const receipt =
              saved &&
              (JSON.parse(saved) as NonNullable<
                Result<"dialogue.turn">["submission"]
              >);
            const submission =
              !omitReceipt && action.kind === "status" && action.id
                ? (submitted.get(action.id) ??
                  (receipt && receipt.id === action.id ? receipt : null))
                : null;
            const managed =
              !deferModeRelaunch ||
              terminal.agent?.notes.includes("managed_dialogue");
            // The proof models the same queue parked outside the composer.
            const rows = managed
              ? queue
              : queue.map((item) => ({ ...item, previous: true }));
            const holding =
              managed &&
              terminal.state === "running" &&
              rows.some((item) => !item.previous && item.held !== false);
            const result = {
              online: Boolean(
                managed && !offline && terminal.state === "running",
              ),
              current: managed ? current : null,
              queued: managed
                ? submitted.size + rows.filter((item) => !item.previous).length
                : 0,
              approval,
              submission,
              ...(rows.length > 0
                ? {
                    waiting: rows.map(({ id, text, previous, cut }) => ({
                      id,
                      ...(previous
                        ? {
                            text: cut ? text.slice(0, 40) : text,
                            previous,
                            cut: Boolean(cut),
                            ...(cut &&
                            action.kind === "status" &&
                            action.id === id
                              ? { full_text: text }
                              : {}),
                          }
                        : // The ADE-741 case exercises a fixture that supplies a cut preview.
                          { text: text.slice(0, 40), cut: text.length > 40 }),
                    })),
                  }
                : {}),
              ...(withdrawn ? { withdrawn } : {}),
              ...(holding
                ? {
                    hold: {
                      until: rows.some((item) => item.held === true)
                        ? new Date(Date.now() + 3_600_000).toISOString()
                        : reset.toISOString(),
                      may_move: true,
                    },
                  }
                : {}),
            } satisfies Result<"dialogue.turn">;
            if (action.kind === "status") {
              statusRead = result;
              statusReads += 1;
            }
            reply(frame.id, result);
            break;
          }
          default:
            failure(frame.id, "unsupported");
        }
        return null;
      },
    },
  });
}

async function open(
  page: Page,
  width: number,
  locale: "ru" | "en",
  addAlternate = false,
  offline = false,
  waiting: WaitingMessage[] = [],
  inTerminal = false,
  soloOverview = false,
  unknownLimit?: Setup["unknownLimit"],
  stoppedLimit?: Setup["stoppedLimit"],
) {
  const id = soloOverview ? agentTerminal : workerTerminal;
  const source = terminals.find((item) => item.id === id);
  if (!source?.agent) throw new Error("Missing Claude tab fixture");
  const client = inTerminal ? "open_code2" : source.agent.client;
  const agent = {
    ...source.agent,
    client,
    model: inTerminal ? null : source.agent.model,
    state: waiting.some((item) => !item.previous && item.held !== false)
      ? "at_limit"
      : "waiting_input",
    notes: inTerminal ? [] : ["managed_dialogue"],
    session: {
      ...source.agent.session,
      client,
      verification: "verified",
      resumable: true,
    },
  } satisfies NonNullable<Common_Terminal["agent"]>;
  const terminal: Common_Terminal = {
    ...source,
    ...(inTerminal
      ? { shell: { program: "/usr/bin/opencode", args: [] }, accounts: [] }
      : {}),
    title: locale === "ru" ? "Разработка" : "Development",
    title_user: locale === "ru" ? "Разработка" : "Development",
    agent,
  };
  const project = {
    ...(soloOverview ? singleProject : teamProject),
    name: locale === "ru" ? "Рабочий проект" : "Work project",
  };
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addCoreBridge(page, bridge, {
    project,
    terminal: { ...terminal, output_epoch: epoch },
    ...(addAlternate
      ? {
          alternate: {
            ...terminal,
            id: agentTerminal,
            position: terminal.position + 1,
            title: "Review",
            title_user: "Review",
            agent: {
              ...agent,
              role_id: leadRole,
              session: { ...agent.session, id: leadRole },
            },
          },
        }
      : {}),
    locale,
    offline,
    waiting,
    ...(unknownLimit ? { unknownLimit } : {}),
    ...(stoppedLimit ? { stoppedLimit } : {}),
  });
  const tab = soloOverview ? "overview" : "terminals";
  await page.goto(`/?project=${project.id}&tab=${tab}&terminal=${terminal.id}`);
}

test("ADE-1171 a managed Dialogue offers a return to the terminal in its header", async ({
  page,
}) => {
  await open(page, 1200, "en");
  const header = page.locator(".dialogue-head");
  await expect(header.getByRole("heading", { name: "Dialogue" })).toBeVisible();
  await expect(
    page.getByRole("textbox", { name: "Message to agent" }),
  ).toBeVisible();
  await switchFixture(page).activity("waiting_input");
  const back = header.getByRole("button", {
    name: "Back to terminal",
    exact: true,
  });
  await expect(back, "a running managed Dialogue has a way back").toBeVisible();
  await back.click();

  const source = terminals.find(({ id }) => id === workerTerminal);
  if (!source?.agent) throw new Error("Missing Claude tab fixture");
  const account = source.accounts?.find(
    ({ client }) => client === "claude_code",
  );
  expect(
    account,
    "the fixture has a live Claude account binding",
  ).toBeDefined();
  const relaunches = () =>
    page.evaluate(
      () =>
        (
          window as unknown as {
            ADE_MANAGED_RELAUNCHES: Args<"agent.relaunch">[];
          }
        ).ADE_MANAGED_RELAUNCHES,
    );
  await expect.poll(relaunches).toEqual([
    expect.objectContaining({
      role_id: source.agent.role_id,
      expect_generation: source.generation,
      session: "resume",
      managed: false,
    }),
  ]);
  await expect(page.locator(".role-view-terminal")).toBeVisible();
});

for (const width of [390, 1200]) {
  test(`ADE-1171 a stopped Dialogue keeps Start and offers Terminal at ${width}px`, async ({
    page,
  }, info) => {
    await open(page, width, "ru");
    await expect(
      page.getByRole("textbox", { name: "Сообщение агенту" }),
    ).toBeVisible();
    const fixture = switchFixture(page);
    await fixture.stop();
    await fixture.defer();
    const source = await fixture.terminal();
    const header = page.locator(".role-tab-header");
    const actions = header.locator(".role-tab-start-actions");
    const start = actions.getByRole("button", {
      name: "Запустить",
      exact: true,
    });
    const terminal = actions.getByRole("button", {
      name: "Продолжить в терминале",
      exact: true,
    });
    await expect(start).toBeEnabled();
    await expect(start).toHaveClass(/\bprimary\b/);
    await expect(terminal).toBeEnabled();
    await expect(terminal).toHaveClass(/\bquiet\b/);
    await expect(
      header.getByRole("button", { name: "Запустить", exact: true }),
    ).toHaveCount(1);
    await expect(
      page.getByRole("button", { name: "Продолжить в диалоге", exact: true }),
    ).toHaveCount(0);
    const capture = async (state: string) => {
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`ade-1171-${state}-ru-${width}.png`),
        animations: "disabled",
      });
    };
    await capture("stopped-dialogue");

    await terminal.click();
    await expect.poll(fixture.relaunches).toEqual([
      expect.objectContaining({
        role_id: source.agent?.role_id,
        expect_generation: source.generation,
        session: "resume",
        managed: false,
      }),
    ]);
    expect((await fixture.relaunches())[0]?.wait_ms).toBeUndefined();
    await fixture.complete();
    const checking = page.getByText(ru.terminal.dialogue.mode.verifying, {
      exact: true,
    });
    await expect(checking).toBeVisible();
    await capture("checking-terminal");
    await fixture.verify();
    await expect(checking).toBeHidden();
    await expect(page.locator(".role-view-terminal")).toBeVisible();
    expect(await fixture.terminal()).toMatchObject({
      id: source.id,
      generation: source.generation + 1,
      agent: {
        session: { id: source.agent?.session.id, verification: "verified" },
      },
    });
    expect(await fixture.relaunches()).toHaveLength(1);
    await capture("resumed-terminal");
  });
}

for (const state of ["stopped", "limit", "limit-refusal"] as const) {
  test(
    `ADE-1171 stopped Dialogue controls fit inside the card (${state})`,
    { tag: "@webkit" },
    async ({ page }, info) => {
      const limit =
        state === "stopped"
          ? undefined
          : ({
              account: { ...accounts[0]!, overage: "possible" },
              readAt: "2026-12-16T04:00:00Z",
              resetsAt: "2026-12-16T09:00:00Z",
              savedRefusal: state === "limit-refusal",
            } satisfies StoppedLimit);
      if (limit) await page.clock.setFixedTime(new Date(limit.readAt));
      await open(
        page,
        390,
        "ru",
        false,
        false,
        [],
        false,
        false,
        undefined,
        limit,
      );
      await expect(
        page.getByRole("textbox", { name: "Сообщение агенту" }),
      ).toBeVisible();
      await switchFixture(page).stop();

      const card = page.locator(".terminal-head");
      const actions = (
        limit?.savedRefusal ? card.locator("[data-refusal]") : card
      ).locator(".role-tab-start-actions");
      await expect(
        actions.getByRole("button", { name: "Запустить", exact: true }),
      ).toBeVisible();
      await expect(
        actions.getByRole("button", {
          name: "Продолжить в терминале",
          exact: true,
        }),
      ).toBeVisible();
      await expect(
        card.getByRole("button", { name: "Письма", exact: true }),
      ).toBeVisible();
      if (limit?.savedRefusal)
        await expect(
          card.getByRole("button", { name: "Понятно", exact: true }),
        ).toBeVisible();

      for (const width of [390, 1200]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await page.evaluate(() => document.fonts.ready);
        const { outside, overlapping } = await card
          .locator("button:visible")
          .evaluateAll((buttons) => {
            const bounds = buttons[0]!
              .closest(".terminal-head")!
              .getBoundingClientRect();
            const controls = buttons.map((button) => ({
              label:
                button.getAttribute("aria-label") ??
                button.textContent?.trim() ??
                button.className,
              rect: button.getBoundingClientRect(),
            }));
            const overlap = (a: DOMRect, b: DOMRect) =>
              a.left < b.right &&
              b.left < a.right &&
              a.top < b.bottom &&
              b.top < a.bottom;
            return {
              outside: controls
                .filter(
                  ({ rect }) =>
                    rect.left < bounds.left ||
                    rect.right > bounds.right ||
                    rect.top < bounds.top ||
                    rect.bottom > bounds.bottom,
                )
                .map(({ label }) => label),
              overlapping: controls.flatMap(({ label, rect }, index) =>
                controls
                  .slice(index + 1)
                  .filter((other) => overlap(rect, other.rect))
                  .map((other) => [label, other.label]),
              ),
            };
          });
        expect(outside, `buttons outside the card at ${width}px`).toEqual([]);
        expect(overlapping, `overlapping buttons at ${width}px`).toEqual([]);
        await shot(card, {
          path: info.outputPath(`ade-1171-card-${state}-ru-${width}.png`),
          animations: "disabled",
        });
      }
    },
  );
}

for (const savedRefusal of [false, true]) {
  test(
    savedRefusal
      ? "ADE-1171 a stopped Dialogue can resume in Terminal after a saved limit refusal"
      : "ADE-1171 Start and the quiet Terminal action give the same stopped limit warning and question",
    { tag: "@webkit" },
    async ({ page }, info) => {
      const limit = {
        account: { ...accounts[0]!, overage: "possible" },
        readAt: "2026-12-16T04:00:00Z",
        resetsAt: "2026-12-16T09:00:00Z",
        savedRefusal,
      } satisfies StoppedLimit;
      await page.clock.setFixedTime(new Date(limit.readAt));
      await open(
        page,
        390,
        "ru",
        false,
        false,
        [],
        false,
        false,
        undefined,
        limit,
      );
      await expect(
        page.getByRole("textbox", { name: "Сообщение агенту" }),
      ).toBeVisible();
      const fixture = switchFixture(page);
      await fixture.stop();
      await fixture.defer();
      const source = await fixture.terminal();
      const header = page.locator(".role-tab-header");
      const actions = (
        savedRefusal ? header.locator("[data-refusal]") : header
      ).locator(".role-tab-start-actions");
      const start = actions.getByRole("button", {
        name: ru.terminal.role.start,
        exact: true,
      });
      const quiet = actions.getByRole("button", {
        name: ru.terminal.dialogue.mode.continueTerminal,
        exact: true,
      });
      if (savedRefusal) {
        const row = header.locator("[data-refusal]");
        await expect(row.getByRole("status")).toContainText(
          ru.refusedStart.relaunch("Лид"),
        );
        await expect(
          row.getByRole("button", {
            name: ru.terminal.dialogue.composer.runInTerminal,
          }),
        ).toHaveCount(0);
      }
      await expect(start).toBeEnabled();
      await expect(quiet).toBeEnabled();
      const warning =
        /Лимит аккаунта .* исчерпан.*может тратить деньги сверх неё/;
      await expect(start).toHaveAccessibleDescription(warning);
      await expect(quiet).toHaveAccessibleDescription(warning);
      await expect(quiet).toHaveAttribute(
        "aria-describedby",
        (await start.getAttribute("aria-describedby"))!,
      );

      for (const width of [390, 1200]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await expect(start).toBeVisible();
        await expect(quiet).toBeVisible();
        await page.evaluate(() => document.fonts.ready);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(
            `ade-1171-stopped-${savedRefusal ? "limit-refusal" : "limit"}-ru-${width}.png`,
          ),
          animations: "disabled",
        });
      }
      await page.setViewportSize({ width: 390, height: 844 });

      const words = ru.core.launchAccount.fullLimit;
      const dialog = page.getByRole("dialog", {
        name: words.full(limit.account.label),
      });
      const cancel = dialog.getByRole("button", {
        name: words.cancel,
        exact: true,
      });
      const cost = dialog.getByText(ru.core.launchAccount.overageStart, {
        exact: true,
      });
      const resume = {
        role_id: source.agent?.role_id,
        expect_generation: source.generation,
        session: "resume",
      };

      expect(await fixture.relaunches()).toEqual([]);
      await start.click();
      await expect(dialog.getByText(words.resumeQuestion)).toBeVisible();
      await expect(cost).toBeVisible();
      await expect(cancel).toBeFocused();
      const [ordinary] = await fixture.relaunches();
      expect(await fixture.relaunches()).toHaveLength(1);
      expect(ordinary).toMatchObject(resume);
      expect(ordinary).not.toHaveProperty("managed");
      expect(ordinary).not.toHaveProperty("confirm_full_limit");
      await cancel.click();
      await expect(dialog).toBeHidden();
      await expect(quiet).toBeEnabled();
      expect(await fixture.relaunches()).toEqual([ordinary]);
      expect(await fixture.terminal()).toEqual(source);

      await quiet.click();
      await expect(dialog.getByText(words.resumeQuestion)).toBeVisible();
      await expect(cost).toBeVisible();
      await expect(cancel).toBeFocused();
      const [, request] = await fixture.relaunches();
      expect(await fixture.relaunches()).toHaveLength(2);
      expect(request).toMatchObject({ ...resume, managed: false });
      expect(request).not.toHaveProperty("confirm_full_limit");
      expect(request).not.toHaveProperty("wait_ms");
      expect(await fixture.terminal()).toEqual(source);

      await dialog
        .getByRole("button", { name: words.resume, exact: true })
        .click();
      const confirmed = {
        ...request,
        expect_account_id: limit.account.id,
        confirm_full_limit: {
          read_at: limit.readAt,
          confirm_extra_charge: true,
        },
      };
      await expect
        .poll(fixture.relaunches)
        .toEqual([ordinary, request, confirmed]);
      await fixture.complete();
      await expect(dialog).toBeHidden();
      await expect(page.locator(".role-view-terminal")).toBeVisible();
      const verifying = page.getByText(ru.terminal.dialogue.mode.verifying, {
        exact: true,
      });
      await expect(verifying).toBeVisible();
      await fixture.verify();
      await expect(verifying).toBeHidden();
      expect(await fixture.terminal()).toMatchObject({
        id: source.id,
        generation: source.generation + 1,
        accounts: source.accounts,
        agent: {
          session: { id: source.agent?.session.id, verification: "verified" },
        },
      });
      expect(await fixture.relaunches()).toEqual([
        ordinary,
        request,
        confirmed,
      ]);
    },
  );
}

test(
  "ADE-1171 the quiet Terminal action describes the conversation account after a default change",
  { tag: "@webkit" },
  async ({ page }) => {
    const limit = {
      account: { ...accounts[0]!, overage: "possible", is_default: false },
      startAccount: { ...accounts[1]!, overage: "none", is_default: true },
      readAt: "2026-12-16T04:00:00Z",
      resetsAt: "2026-12-16T09:00:00Z",
      savedRefusal: false,
    } satisfies StoppedLimit;
    await page.clock.setFixedTime(new Date(limit.readAt));
    await open(
      page,
      390,
      "ru",
      false,
      false,
      [],
      false,
      false,
      undefined,
      limit,
    );
    await expect(
      page.getByRole("textbox", { name: "Сообщение агенту" }),
    ).toBeVisible();
    const fixture = switchFixture(page);
    await fixture.stop();
    const actions = page.locator(".role-tab-start-actions");
    const start = actions.getByRole("button", {
      name: ru.terminal.role.start,
      exact: true,
    });
    const quiet = actions.getByRole("button", {
      name: ru.terminal.dialogue.mode.continueTerminal,
      exact: true,
    });
    await expect(start).toHaveAccessibleDescription(
      new RegExp(limit.startAccount.label),
    );
    await expect(quiet).toHaveAccessibleDescription(
      new RegExp(ru.core.launchAccount.overagePossible(limit.account.label)),
    );
    await expect(quiet).not.toHaveAccessibleDescription(
      new RegExp(limit.startAccount.label),
    );
    expect(await fixture.relaunches()).toEqual([]);
  },
);

type SwitchFixture = {
  ADE_SWITCH_ACTIVITY(
    state: "running" | "waiting_input" | "at_limit",
    sent?: string,
  ): void;
  ADE_SWITCH_STATUS_READS(): number;
  ADE_THRESHOLD_MODE_CALLS(): string[];
  ADE_SWITCH_STATUS(): Result<"dialogue.turn"> | undefined;
  ADE_SWITCH_DEFER_REPLY(admit?: boolean): void;
  ADE_SWITCH_TERMINAL(): Common_Terminal;
  ADE_SWITCH_COMPLETE(holdReply?: boolean): void;
  ADE_SWITCH_REPLY(): void;
  ADE_SWITCH_VERIFY(): void;
  ADE_MANAGED_EXIT(): void;
  ADE_MANAGED_RELAUNCHES: Args<"agent.relaunch">[];
};

function switchFixture(page: Page) {
  return {
    activity: (
      state: "running" | "waiting_input" | "at_limit",
      sent?: string,
    ) =>
      page.evaluate(
        ({ state, sent }) =>
          (window as unknown as SwitchFixture).ADE_SWITCH_ACTIVITY(state, sent),
        { state, sent },
      ),
    reads: () =>
      page.evaluate(() =>
        (window as unknown as SwitchFixture).ADE_SWITCH_STATUS_READS(),
      ),
    status: () =>
      page.evaluate(() =>
        (window as unknown as SwitchFixture).ADE_SWITCH_STATUS(),
      ),
    relaunches: () =>
      page.evaluate(
        () => (window as unknown as SwitchFixture).ADE_MANAGED_RELAUNCHES,
      ),
    thresholdCalls: () =>
      page.evaluate(() =>
        (window as unknown as SwitchFixture).ADE_THRESHOLD_MODE_CALLS(),
      ),
    defer: (admit = false) =>
      page.evaluate(
        (admitted) =>
          (window as unknown as SwitchFixture).ADE_SWITCH_DEFER_REPLY(admitted),
        admit,
      ),
    terminal: () =>
      page.evaluate(() =>
        (window as unknown as SwitchFixture).ADE_SWITCH_TERMINAL(),
      ),
    complete: (holdReply = false) =>
      page.evaluate(
        (hold) =>
          (window as unknown as SwitchFixture).ADE_SWITCH_COMPLETE(hold),
        holdReply,
      ),
    reply: () =>
      page.evaluate(() =>
        (window as unknown as SwitchFixture).ADE_SWITCH_REPLY(),
      ),
    verify: () =>
      page.evaluate(() =>
        (window as unknown as SwitchFixture).ADE_SWITCH_VERIFY(),
      ),
    stop: () =>
      page.evaluate(() =>
        (window as unknown as SwitchFixture).ADE_MANAGED_EXIT(),
      ),
  };
}

async function openThresholdModeSwitch(
  page: Page,
  width: number,
  fallbackSession?: "new" | "resume",
) {
  const readAt = "2026-12-16T04:00:00Z";
  const thresholdOfferIds = [
    "019eded1-299a-7f22-a355-976debe51417",
    "019eded1-299a-7f22-a355-976debe51418",
  ] as const;
  const limit = {
    account: {
      ...accounts[0]!,
      overage: "possible",
      is_default: false,
      extra_charges: {
        source: "claude_usage",
        last_known: {
          source: "claude_usage",
          checked_at: "2026-12-16T03:54:00Z",
          overage: "possible",
        },
      },
    },
    startAccount: { ...accounts[1]!, overage: "none", is_default: true },
    readAt,
    resetsAt: "2026-12-16T09:00:00Z",
    savedRefusal: false,
    thresholdOfferIds,
    ...(fallbackSession ? { fallbackSession } : {}),
  } satisfies StoppedLimit;
  await page.clock.setFixedTime(new Date(readAt));
  await open(
    page,
    width,
    "ru",
    false,
    false,
    [],
    false,
    false,
    undefined,
    limit,
  );
  await expect(
    page.getByRole("textbox", { name: "Сообщение агенту" }),
  ).toBeVisible();
  return { limit, fixture: switchFixture(page) };
}

test("ADE-1170 stopped Dialogue names its account and asks before continuing in Terminal", async ({
  page,
}, info) => {
  const { limit, fixture } = await openThresholdModeSwitch(page, 390);
  await fixture.stop();
  await fixture.defer();
  const source = await fixture.terminal();
  expect(source.agent?.gate_stop).toMatchObject({
    gate: "project_threshold",
    percent: 99,
  });
  expect(source.accounts?.[0]?.account_id).toBe(limit.account.id);
  expect(limit.startAccount.id).not.toBe(limit.account.id);

  const alternate = page
    .locator(".role-tab-header .role-tab-start-actions")
    .getByRole("button", {
      name: ru.terminal.dialogue.mode.continueTerminal,
      exact: true,
    });
  const launchWords = ru.core.launchAccount;
  await expect(alternate).toBeEnabled();
  await expect(alternate).toHaveAccessibleDescription(
    new RegExp(launchWords.overagePossible(limit.account.label)),
  );
  await expect(alternate).not.toHaveAccessibleDescription(
    new RegExp(limit.startAccount.label),
  );

  const dialog = page.getByRole("dialog", {
    name: `Аккаунт «${limit.account.label}» использовал 99 % лимита.`,
  });
  const cancel = dialog.getByRole("button", {
    name: launchWords.fullLimit.cancel,
    exact: true,
  });
  const request = {
    role_id: source.agent?.role_id,
    expect_generation: source.generation,
    session: "resume",
    managed: false,
    expect_account_id: limit.account.id,
  };
  const callsBefore = (await fixture.thresholdCalls()).length;
  const pressCalls = () =>
    fixture.thresholdCalls().then((calls) => calls.slice(callsBefore));
  const read = `limits:${limit.account.id}`;

  await alternate.click();
  await expect.poll(fixture.relaunches).toEqual([request]);
  await expect.poll(pressCalls).toEqual([read, "offer"]);
  await expect(dialog).toHaveCount(1);
  await expect(
    dialog.getByText(launchWords.overageStart, { exact: true }),
  ).toBeVisible();
  await expect(cancel).toBeFocused();
  await shot(page, {
    path: info.outputPath("ade-1170-join-mode-charge-question-ru-390.png"),
    animations: "disabled",
  });
  await cancel.click();
  await expect(dialog).toBeHidden();
  await expect(alternate).toBeEnabled();
  expect(await fixture.relaunches()).toEqual([request]);
  expect(await fixture.terminal()).toEqual(source);

  await alternate.click();
  await expect.poll(fixture.relaunches).toEqual([request, request]);
  await expect.poll(pressCalls).toEqual([read, "offer", read, "offer"]);
  await expect(dialog).toHaveCount(1);
  await expect(cancel).toBeFocused();
  expect(await fixture.terminal()).toEqual(source);
  await dialog
    .getByRole("button", { name: launchWords.fullLimit.resume, exact: true })
    .click();
  const confirmed = {
    ...request,
    by_plan: false,
    confirm_unknown_limit: {
      offer_id: limit.thresholdOfferIds[1],
      confirm_extra_charge: true,
    },
  };
  const requests = [request, request, confirmed];
  await expect.poll(fixture.relaunches).toEqual(requests);
  await expect.poll(pressCalls).toEqual([read, "offer", read, "offer", "yes"]);
  await fixture.complete();
  await expect(dialog).toBeHidden();
  await expect(page.locator(".role-view-terminal")).toBeVisible();
  const verifying = page.getByText(ru.terminal.dialogue.mode.verifying, {
    exact: true,
  });
  await expect(verifying).toBeVisible();
  await fixture.verify();
  await expect(verifying).toBeHidden();
  const successor = await fixture.terminal();
  expect(successor).toMatchObject({
    id: source.id,
    generation: source.generation + 1,
    accounts: source.accounts,
    agent: {
      session: { id: source.agent?.session.id, verification: "verified" },
    },
  });
  expect(successor.agent?.notes).not.toContain("managed_dialogue");
  expect(await fixture.relaunches()).toEqual(requests);
  await shot(page, {
    path: info.outputPath("ade-1170-join-mode-resumed-ru-390.png"),
    animations: "disabled",
  });
});

test("ADE-1170 a running Dialogue switch keeps the account out of its request", async ({
  page,
}) => {
  const { fixture } = await openThresholdModeSwitch(page, 1200);
  const source = await fixture.terminal();
  await expect.poll(fixture.reads).toBeGreaterThan(0);
  await fixture.activity("running");
  const header = page.locator(".dialogue-head");
  await header
    .getByRole("button", {
      name: ru.terminal.dialogue.mode.back,
      exact: true,
    })
    .click();
  await expect(
    header.getByRole("button", { name: ru.terminal.dialogue.mode.cancel }),
  ).toBeVisible();
  expect(await fixture.relaunches()).toEqual([]);
  await fixture.activity("waiting_input");
  await expect(page.locator(".role-view-terminal")).toBeVisible();
  const [request] = await fixture.relaunches();
  expect(await fixture.relaunches()).toEqual([
    {
      role_id: source.agent?.role_id,
      expect_generation: source.generation,
      session: "resume",
      managed: false,
      wait_ms: expect.any(Number),
    },
  ]);
  expect(request?.wait_ms).toBeGreaterThan(0);
  expect(request?.wait_ms).toBeLessThanOrEqual(5000);
});

test("ADE-1170 a refused threshold Dialogue names its source only when the terminal fallback resumes", async ({
  page,
  context,
}) => {
  for (const session of ["new", "resume"] as const) {
    const scene = session === "new" ? page : await context.newPage();
    const { limit, fixture } = await openThresholdModeSwitch(
      scene,
      390,
      session,
    );
    await fixture.stop();
    const source = await fixture.terminal();
    const header = scene.locator(".role-tab-header");
    const actions = header.locator(".role-tab-start-actions");
    const primary = actions.getByRole("button", {
      name: ru.terminal.role.resume,
      exact: true,
    });
    const alternate = actions.getByRole("button", {
      name: ru.terminal.dialogue.mode.continueTerminal,
      exact: true,
    });
    const sourceCost = new RegExp(
      ru.core.launchAccount.overagePossible(limit.account.label),
    );
    await expect(primary).toHaveAccessibleDescription(sourceCost);
    await expect(alternate).toHaveAccessibleDescription(sourceCost);
    await primary.click();
    const request = {
      role_id: source.agent?.role_id,
      expect_generation: source.generation,
      session: "resume",
      expect_account_id: limit.account.id,
    };
    await expect.poll(fixture.relaunches).toEqual([request]);
    await scene.evaluate(
      (canResume) =>
        (
          window as unknown as {
            ADE_MANAGED_REFUSE(
              reason: "client_version",
              terminalResumeSupported: boolean,
            ): void;
          }
        ).ADE_MANAGED_REFUSE("client_version", canResume),
      session === "resume",
    );

    // The refusal leaves one Terminal fallback. There are no two payer descriptions to compare.
    await expect(alternate).toHaveCount(0);
    const words = ru.terminal.dialogue.composer;
    const fallback = header.locator(".managed-notice").getByRole("button", {
      name: session === "resume" ? words.runInTerminal : words.newInTerminal,
      exact: true,
    });
    await expect(fallback).toBeEnabled();
    await fallback.click();

    if (session === "new") {
      await expect.poll(fixture.relaunches).toEqual([
        request,
        {
          role_id: request.role_id,
          expect_generation: request.expect_generation,
          session: "new",
          managed: false,
        },
      ]);
      await expect(scene.locator(".role-view-terminal")).toBeVisible();
      const successor = await fixture.terminal();
      expect(successor.generation).toBe(source.generation + 1);
      expect(successor.accounts?.[0]?.account_id).toBe(limit.startAccount.id);
      expect(successor.agent?.session.id).not.toBe(source.agent?.session.id);
    } else {
      await expect
        .poll(fixture.relaunches)
        .toEqual([request, { ...request, managed: false }]);
      const dialog = scene.getByRole("dialog", {
        name: `Аккаунт «${limit.account.label}» использовал 99 % лимита.`,
      });
      await expect(
        dialog.getByText(ru.core.launchAccount.overageStart, { exact: true }),
      ).toBeVisible();
      await dialog
        .getByRole("button", {
          name: ru.core.launchAccount.fullLimit.cancel,
          exact: true,
        })
        .click();
      await expect(dialog).toBeHidden();
      expect(await fixture.terminal()).toEqual(source);
    }
  }
});

test("ADE-1171 waits in the page and can cancel before sending", async ({
  page,
}) => {
  await open(page, 1200, "en");
  const fixture = switchFixture(page);
  await expect.poll(fixture.reads).toBeGreaterThan(0);
  await fixture.activity("running");
  const header = page.locator(".dialogue-head");
  const back = header.getByRole("button", {
    name: "Back to terminal",
    exact: true,
  });
  await back.click();
  await expect(header.getByRole("status")).toHaveText(
    "Switches when the agent finishes its turn",
  );
  const before = await fixture.reads();
  await expect.poll(fixture.reads).toBeGreaterThan(before);
  expect(
    await fixture.relaunches(),
    "working agent must receive no relaunch",
  ).toEqual([]);

  const cancel = header.getByRole("button", {
    name: "Cancel switch",
    exact: true,
  });
  await cancel.click();
  await expect(cancel).toBeHidden();
  await expect(back).toBeEnabled();
  await fixture.activity("waiting_input");
  const afterCancel = await fixture.reads();
  await expect.poll(fixture.reads).toBeGreaterThanOrEqual(afterCancel + 2);
  expect(await fixture.status()).toMatchObject({
    online: true,
    current: null,
    queued: 0,
  });
  await expect(
    page.getByRole("textbox", { name: "Message to agent" }),
  ).toBeVisible();
  expect(
    await fixture.relaunches(),
    "cancelled switch must stay cancelled after idle",
  ).toEqual([]);

  await fixture.activity("running");
  await back.click();
  await expect(header.getByRole("status")).toHaveText(
    "Switches when the agent finishes its turn",
  );
  expect(await fixture.relaunches()).toEqual([]);
  await fixture.activity("waiting_input");
  await expect(page.locator(".role-view-terminal")).toBeVisible();
  const requests = await fixture.relaunches();
  expect(requests).toHaveLength(1);
  expect(requests[0]).toMatchObject({ session: "resume", managed: false });
  expect(requests[0]?.wait_ms).toBeGreaterThan(0);
  expect(requests[0]?.wait_ms).toBeLessThanOrEqual(5000);
});

test("ADE-1171 drains sendable messages in Dialogue before switching", async ({
  page,
}) => {
  const id = "01a254bc-f780-7000-8000-5eed00000009";
  await open(page, 1200, "en", false, false, [
    { id, text: "Check the fixtures.", held: false },
  ]);
  const fixture = switchFixture(page);
  await expect.poll(fixture.status).toMatchObject({
    online: true,
    current: null,
    queued: 1,
    waiting: [{ id }],
  });
  expect(
    await fixture.status(),
    "the sendable row has no rate-limit hold",
  ).not.toHaveProperty("hold");
  await fixture.activity("waiting_input");
  const header = page.locator(".dialogue-head");
  await expect(
    header.getByText("Queued messages go out first, then the terminal opens.", {
      exact: true,
    }),
    "the queue policy is visible before the press",
  ).toBeVisible();
  await header
    .getByRole("button", { name: "Back to terminal", exact: true })
    .click();
  const queued = await fixture.reads();
  await expect.poll(fixture.reads).toBeGreaterThan(queued);
  expect(await fixture.relaunches(), "a sendable message still waits").toEqual(
    [],
  );

  await fixture.activity("running", id);
  await expect.poll(fixture.status).toMatchObject({
    current: { id, state: "running" },
    queued: 0,
  });
  expect(await fixture.status()).not.toHaveProperty("hold");
  expect(
    await fixture.relaunches(),
    "the formerly queued turn is still running",
  ).toEqual([]);

  await fixture.activity("waiting_input");
  await expect(page.locator(".role-view-terminal")).toBeVisible();
  const requests = await fixture.relaunches();
  expect(requests).toHaveLength(1);
  expect(requests[0]).toMatchObject({ session: "resume", managed: false });
  expect(requests[0]?.wait_ms).toBeGreaterThan(0);
  expect(requests[0]?.wait_ms).toBeLessThanOrEqual(5000);
});

test("ADE-1171 a limit-held message stays parked when the terminal opens", async ({
  page,
}) => {
  const id = "01a254bc-f780-7000-8000-5eed00000012";
  const message = "Keep this message for Dialogue.";
  await open(page, 390, "en", false, false, [
    { id, text: message, held: true },
  ]);
  const fixture = switchFixture(page);
  await fixture.defer();
  await fixture.activity("at_limit");
  await expect.poll(fixture.status).toMatchObject({
    online: true,
    current: null,
    queued: 1,
    waiting: [{ id, text: message }],
    hold: { until: expect.any(String) },
  });
  const heldUntil = (await fixture.status())?.hold?.until;
  expect(
    Date.parse(heldUntil ?? ""),
    "the fixture limit is still active",
  ).toBeGreaterThan(Date.now());
  const header = page.locator(".dialogue-head");
  await expect(
    header.getByText(
      "Messages held by the limit stay in Dialogue. They won’t be sent to the terminal.",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(
    header.getByText("Queued messages go out first, then the terminal opens.", {
      exact: true,
    }),
  ).toBeHidden();
  await header
    .getByRole("button", { name: "Back to terminal", exact: true })
    .click();
  await expect.poll(fixture.relaunches).toEqual([
    expect.objectContaining({
      session: "resume",
      managed: false,
      wait_ms: expect.any(Number),
    }),
  ]);
  const held = await fixture.status();
  expect(held).toMatchObject({
    queued: 1,
    current: null,
    waiting: [{ id }],
    hold: { until: expect.any(String) },
  });
  expect((await fixture.relaunches())[0]?.wait_ms).toBeGreaterThan(0);
  expect((await fixture.relaunches())[0]?.wait_ms).toBeLessThanOrEqual(5000);
  await fixture.complete();
  await expect(page.locator(".role-view-terminal")).toBeVisible();
  await expect.poll(fixture.status).toMatchObject({
    online: false,
    queued: 0,
    waiting: [{ id, text: message, previous: true }],
  });
  const previous = page.locator(".previous-messages");
  await previous.locator("summary").click();
  await expect(previous.getByText(message, { exact: true })).toBeVisible();
  expect(await fixture.relaunches()).toHaveLength(1);
});

test("ADE-1171 a limit with an empty queue can return to the terminal", async ({
  page,
}) => {
  await open(page, 390, "en");
  const fixture = switchFixture(page);
  const source = await fixture.terminal();
  await fixture.defer();
  await fixture.activity("at_limit");
  await expect.poll(fixture.status).toMatchObject({
    online: true,
    current: null,
    queued: 0,
    approval: null,
  });
  expect((await fixture.terminal()).agent?.state).toBe("at_limit");
  expect((await fixture.terminal()).agent?.idle_confirmed_at).toBeNull();
  expect((await fixture.status())?.waiting ?? []).toEqual([]);
  await page
    .locator(".dialogue-head")
    .getByRole("button", { name: "Back to terminal", exact: true })
    .click();
  await expect.poll(fixture.relaunches).toEqual([
    expect.objectContaining({
      role_id: source.agent?.role_id,
      expect_generation: source.generation,
      session: "resume",
      managed: false,
    }),
  ]);
  const request = (await fixture.relaunches())[0];
  expect(request?.wait_ms).toBeGreaterThan(0);
  expect(request?.wait_ms).toBeLessThanOrEqual(5000);
  await fixture.complete();
  await expect(page.locator(".role-view-terminal")).toBeVisible();
  await fixture.verify();
  expect((await fixture.terminal()).agent?.session).toMatchObject({
    id: source.agent?.session.id,
    verification: "verified",
  });
  expect(await fixture.relaunches()).toEqual([request]);
});

for (const answer of ["resume", "cancel"] as const) {
  test(
    `ADE-1171 ${answer} the unknown-limit offer when returning from an empty Dialogue`,
    { tag: "@webkit" },
    async ({ page }) => {
      const offer = {
        offerId: "01a254bc-f780-7000-8000-5eed00000018",
        accountName: "Рабочая подписка",
      };
      await open(page, 390, "ru", false, false, [], false, false, offer);
      const fixture = switchFixture(page);
      const source = await fixture.terminal();
      const accountId = source.accounts?.[0]?.account_id;
      if (!accountId || !source.agent?.session.id)
        throw new Error("Missing verified Claude account or session");
      await fixture.defer();
      await fixture.activity("at_limit");
      await expect.poll(fixture.status).toMatchObject({
        online: true,
        current: null,
        queued: 0,
        approval: null,
      });
      expect((await fixture.status())?.waiting ?? []).toEqual([]);
      expect((await fixture.terminal()).agent?.state).toBe("at_limit");

      const header = page.locator(".dialogue-head");
      const back = header.getByRole("button", {
        name: ru.terminal.dialogue.mode.back,
        exact: true,
      });
      const text = ru.core.launchAccount.fullLimit;
      const dialog = page.getByRole("dialog", {
        name: text.unknown(offer.accountName),
      });
      const cancel = dialog.getByRole("button", {
        name: text.cancel,
        exact: true,
      });
      await back.click();
      await expect(dialog.getByText(text.resumeQuestion)).toBeVisible();
      await expect(cancel).toBeFocused();
      await expect(
        dialog.getByText(ru.core.launchAccount.overageStart, { exact: true }),
      ).toBeHidden();
      const before = await fixture.relaunches();
      expect(before).toHaveLength(1);
      const first = before[0];
      expect(first).toMatchObject({
        role_id: source.agent.role_id,
        expect_generation: source.generation,
        session: "resume",
        managed: false,
      });
      expect(first?.wait_ms).toBeGreaterThan(0);
      expect(first?.wait_ms).toBeLessThanOrEqual(5000);
      expect(first).not.toHaveProperty("confirm_unknown_limit");
      expect(await fixture.terminal()).toMatchObject({
        id: source.id,
        generation: source.generation,
        state: "running",
      });

      if (answer === "cancel") {
        await cancel.click();
        await expect(dialog).toBeHidden();
        await expect(
          page.getByRole("textbox", { name: "Сообщение агенту" }),
        ).toBeVisible();
        await expect(back).toBeVisible();
        await expect(back).toBeEnabled();
        await expect(page.locator(".role-view-terminal")).toBeHidden();
        expect(await fixture.terminal()).toMatchObject({
          id: source.id,
          generation: source.generation,
          agent: {
            state: "at_limit",
            session: { id: source.agent.session.id },
          },
        });
        expect(await fixture.relaunches()).toEqual([first]);
        return;
      }

      await dialog
        .getByRole("button", { name: text.resume, exact: true })
        .click();
      const retry = {
        ...first,
        by_plan: false,
        expect_account_id: accountId,
        confirm_unknown_limit: { offer_id: offer.offerId },
      };
      await expect.poll(fixture.relaunches).toEqual([first, retry]);
      await fixture.complete();
      await expect(dialog).toBeHidden();
      await expect(page.locator(".role-view-terminal")).toBeVisible();
      await fixture.verify();
      expect(await fixture.terminal()).toMatchObject({
        id: source.id,
        generation: source.generation + 1,
        agent: {
          session: { id: source.agent.session.id, verification: "verified" },
        },
      });
      expect(await fixture.relaunches()).toEqual([first, retry]);
    },
  );
}

for (const retry of [false, true]) {
  test(`ADE-1171 ${retry ? "retry" : "terminal fallback"} uses the view at the new press`, async ({
    page,
  }) => {
    await open(page, 390, "en");
    const fixture = switchFixture(page);
    await page
      .locator(".dialogue-head")
      .getByRole("button", { name: "Back to terminal", exact: true })
      .click();
    await expect(page.locator(".role-view-terminal")).toBeVisible();
    await fixture.stop();
    const source = await fixture.terminal();
    await page
      .locator(".role-view-terminal")
      .getByRole("button", { name: "Continue in Dialogue", exact: true })
      .click();
    await expect.poll(fixture.relaunches).toHaveLength(2);
    const reason = retry ? "package_unavailable" : "client_version";
    await page.evaluate<void, typeof reason>(
      (reason) =>
        (
          window as unknown as {
            ADE_MANAGED_REFUSE: (
              reason: "package_unavailable" | "client_version",
            ) => void;
          }
        ).ADE_MANAGED_REFUSE(reason),
      reason,
    );
    const role = page.locator(".role-tab-header");
    const recovery = role.getByRole("button", {
      name: retry ? "Retry" : "Run in terminal",
      exact: true,
    });
    await expect(recovery).toBeEnabled();
    await role
      .locator(".role-views")
      .getByRole("button", { name: "Dialogue", exact: true })
      .click();
    await expect(page.locator(".role-view-dialogue")).toBeVisible();
    await expect(page.locator(".role-view-terminal")).toBeHidden();
    if (retry) await fixture.defer();
    await recovery.click();
    await expect.poll(fixture.relaunches).toHaveLength(3);
    const requests = await fixture.relaunches();
    expect(requests[2]).toEqual({ ...requests[1], managed: retry });
    if (retry) await fixture.complete();
    await expect(
      page.getByText("Checking that the same session opened", { exact: true }),
    ).toBeVisible();
    if (!retry) await expect(page.locator(".role-view-terminal")).toBeVisible();
    await fixture.verify();
    expect(await fixture.terminal()).toMatchObject({
      id: source.id,
      generation: source.generation + 1,
      agent: {
        session: { id: source.agent?.session.id, verification: "verified" },
      },
    });
    expect(await fixture.relaunches()).toEqual(requests);
  });
}

test(
  "ADE-1171 opening Letters cancels a switch still waiting in Dialogue",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(page, 390, "en");
    const fixture = switchFixture(page);
    await fixture.activity("running");
    await expect.poll(fixture.status).toMatchObject({
      online: true,
      current: { state: "running" },
    });
    const header = page.locator(".dialogue-head");
    const back = header.getByRole("button", {
      name: "Back to terminal",
      exact: true,
    });
    await back.click();
    await expect(header.getByRole("status")).toHaveText(
      "Switches when the agent finishes its turn",
    );
    expect(await fixture.relaunches()).toEqual([]);

    const letters = page.getByRole("button", { name: "Letters", exact: true });
    const view = page.getByRole("region", { name: "Letters" });
    await expect(letters).toHaveCount(1);
    await letters.click();
    await expect(view).toBeVisible();
    await expect(letters).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".role-view-terminal")).toBeHidden();
    await expect(header).toBeHidden();

    await fixture.activity("waiting_input");
    await page
      .locator(".terminal-head .role-views")
      .getByRole("button", { name: "Dialogue", exact: true })
      .click();
    await expect(view).toBeHidden();
    await expect.poll(fixture.status).toMatchObject({
      online: true,
      current: null,
      queued: 0,
    });
    await expect(back).toBeEnabled();
    await expect(
      header.getByRole("button", { name: "Cancel switch", exact: true }),
    ).toBeHidden();
    expect(await fixture.relaunches()).toEqual([]);
  },
);

test(
  "ADE-1171 an admitted switch verifies behind Letters and leaves it selected",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(page, 390, "en");
    const fixture = switchFixture(page);
    await fixture.defer(true);
    const source = await fixture.terminal();
    await expect.poll(fixture.status).toMatchObject({
      online: true,
      current: null,
      queued: 0,
    });
    await page
      .locator(".dialogue-head")
      .getByRole("button", { name: "Back to terminal", exact: true })
      .click();
    await expect.poll(fixture.relaunches).toEqual([
      expect.objectContaining({
        role_id: source.agent?.role_id,
        expect_generation: source.generation,
        session: "resume",
        managed: false,
      }),
    ]);
    const progress = page.locator(".project-terminals .core-progress");
    await expect(progress).toContainText("relaunching");

    const letters = page.getByRole("button", { name: "Letters", exact: true });
    const view = page.getByRole("region", { name: "Letters" });
    await expect(letters).toHaveCount(1);
    await letters.click();
    await expect(view).toBeVisible();

    const checking = page.getByText("Checking that the same session opened", {
      exact: true,
    });
    await fixture.complete(true);
    await expect(checking).toBeVisible();
    await expect(view).toBeVisible();
    await expect(page.locator(".role-view-terminal")).toBeHidden();
    await fixture.verify();
    await expect(checking).toBeHidden();
    await expect(progress).toBeVisible();

    await fixture.reply();
    await expect(progress).toBeHidden();
    await expect(view).toBeVisible();
    await expect(letters).toHaveCount(1);
    await expect(letters).toHaveAttribute("aria-pressed", "true");
    await expect(page.locator(".role-view-terminal")).toBeHidden();
    await expect(page.locator(".role-view-dialogue")).toBeHidden();
    expect(await fixture.terminal()).toMatchObject({
      id: source.id,
      generation: source.generation + 1,
      agent: {
        session: { id: source.agent?.session.id, verification: "verified" },
      },
    });
    expect(await fixture.relaunches()).toHaveLength(1);
  },
);

test(
  "ADE-1171 stopped Solo shows Terminal during its resume",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(page, 390, "en", false, false, [], false, true);
    const fixture = switchFixture(page);
    await fixture.stop();
    await fixture.defer();
    const source = await fixture.terminal();
    await page
      .locator(".single-agent .role-tab-header")
      .getByRole("button", { name: "Continue in terminal", exact: true })
      .click();
    await expect.poll(fixture.relaunches).toEqual([
      expect.objectContaining({
        role_id: source.agent?.role_id,
        expect_generation: source.generation,
        session: "resume",
        managed: false,
      }),
    ]);
    const terminal = page.locator(".role-view-terminal");
    await expect(terminal.locator(".stopped-role")).toBeVisible();
    await expect(page.locator(".role-view-dialogue")).toBeHidden();
    await expect(
      page.getByRole("button", { name: "Letters", exact: true }),
    ).toHaveCount(0);
    expect((await fixture.relaunches())[0]?.wait_ms).toBeUndefined();

    const checking = page.getByText("Checking that the same session opened", {
      exact: true,
    });
    await fixture.complete();
    await expect(checking).toBeVisible();
    await fixture.verify();
    await expect(checking).toBeHidden();
    await expect(terminal).toBeVisible();
    await expect(terminal.locator(".stopped-role")).toBeHidden();
    expect(await fixture.terminal()).toMatchObject({
      id: source.id,
      generation: source.generation + 1,
      agent: {
        session: { id: source.agent?.session.id, verification: "verified" },
      },
    });
    expect(await fixture.relaunches()).toHaveLength(1);
  },
);

test("ADE-1171 a refused stopped Solo terminal resume stays on its terminal", async ({
  page,
}) => {
  await open(page, 390, "en", false, false, [], false, true);
  const fixture = switchFixture(page);
  await fixture.stop();
  const source = await fixture.terminal();
  await page.evaluate(() =>
    (
      window as unknown as { ADE_REFUSE_TERMINAL_RELAUNCH: () => void }
    ).ADE_REFUSE_TERMINAL_RELAUNCH(),
  );
  await page
    .locator(".role-tab-header:visible")
    .getByRole("button", { name: "Continue in terminal", exact: true })
    .click();
  await expect.poll(fixture.relaunches).toEqual([
    expect.objectContaining({
      role_id: source.agent?.role_id,
      expect_generation: source.generation,
      session: "resume",
      managed: false,
    }),
  ]);
  await expect(
    page.locator(".role-view-terminal .stopped-answer"),
  ).toBeVisible();
  await expect(page.locator(".role-view-dialogue")).toBeHidden();
  expect(await fixture.terminal()).toEqual(source);
  expect((await fixture.relaunches())[0]?.wait_ms).toBeUndefined();
});

test("ADE-1171 two round trips send one resume for each mode press", async ({
  page,
}) => {
  await open(page, 390, "en");
  const fixture = switchFixture(page);
  await fixture.defer();
  const source = await fixture.terminal();
  const role = source.agent?.role_id;
  const session = source.agent?.session.id;
  expect(role).toBeTruthy();
  expect(session).toBeTruthy();
  const requests: unknown[] = [];

  for (const [index, managed] of [false, true, false, true].entries()) {
    const generation = source.generation + index;
    const button = managed
      ? page
          .locator(".stopped-role")
          .getByRole("button", { name: "Continue in Dialogue", exact: true })
      : page
          .locator(".dialogue-head")
          .getByRole("button", { name: "Back to terminal", exact: true });
    if (managed) await fixture.stop();
    else await fixture.activity("waiting_input");

    await button.click();
    requests.push(
      expect.objectContaining({
        role_id: role,
        expect_generation: generation,
        session: "resume",
        managed,
      }),
    );
    await expect.poll(fixture.relaunches).toEqual(requests);
    await expect(button).toBeDisabled();

    // The request remains unanswered while both the header and the menu show it is busy.
    await page.locator(".role-tab-more").click();
    const menu = page.locator(".role-tab-menu:not([hidden])");
    await expect(
      menu.getByRole("button", {
        name: managed ? "Continue in Dialogue" : "Back to terminal",
        exact: true,
      }),
    ).toBeDisabled();
    if (!managed) {
      const before = await fixture.reads();
      await expect.poll(fixture.reads).toBeGreaterThan(before);
    }
    await page.keyboard.press("Escape");
    await expect(menu).toBeHidden();
    expect(await fixture.terminal()).toMatchObject({
      id: source.id,
      generation,
    });
    expect(await fixture.relaunches()).toEqual(requests);
    const request = (await fixture.relaunches())[index];
    if (managed) expect(request?.wait_ms).toBeUndefined();
    else {
      expect(request?.wait_ms).toBeGreaterThan(0);
      expect(request?.wait_ms).toBeLessThanOrEqual(5000);
    }

    const holdReply = index >= 2;
    await fixture.complete(holdReply);
    if (managed)
      await expect(
        page.getByRole("textbox", { name: "Message to agent" }),
      ).toBeVisible();
    else await expect(page.locator(".role-view-terminal")).toBeVisible();
    await expect(
      page.getByText("Checking that the same session opened", { exact: true }),
    ).toBeVisible();
    expect(await fixture.terminal()).toMatchObject({
      id: source.id,
      generation: generation + 1,
      agent: { session: { id: session, verification: "pending" } },
    });
    if (holdReply) {
      expect(await fixture.relaunches()).toEqual(requests);
      await fixture.reply();
    }
    await fixture.verify();
    await expect(
      page.getByText("Checking that the same session opened", { exact: true }),
    ).toBeHidden();
    const resumed = await fixture.terminal();
    expect(resumed.agent?.session).toMatchObject({
      id: session,
      verification: "verified",
    });
    expect(resumed.agent?.notes.includes("managed_dialogue")).toBe(managed);
    if (managed) {
      const after = await fixture.reads();
      await expect.poll(fixture.reads).toBeGreaterThan(after);
    }
    expect(await fixture.relaunches()).toEqual(requests);
  }
});

test("ADE-1171 the palette resumes either mode from Overview", async ({
  page,
}) => {
  await open(page, 1200, "en");
  const fixture = switchFixture(page);
  await fixture.defer();
  const source = await fixture.terminal();
  const requests: unknown[] = [];

  for (const [index, managed] of [false, true].entries()) {
    if (managed) await fixture.stop();
    else await fixture.activity("waiting_input");
    await page.getByRole("tab", { name: "Overview", exact: true }).click();
    await page.getByRole("button", { name: "Command palette" }).click();
    const palette = page.getByRole("dialog", { name: "Command palette" });
    const label = managed ? "Continue in Dialogue" : "Back to terminal";
    await palette.getByRole("combobox").fill(label);
    const command = palette.getByRole("option", { name: label, exact: true });
    await command.click();
    await command.filter({ hasText: "Development" }).click();
    await expect(palette).toBeHidden();
    requests.push(
      expect.objectContaining({
        role_id: source.agent?.role_id,
        expect_generation: source.generation + index,
        session: "resume",
        managed,
      }),
    );
    await expect.poll(fixture.relaunches).toEqual(requests);
    await fixture.complete();
    if (managed)
      await expect(
        page.getByRole("textbox", { name: "Message to agent" }),
      ).toBeVisible();
    else await expect(page.locator(".role-view-terminal")).toBeVisible();
    await fixture.verify();
    await expect(
      page.getByText("Checking that the same session opened", { exact: true }),
    ).toBeHidden();
    expect(await fixture.relaunches()).toEqual(requests);
  }
});

test("ADE-1171 a refused terminal resume leaves the Dialogue and a retry", async ({
  page,
}) => {
  await open(page, 390, "en");
  const field = page.getByRole("textbox", { name: "Message to agent" });
  await field.fill("Keep this draft.");
  await page.evaluate(() =>
    (
      window as unknown as {
        ADE_REFUSE_TERMINAL_RELAUNCH: () => void;
      }
    ).ADE_REFUSE_TERMINAL_RELAUNCH(),
  );
  const back = page
    .locator(".dialogue-head")
    .getByRole("button", { name: "Back to terminal", exact: true });
  await back.click();
  await expect(field).toHaveValue("Keep this draft.");
  await expect(back).toBeEnabled();
  await back.click();
  await expect(page.locator(".role-view-terminal")).toBeVisible();
});

for (const locale of ["ru", "en"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test(`managed dialogue at ${width}px (${locale})`, async ({
      page,
      browserName,
    }, info) => {
      await open(page, width, locale);
      const draft = page.getByRole("textbox", {
        name: locale === "ru" ? "Сообщение агенту" : "Message to agent",
      });
      await expect(draft).toBeVisible();
      if (width > 390) {
        await expect(
          page.getByRole("navigation", {
            name: locale === "ru" ? "Проекты" : "Projects",
          }),
        ).toBeVisible();
      }
      const draftText =
        locale === "ru"
          ? "Сверь вывод последнего запуска."
          : "Compare the output of the last run.";
      await draft.fill(draftText);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`managed-dialogue-${locale}-${width}.png`),
        animations: "disabled",
      });

      await page.evaluate(() =>
        (
          window as unknown as { ADE_MANAGED_EXIT: () => void }
        ).ADE_MANAGED_EXIT(),
      );
      const fixture = switchFixture(page);
      const source = await fixture.terminal();
      const role = page.locator(".role-tab-header");
      const start = role.getByRole("button", {
        name: locale === "ru" ? "Запустить" : "Start",
        exact: true,
      });
      const refuse = (reason: "package_unavailable" | "client_version") =>
        page.evaluate(
          (value) =>
            (
              window as unknown as {
                ADE_MANAGED_REFUSE: (why: typeof value) => void;
              }
            ).ADE_MANAGED_REFUSE(value),
          reason,
        );
      const relaunches = () =>
        page.evaluate(
          () =>
            (
              window as unknown as {
                ADE_MANAGED_RELAUNCHES: Args<"agent.relaunch">[];
              }
            ).ADE_MANAGED_RELAUNCHES,
        );
      const capture = async (state: string) => {
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(`managed-${state}-${locale}-${width}.png`),
          animations: "disabled",
        });
      };
      await start.click();
      const preparing = role.getByRole("status").filter({
        hasText:
          locale === "ru"
            ? "Готовим Claude Code для диалога"
            : "Preparing Claude Code for Dialogue",
      });
      await expect(preparing).toBeVisible();
      await preparing.scrollIntoViewIfNeeded();
      await capture("fetch-in-progress");
      await expect.poll(relaunches).toHaveLength(1);
      await refuse("package_unavailable");
      const fetchFailed = role.getByRole("alert").filter({
        hasText:
          locale === "ru"
            ? "adehq не удалось загрузить или проверить свою копию Claude Code"
            : "adehq could not download or verify its copy of Claude Code",
      });
      const fetchFallback = fetchFailed.getByRole("button", {
        name: locale === "ru" ? "Запустить в терминале" : "Run in terminal",
      });
      await expect(fetchFallback).toBeEnabled();
      await fetchFailed.scrollIntoViewIfNeeded();
      await capture("fetch-failed");
      // Both terminal entries explain the fallback, and the notice offers a retry.
      const terminalDescription =
        locale === "ru"
          ? "Копия Claude Code для диалога не готова: агент запустится в терминале."
          : "The Claude Code copy for Dialogue is not ready, so the agent starts in the terminal.";
      await expect(fetchFallback).toHaveAccessibleDescription(
        terminalDescription,
      );
      await expect(start).toHaveAccessibleDescription(terminalDescription);
      await fetchFailed
        .getByRole("button", {
          name: locale === "ru" ? "Повторить" : "Retry",
          exact: true,
        })
        .click();
      await expect(preparing).toBeVisible();
      await expect.poll(relaunches).toHaveLength(2);
      await refuse("client_version");
      const refusal = role.getByRole("alert").filter({
        hasText:
          locale === "ru"
            ? "Эта версия Claude Code ещё не проверена для диалога. Пока пишите агенту в терминале."
            : "This Claude Code version has not been verified for Dialogue yet. For now, you can write to the agent in the terminal.",
      });
      await expect(refusal).toBeVisible();
      const fallback = refusal.getByRole("button", {
        name: locale === "ru" ? "Запустить в терминале" : "Run in terminal",
      });
      await expect(fallback).toBeEnabled();
      await expect(refusal.getByRole("button")).toHaveCount(1);
      const [first, attempt] = await relaunches();
      expect(await relaunches()).toHaveLength(2);
      expect(first).toEqual(attempt);
      expect(attempt?.session).toBe("resume");
      expect(attempt?.managed).toBeUndefined();
      expect(attempt?.expect_generation).toBe(source.generation);
      expect(attempt?.wait_ms).toBeUndefined();
      expect(await fixture.terminal()).toEqual(source);
      await expect(draft).toHaveValue(draftText);
      await refusal.scrollIntoViewIfNeeded();
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `managed-version-fallback-${locale}-${width}.png`,
        ),
        animations: "disabled",
      });
      await fallback.click();
      await expect(refusal).toHaveCount(0);
      await expect(draft).toHaveCount(0);
      await expect(page.locator(".role-view-terminal")).toBeVisible();
      const verifying = page.getByText(
        locale === "ru"
          ? "Проверяем, что открылась та же сессия"
          : "Checking that the same session opened",
        { exact: true },
      );
      await expect(verifying).toBeVisible();
      await fixture.verify();
      await expect(verifying).toBeHidden();
      const resumed = await fixture.terminal();
      expect(resumed).toMatchObject({
        id: source.id,
        generation: source.generation + 1,
        state: "running",
        accounts: source.accounts,
        agent: {
          role_id: source.agent?.role_id,
          model: source.agent?.model,
          effort: source.agent?.effort,
          session: {
            id: source.agent?.session.id,
            resumable: true,
            verification: "verified",
          },
        },
      });
      expect(resumed.agent?.notes.includes("managed_dialogue")).toBe(false);
      expect(await relaunches()).toEqual([
        first,
        attempt,
        { ...attempt, managed: false },
      ]);

      // ADE-796: use fresh tabs for the PM's frames after the original screen checks.
      if (
        browserName === "webkit" &&
        locale === "ru" &&
        (width === 390 || width === 1440)
      ) {
        const previous = {
          id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01",
          text: "Сверь вывод последнего запуска.",
          previous: true,
        };
        const dialogue = await page.context().newPage();
        await open(dialogue, width, locale, false, false, [
          previous,
          {
            id: "1f799c76-62a4-4bdf-8005-2d18e62a4b02",
            text: "Запиши итог в отчёт.",
          },
        ]);
        await expect(dialogue.locator(".managed-waiting li")).toHaveCount(2);
        await expect(dialogue.locator(".managed-status")).toContainText(
          "18:40",
        );
        const queue = dialogue.locator(".managed-waiting");
        await expect(queue.locator("li > span")).toHaveText([
          "Запиши итог в отчёт.",
          previous.text,
        ]);
        await expect(
          queue.locator("li[data-previous] .managed-previous"),
        ).toHaveCount(1);
        await dialogue.evaluate(() => document.fonts.ready);
        if (width === 390) {
          await dialogue
            .locator(".managed-composer")
            .evaluate((composer) =>
              composer.scrollIntoView({ block: "center" }),
            );
        }
        await expect(queue).toBeInViewport({ ratio: 1 });
        await shot(dialogue, {
          path: info.outputPath(`ade-796-previous-ru-${width}.png`),
          animations: "disabled",
        });
        await dialogue.close();

        const terminal = await page.context().newPage();
        await open(
          terminal,
          width,
          locale,
          false,
          false,
          [
            {
              ...previous,
              text: longPreviousMessage,
            },
          ],
          true,
        );
        const list = terminal.locator(".previous-messages");
        await list
          .getByText("Неотправленные сообщения из прошлых сессий: 1")
          .click();
        await list.getByRole("button", { name: "Убрать", exact: true }).click();
        await expect(
          list.getByText(
            "Убрать сообщение из очереди? Вернуть его будет нельзя.",
          ),
        ).toBeVisible();
        await expect(
          list.getByRole("button", { name: "Отмена" }),
        ).toBeInViewport({ ratio: 1 });
        await expect(
          list.getByRole("button", { name: "Убрать сообщение" }),
        ).toBeInViewport({ ratio: 1 });
        await shot(terminal, {
          path: info.outputPath(`ade-796-terminal-ru-${width}.png`),
          animations: "disabled",
        });
        await terminal.close();
      }
    });
  }
}

// ADE-585: such a role has no stopped card and no terminal to read.
for (const locale of ["ru", "en"] as const) {
  test(`the Dialogue tells of an unreported session at every width (${locale})`, async ({
    page,
  }, info) => {
    await open(page, 390, locale);
    await expect(
      page.getByRole("textbox", {
        name: locale === "ru" ? "Сообщение агенту" : "Message to agent",
      }),
    ).toBeVisible();
    await page.evaluate(() =>
      (
        window as unknown as {
          ADE_MANAGED_EXIT: (notes: Common_AdapterNote[]) => void;
        }
      ).ADE_MANAGED_EXIT(["ended_unreported"]),
    );
    const line = page
      .locator(".role-view-dialogue")
      .getByText(
        locale === "ru"
          ? "Новая сессия закончилась раньше, чем агент прислал первый отчёт. Роль вернулась к прежней сессии. Агент мог поработать над сообщением, с которым его запустили. Проверьте, что уже сделано, прежде чем отправлять сообщение снова."
          : "The new session ended before the agent sent its first report. The role is back at its earlier session. The agent may have worked on the message it was started with. Check what is already done before you send the message again.",
        { exact: true },
      );
    for (const width of [390, 1024, 1200, 1440]) {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await expect(line).toBeVisible();
      await expect(line).toHaveCount(1);
      await line.scrollIntoViewIfNeeded();
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`ade-585-managed-${locale}-${width}.png`),
        animations: "disabled",
      });
    }
  });
}

// ADE-1008: «Запустить» is off while the copy is downloaded, and «Запустить в
// терминале» beside it sends one terminal launch at once (ADE-266 review B11);
// the managed launch that then loses the generation shows nothing.
/** The copy did not come, or it did and the terminal had started the agent. */
for (const end of ["package_unavailable", "generation_mismatch"] as const)
  test(
    `Start is off while the copy is downloaded and Run in terminal sends one terminal launch, then ${end}`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await open(page, 1200, "en");
      await expect(
        page.getByRole("textbox", { name: "Message to agent" }),
      ).toBeVisible();
      await page.evaluate(() =>
        (
          window as unknown as { ADE_MANAGED_EXIT: () => void }
        ).ADE_MANAGED_EXIT(),
      );
      const role = page.locator(".role-tab-header");
      const start = role.getByRole("button", { name: "Start", exact: true });
      const relaunches = () =>
        page.evaluate(
          () =>
            (
              window as unknown as {
                ADE_MANAGED_RELAUNCHES: Args<"agent.relaunch">[];
              }
            ).ADE_MANAGED_RELAUNCHES,
        );
      await start.click();
      await expect(
        role
          .getByRole("status")
          .filter({ hasText: "Preparing Claude Code for Dialogue" }),
      ).toBeVisible();
      await page.evaluate(() =>
        (
          window as unknown as { ADE_MANAGED_DOWNLOAD: (runs: boolean) => void }
        ).ADE_MANAGED_DOWNLOAD(true),
      );
      await expect.poll(relaunches).toHaveLength(1);
      const [managed] = await relaunches();
      expect(managed?.managed).toBeUndefined();
      await expect(start, "Start is off").toBeDisabled();
      await start.dispatchEvent("click");
      await role
        .getByRole("button", { name: "Run in terminal", exact: true })
        .click();
      await expect.poll(relaunches).toHaveLength(2);
      expect(await relaunches()).toEqual([
        managed,
        { ...managed, managed: false },
      ]);
      await expect(role.locator(".role-tab-state")).toHaveAttribute(
        "data-state",
        "running",
      );
      await page.evaluate((why) => {
        const core = window as unknown as {
          ADE_MANAGED_DOWNLOAD: (runs: boolean) => void;
          ADE_MANAGED_REFUSE: (why: "package_unavailable") => void;
          ADE_MANAGED_TOO_LATE: () => void;
        };
        if (why === "generation_mismatch") return core.ADE_MANAGED_TOO_LATE();
        core.ADE_MANAGED_DOWNLOAD(false);
        core.ADE_MANAGED_REFUSE(why);
      }, end);
      // The fixture answers synchronously, so a shown refusal would be on screen.
      await expect(
        page.locator(".project-terminals").getByRole("alert"),
      ).toHaveCount(0);
      const terminalLaunches = (await relaunches()).filter(
        (args) => args.managed === false,
      );
      expect(terminalLaunches).toHaveLength(1);
      expect(
        await relaunches(),
        "no second start when the download has ended",
      ).toHaveLength(2);
    },
  );

for (const label of ["Retry", "Run in terminal"]) {
  test(
    `ADE-1010 ${label} after a managed launch refusal requires a new Enter`,
    heldEnterProof,
    async ({ page }) => {
      await open(page, 1200, "en");
      await expect(
        page.getByRole("textbox", { name: "Message to agent" }),
      ).toBeVisible();
      await page.evaluate(() =>
        (
          window as unknown as { ADE_MANAGED_EXIT: () => void }
        ).ADE_MANAGED_EXIT(),
      );
      const role = page.locator(".role-tab-header");
      await role.getByRole("button", { name: "Start", exact: true }).click();
      const relaunches = () =>
        page.evaluate(
          () =>
            (
              window as unknown as {
                ADE_MANAGED_RELAUNCHES: Args<"agent.relaunch">[];
              }
            ).ADE_MANAGED_RELAUNCHES,
        );
      await expect.poll(relaunches).toHaveLength(1);
      await page.evaluate(() =>
        (
          window as unknown as {
            ADE_MANAGED_REFUSE: (reason: "package_unavailable") => void;
          }
        ).ADE_MANAGED_REFUSE("package_unavailable"),
      );
      const press = role
        .locator(".managed-notice-actions")
        .getByRole("button", { name: label, exact: true });
      await repeatEnterOn(page, press);
      expect(
        await relaunches(),
        "a repeated Enter retried the launch",
      ).toHaveLength(1);
      await press.press("Enter");
      await expect.poll(relaunches).toHaveLength(2);
    },
  );
}

test(
  "ADE-1010 allowing a managed permission requires a new Enter",
  heldEnterProof,
  async ({ page }) => {
    await open(page, 390, "en");
    await expect(
      page.getByRole("textbox", { name: "Message to agent" }),
    ).toBeVisible();
    await page.evaluate(() =>
      (
        window as unknown as { ADE_MANAGED_MAIL: () => void }
      ).ADE_MANAGED_MAIL(),
    );
    const press = page.getByRole("button", { name: "Allow once" });
    const replies = () =>
      page.evaluate(
        () =>
          (window as unknown as { ADE_MANAGED_PERMISSION_REPLIES: string[] })
            .ADE_MANAGED_PERMISSION_REPLIES,
      );
    await repeatEnterOn(page, press);
    expect(await replies(), "a repeated Enter sent a permission reply").toEqual(
      [],
    );
    await press.press("Enter");
    await expect.poll(replies).toEqual(["approval"]);
  },
);

test("a draft survives mail, a permission decision and a lost send reply", async ({
  page,
}) => {
  await open(page, 390, "en");
  const draft = page.getByRole("textbox", { name: "Message to agent" });
  await draft.fill("My unfinished draft");
  await page.evaluate(() =>
    (window as unknown as { ADE_MANAGED_MAIL: () => void }).ADE_MANAGED_MAIL(),
  );
  await expect(page.getByText("Inbox notice · Running")).toBeVisible();
  await page.getByRole("button", { name: "Allow once" }).click();
  await expect(draft).toHaveValue("My unfinished draft");
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(
    page.getByText("Send interrupted. Your draft is saved."),
  ).toBeVisible();
  await expect(draft).toHaveValue("My unfinished draft");
  await draft.fill("A new draft typed before reconnect");
  await page.reload();
  await expect(draft).toHaveValue("A new draft typed before reconnect");
  await expect(
    page.getByRole("button", { name: "Send", exact: true }),
  ).toBeEnabled();
});

test(
  "each managed agent tab owns its draft",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await open(page, 1440, "en", true);
    const draft = page.getByRole("textbox", { name: "Message to agent" });
    await draft.fill("Development draft");
    await page.getByRole("tab", { name: /Review/ }).click();
    await expect(draft).toHaveValue("");
    await draft.fill("Review draft");
    await page.getByRole("tab", { name: /Development/ }).click();
    await expect(draft).toHaveValue("Development draft");
    await page.getByRole("tab", { name: /Review/ }).click();
    await expect(draft).toHaveValue("Review draft");
  },
);

// ADE-741: a message that waits comes back from the queue, also once the agent is stopped.
test(
  "a waiting message comes back into the field and is never lost",
  { tag: "@chromium" },
  async ({ page }, info) => {
    const id = (n: number) => `1f799c76-62a4-4bdf-8005-2d18e62a4b0${n}`;
    const long = "Потом проверь, что отчёт сходится с журналом запусков.";
    await open(page, 390, "ru", false, false, [
      { id: id(1), text: "Сверь вывод последнего запуска." },
      { id: id(2), text: long, meanwhile: "lost" },
      { id: id(3), text: "Запиши итог.", meanwhile: "sent" },
    ]);
    const field = page.getByRole("textbox", { name: "Сообщение агенту" });
    const waiting = page
      .getByRole("list", { name: "Ждут отправки" })
      .getByRole("listitem");
    const remove = (n: number) =>
      waiting.nth(n).getByRole("button", { name: "Убрать из очереди" });
    await expect(waiting).toHaveCount(3);
    const held = page.getByText(
      "Лимит исчерпан. Сообщения уйдут после сброса в 18:40 или раньше, если агент перейдёт на другой аккаунт.",
      { exact: true },
    );
    await expect(held).toBeVisible();
    await expect(waiting.nth(1)).toContainText(`${long.slice(0, 40)}…`);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(390);
    await shot(page, {
      path: info.outputPath("ade-741-waiting-ru-390.png"),
      animations: "disabled",
    });

    await remove(0).click();
    await expect(field).toHaveValue("Сверь вывод последнего запуска.");
    await expect(field).toBeFocused();
    await expect(waiting).toHaveCount(2);

    await page.evaluate(() =>
      (
        window as unknown as { ADE_MANAGED_EXIT: () => void }
      ).ADE_MANAGED_EXIT(),
    );
    await expect(page.locator(".managed-status > span")).toContainText([
      "Агент остановлен.",
    ]);
    await expect(held).toHaveCount(0);
    await field.fill("Сначала это.");
    // The answer is lost once, and the window asks for the text again.
    await remove(0).click();
    await expect(field).toHaveValue(`Сначала это.\n${long}`);

    await remove(0).click();
    await expect(
      page.getByText("Сообщение уже ушло агенту, вернуть его нельзя."),
    ).toBeVisible();
    await expect(waiting).toHaveCount(0);
    await expect(field).toHaveValue(`Сначала это.\n${long}`);
  },
);

// ADE-796: the first press loses its answer. The other row is sent on its own.
test(
  "two messages from an earlier session have independent actions",
  { tag: "@chromium" },
  async ({ page }) => {
    const first = "Проверь вывод последнего запуска.";
    const second = "Сверь отчёт с журналом.";
    await open(page, 390, "ru", false, false, [
      {
        id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01",
        text: first,
        previous: true,
        meanwhile: "lost",
      },
      {
        id: "1f799c76-62a4-4bdf-8005-2d18e62a4b02",
        text: second,
        previous: true,
      },
    ]);
    const rows = page
      .getByRole("list", { name: "Ждут отправки" })
      .getByRole("listitem");
    const field = page.getByRole("textbox", { name: "Сообщение агенту" });
    await expect(rows).toHaveCount(2);
    await field.fill("Черновик");
    await rows
      .first()
      .getByRole("button", { name: "Убрать из очереди" })
      .click();
    await expect(field).toHaveValue(`Черновик\n${first}`);
    await expect(rows).toHaveCount(1);
    await rows.first().getByRole("button", { name: "Отправить" }).click();
    await expect(rows).toHaveCount(0);
    await expect(field).toHaveValue(`Черновик\n${first}`);
    expect(
      await page.evaluate(() => sessionStorage.getItem("fixture-sent-waiting")),
    ).toBe(second);
  },
);

const changedMessage = "Сообщения уже нет в очереди: его убрали или отправили.";

test(
  "a lost withdrawal survives a move before the same press gets its answer",
  { tag: "@chromium" },
  async ({ page }) => {
    const message = "Сверь отчёт с журналом.";
    await open(page, 390, "ru", false, false, [
      {
        id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01",
        text: message,
        previous: true,
        meanwhile: "lost_then_moving",
      },
    ]);
    const field = page.getByRole("textbox", { name: "Сообщение агенту" });
    await field.fill("Черновик");
    await page.getByRole("button", { name: "Убрать из очереди" }).click();
    await expect(field).toHaveValue(`Черновик\n${message}`);
  },
);

test(
  "sending a message taken elsewhere reports the changed queue",
  { tag: "@chromium" },
  async ({ page }) => {
    await open(page, 390, "ru", false, false, [
      {
        id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01",
        text: "Сверь отчёт с журналом.",
        previous: true,
        meanwhile: "sent",
      },
    ]);
    await page
      .locator(".managed-waiting")
      .getByRole("button", { name: "Отправить" })
      .click();
    await expect(
      page.getByRole("status").filter({ hasText: changedMessage }),
    ).toBeVisible();
    await expect(
      page.getByText("Отправка прервана. Черновик сохранён."),
    ).toHaveCount(0);
  },
);

test(
  "a wide waiting row shows the full line",
  { tag: "@webkit" },
  async ({ page }, info) => {
    const line = "Check the last run and compare the report with the log.";
    await open(page, 1440, "en", false, false, [
      {
        id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01",
        text: line,
        previous: true,
      },
    ]);
    const row = page.locator(".managed-waiting li > span");
    await expect(row).toHaveText(line);
    await page.evaluate(() => document.fonts.ready);
    expect(
      await row.evaluate((node) => node.scrollHeight <= node.clientHeight),
    ).toBe(true);
    await shot(page, {
      path: info.outputPath("ade-796-previous-en-1440.png"),
      animations: "disabled",
    });
  },
);

test(
  "Dialogue uses the same 24-hour clock as the limit",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(page, 1440, "en", false, false, [
      { id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01", text: "Read the report." },
    ]);
    await expect(page.locator(".role-view-dialogue time")).toHaveText("04:00");
    await expect(page.locator(".managed-status")).toContainText("18:40");
  },
);

test(
  "a terminal keeps earlier messages available to copy and remove",
  { tag: "@chromium" },
  async ({ page }) => {
    const message = "Сверь отчёт с журналом.";
    await page.addInitScript(() => {
      Object.defineProperty(navigator, "clipboard", {
        value: {
          writeText: (body: string) => sessionStorage.setItem("copied", body),
        },
      });
    });
    await open(
      page,
      390,
      "ru",
      false,
      false,
      [
        {
          id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01",
          text: message,
          previous: true,
        },
      ],
      true,
    );
    const list = page.locator(".previous-messages");
    await list
      .getByText("Неотправленные сообщения из прошлых сессий: 1")
      .click();
    await list.getByRole("button", { name: "Скопировать" }).click();
    await expect(list.getByText("Скопировано")).toBeVisible();
    expect(await page.evaluate(() => sessionStorage.getItem("copied"))).toBe(
      message,
    );
    await expect(list.getByText(message)).toBeVisible();
    await list.getByRole("button", { name: "Убрать", exact: true }).click();
    await list.getByRole("button", { name: "Убрать сообщение" }).click();
    await expect(list).toHaveCount(0);
  },
);

// ADE-823. An update of the tab is not a new session of it.
test(
  "a pending removal in the terminal stays through an update of the tab (ADE-823)",
  { tag: "@chromium" },
  async ({ page }) => {
    const message = "Сверь отчёт с журналом.";
    await open(
      page,
      390,
      "ru",
      false,
      false,
      [
        {
          id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01",
          text: message,
          previous: true,
        },
      ],
      true,
    );
    const list = page.locator(".previous-messages");
    await list
      .getByText("Неотправленные сообщения из прошлых сессий: 1")
      .click();
    await list.getByRole("button", { name: "Убрать", exact: true }).click();
    const confirm = list.getByRole("button", { name: "Убрать сообщение" });
    await expect(confirm).toBeVisible();
    await page.evaluate(() =>
      (
        window as unknown as { ADE_MANAGED_UPDATE: () => void }
      ).ADE_MANAGED_UPDATE(),
    );
    await expect(page.locator(".role-tab-state")).toHaveAttribute(
      "data-state",
      "running",
    );
    await expect(list.getByText(message)).toBeVisible();
    await expect(confirm).toBeVisible();
  },
);

async function terminalWindows(page: Page, cut: boolean) {
  const other = await page.context().newPage();
  const waiting = [
    {
      id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01",
      text: longPreviousMessage,
      previous: true,
      cut,
    },
  ];
  for (const window of [page, other]) {
    await open(window, 390, "ru", false, false, waiting, true);
    await window.locator(".previous-messages summary").click();
  }
  return other;
}

test(
  "two terminal windows confirm removal of the same last message",
  { tag: "@chromium" },
  async ({ page }) => {
    const other = await terminalWindows(page, false);
    for (const window of [page, other]) {
      await window
        .locator(".previous-messages")
        .getByRole("button", { name: "Убрать", exact: true })
        .click();
    }
    await page.getByRole("button", { name: "Убрать сообщение" }).click();
    await expect(page.locator(".previous-messages")).toHaveCount(0);
    await other.getByRole("button", { name: "Убрать сообщение" }).click();
    await expect(other.getByText(changedMessage)).toBeVisible();
    await expect(other.locator(".previous-messages")).toHaveCount(0);
    await expect(
      other.getByRole("button", { name: "Убрать сообщение" }),
    ).toHaveCount(0);
  },
);

test(
  "copying a cut message removed in another window refreshes the terminal list",
  { tag: "@chromium" },
  async ({ page }) => {
    const other = await terminalWindows(page, true);
    await page
      .locator(".previous-messages")
      .getByRole("button", { name: "Убрать", exact: true })
      .click();
    await page.getByRole("button", { name: "Убрать сообщение" }).click();
    await expect(page.locator(".previous-messages")).toHaveCount(0);
    await other
      .locator(".previous-messages")
      .getByRole("button", { name: "Скопировать" })
      .click();
    await expect(other.getByText(changedMessage)).toBeVisible();
    await expect(other.locator(".previous-messages")).toHaveCount(0);
  },
);

test(
  "the terminal shows both removal choices after a long message",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(
      page,
      390,
      "ru",
      false,
      false,
      [
        {
          id: "1f799c76-62a4-4bdf-8005-2d18e62a4b01",
          text: longPreviousMessage,
          previous: true,
        },
      ],
      true,
    );
    const list = page.locator(".previous-messages");
    await list.locator("summary").click();
    const remove = list.getByRole("button", { name: "Убрать", exact: true });
    await remove.click();
    const cancel = list.getByRole("button", { name: "Отмена" });
    const confirm = list.getByRole("button", { name: "Убрать сообщение" });
    await expect(cancel).toBeInViewport({ ratio: 1 });
    await expect(confirm).toBeInViewport({ ratio: 1 });
    await expect(cancel).toBeFocused();
    await expect(remove).toHaveCount(0);
    await expect(list.getByRole("button", { name: "Скопировать" })).toHaveCount(
      0,
    );
    await cancel.click();
    await expect(remove).toBeFocused();
  },
);

// ADE-612: a stopped role takes no message, and its Dialogue says so. A role
// that starts or runs without being online yet keeps the earlier line. The
// field looks as the window's other fields do, in both themes.
const composerLines = {
  ru: {
    waiting: "Ожидаем Claude Code",
    stopped: "Агент остановлен. Запустите его, чтобы отправить сообщение.",
    field: "Сообщение агенту",
    send: "Отправить",
    start: "Запустить",
    draft: "Сверь вывод последнего запуска.",
  },
  en: {
    waiting: "Waiting for Claude Code",
    stopped: "The agent is stopped. Start it to send a message.",
    field: "Message to agent",
    send: "Send",
    start: "Start",
    draft: "Compare the output of the last run.",
  },
} as const;

for (const theme of ["dark", "light"] as const)
  for (const locale of ["ru", "en"] as const)
    for (const width of [390, 1440]) {
      const at = `${theme}-${locale}-${width}`;
      test(`a stopped role says to start it before a message, ${at}`, async ({
        page,
      }, info) => {
        const words = composerLines[locale];
        await page.addInitScript(
          (value) => localStorage.setItem("ade.ui.theme.v1", value),
          theme,
        );
        await open(page, width, locale, false, true);
        await expect(page.locator("html")).toHaveAttribute("data-theme", theme);
        const lines = page.locator(".managed-status > span");
        const field = page.getByRole("textbox", { name: words.field });
        const send = page.getByRole("button", {
          name: words.send,
          exact: true,
        });
        const capture = async (name: string) => {
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth),
          ).toBeLessThanOrEqual(width);
          await page.evaluate(() => document.fonts.ready.then(() => undefined));
          await field.scrollIntoViewIfNeeded();
          await expect(lines).toBeInViewport({ ratio: 0.9 });
          await expect(send).toBeInViewport({ ratio: 0.9 });
          await shot(page, {
            path: info.outputPath(`ade-612-${name}-${at}.png`),
            animations: "disabled",
          });
        };
        await expect(lines).toHaveText([words.waiting]);

        await page.evaluate(() =>
          (
            window as unknown as { ADE_MANAGED_EXIT: () => void }
          ).ADE_MANAGED_EXIT(),
        );
        await expect(lines).toHaveText([words.stopped]);
        await expect(send).toBeDisabled();
        await capture("stopped");

        // The draft can be written meanwhile; only sending waits for the start.
        await field.click();
        await field.fill(words.draft);
        await expect(send).toBeDisabled();
        const look = await field.evaluate((element) => {
          const probe = document.body.appendChild(document.createElement("i"));
          probe.style.cssText =
            "position: absolute; border: 1px solid var(--border); border-radius: var(--radius); background: var(--canvas); color: var(--text); outline: 2px solid var(--accent)";
          const of = (one: Element) => {
            const style = getComputedStyle(one);
            return {
              background: style.backgroundColor,
              border: `${style.borderTopWidth} ${style.borderTopStyle} ${style.borderTopColor}`,
              radius: style.borderTopLeftRadius,
              text: style.color,
              outline: `${style.outlineWidth} ${style.outlineStyle} ${style.outlineColor}`,
            };
          };
          const found = { field: of(element), tokens: of(probe) };
          probe.remove();
          return found;
        });
        expect(look.field).toEqual(look.tokens);
        await capture("stopped-focus");

        await page
          .locator(".role-tab-header")
          .getByRole("button", { name: words.start, exact: true })
          .click();
        await expect(lines).toHaveText([words.waiting]);
        await expect(field).toHaveValue(words.draft);
        await page.evaluate(() =>
          (
            window as unknown as {
              ADE_MANAGED_REFUSE: (why: "package_unavailable") => void;
            }
          ).ADE_MANAGED_REFUSE("package_unavailable"),
        );
        await expect(lines).toHaveText([words.stopped]);
        await expect(field).toHaveValue(words.draft);
      });
    }

for (const width of [390, 1200]) {
  test(
    `ADE-1008 a start in the dialogue that takes long says that it goes on by itself, ${width}`,
    { tag: "@chromium" },
    async ({ page }, info) => {
      const sent = () =>
        page.evaluate(
          () =>
            (
              window as unknown as {
                ADE_MANAGED_RELAUNCHES: Args<"agent.relaunch">[];
              }
            ).ADE_MANAGED_RELAUNCHES.length,
        );
      await page.clock.install();
      await open(page, width, "ru");
      await page.evaluate(() =>
        (
          window as unknown as { ADE_MANAGED_EXIT: () => void }
        ).ADE_MANAGED_EXIT(),
      );
      const role = page.locator(".role-tab-header");
      const start = role.getByRole("button", {
        name: ru.terminal.role.start,
        exact: true,
      });
      await expect(start).toBeEnabled();
      await page.clock.pauseAt(
        (await page.evaluate(() => Date.now())) + 60_000,
      );
      await start.click();
      const line = role
        .getByRole("status")
        .filter({ hasText: ru.terminal.dialogue.composer.preparing });
      await expect(line).toBeVisible();
      await page.clock.runFor(1_900);
      await expect(line).not.toContainText(ru.terminal.startLate);
      await page.clock.runFor(200);
      await expect(
        line,
        "the dialogue says that the start goes on",
      ).toContainText(ru.terminal.startLate);
      await expect(page.getByText(ru.terminal.startLate)).toHaveCount(1);
      await expect(
        start,
        "no second press while the start is prepared",
      ).toBeDisabled();
      await start.dispatchEvent("click");
      expect(await sent(), "a press that comes anyway sends nothing").toBe(1);
      await expect(
        role.getByRole("button", {
          name: ru.terminal.dialogue.composer.runInTerminal,
        }),
        "nothing is downloaded, so the terminal would come no sooner",
      ).toHaveCount(0);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.clock.resume();
      await shot(page, {
        path: info.outputPath(`start-late-dialogue-${width}.png`),
        animations: "disabled",
      });
      await page.evaluate(() =>
        (
          window as unknown as {
            ADE_MANAGED_REFUSE: (why: "package_unavailable") => void;
          }
        ).ADE_MANAGED_REFUSE("package_unavailable"),
      );
      await expect(
        role
          .getByRole("alert")
          .filter({ hasText: ru.terminal.dialogue.composer.fetchFailed }),
      ).toBeVisible();
      await expect(page.getByText(ru.terminal.startLate)).toHaveCount(0);
      expect(await sent(), "one start in all").toBe(1);
    },
  );
}

for (const width of [390, 1200]) {
  test(
    `ADE-1008 a start that downloads the dialogue's copy offers the terminal, ${width}`,
    { tag: "@chromium" },
    async ({ page }, info) => {
      const words = ru.terminal.dialogue.composer;
      const downloads = (runs: boolean) =>
        page.evaluate(
          (now) =>
            (
              window as unknown as {
                ADE_MANAGED_DOWNLOAD: (runs: boolean) => void;
              }
            ).ADE_MANAGED_DOWNLOAD(now),
          runs,
        );
      await page.clock.install();
      await open(page, width, "ru");
      await page.evaluate(() =>
        (
          window as unknown as { ADE_MANAGED_EXIT: () => void }
        ).ADE_MANAGED_EXIT(),
      );
      const role = page.locator(".role-tab-header");
      const start = role.getByRole("button", {
        name: ru.terminal.role.start,
        exact: true,
      });
      const terminal = role.getByRole("button", {
        name: words.runInTerminal,
        exact: true,
      });
      await expect(start).toBeEnabled();
      await page.clock.pauseAt(
        (await page.evaluate(() => Date.now())) + 60_000,
      );
      await start.click();
      await downloads(true);
      const line = role.locator(".core-progress");
      await expect(line, "the download is named at once").toHaveText(
        words.downloading,
      );
      await expect(terminal).toBeEnabled();
      await expect(start).toBeDisabled();
      await page.clock.runFor(2_100);
      await expect(line, "one line at a time").toHaveText(words.downloading);
      await expect(line).toBeInViewport({ ratio: 1 });
      await expect(terminal).toBeInViewport({ ratio: 1 });
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.clock.resume();
      await shot(page, {
        path: info.outputPath(`start-download-${width}.png`),
        animations: "disabled",
      });
      await downloads(false);
      await expect(line, "the client is asked now").toContainText(
        words.preparing,
      );
      await expect(line).toContainText(ru.terminal.startLate);
      await expect(line).not.toContainText(words.downloading);
      await expect(terminal).toHaveCount(0);
      await expect(start).toBeDisabled();
    },
  );
}
