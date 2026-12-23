// What a role's terminal says about its agent client's hooks, and where that
// may be shown (adapters.md 6.1, "Hook status"). The function is pure: the
// terminal data the core already sends and the current time go in, one kind
// comes out. It reads no clock, no operating system and no wire field the
// core does not already send.
import type {
  Common_AdapterBinding,
  Common_AdapterNote,
  Common_Terminal,
  Common_Timestamp,
} from "../ipc/wire.generated";

/**
 * How long a Claude Code or Qwen Code role may wait for its first hook report
 * before the status is `silent`. The same 30 seconds as `REPORT_BOUND` in
 * `crates/ade-core/src/pty/launch_state.rs`, so that this status and the
 * "Launch not confirmed" notice agree; adapters.md 6.1 states the rule.
 */
export const HOOK_REPORT_BOUND_MS = 30_000;

export type HookStatusKind =
  /** The terminal is not running, or has no agent this rule covers. */
  | "none"
  /**
   * The session is confirmed (`session.verification` is `verified`). For
   * Codex only its `SessionStart` hook report does that, and Codex approves
   * each hook separately, so this says nothing of ADE's other hooks.
   */
  | "reported"
  /** A report arrived but not for this launch's session (`session_unverified`). */
  | "reported_unmatched"
  /**
   * ADE did not install its hooks for this launch (`hooks_disabled`): the client's settings turn
   * hooks off or, for Qwen Code, ADE could not use its settings files. The note does not say which.
   */
  | "off"
  /** The client is below the version that has hooks (`unsupported_version`). */
  | "too_old"
  /** Codex: its startup question about hooks is open and waits for the person. */
  | "asks_about_hooks"
  /** Codex: its hooks are not yet trusted (`hooks_pending`). */
  | "not_approved"
  /** Codex: ADE could not recognise the process (`launch_shape`). */
  | "not_recognised"
  /** Claude Code or Qwen Code: no report for 30 s or more, cause unknown. */
  | "silent"
  /** Claude Code or Qwen Code: no report yet, under 30 s. */
  | "waiting"
  /** Codex or Antigravity CLI: its first report comes with the first message. */
  | "waits_first_message";

/**
 * Where a kind may appear. `problem` is the header line and the roster chip,
 * `tooltip` is the tooltip of the state label only, `none` shows nothing.
 */
export type HookStatusPlace = "problem" | "tooltip" | "none";

export interface HookStatus {
  kind: HookStatusKind;
  place: HookStatusPlace;
  /** `session.bound_at`, for `reported` and the tooltip's time; else absent. */
  reportedAt?: Common_Timestamp;
}

export interface HookStatusInput {
  /** The role's terminal: its state and the agent binding. */
  terminal: Pick<Common_Terminal, "state"> & {
    agent?: Pick<
      Common_AdapterBinding,
      "client" | "state" | "state_since" | "session" | "notes"
    >;
  };
  /** The current time in epoch milliseconds, from the caller's clock. */
  now: number;
  /**
   * True while the "Launch not confirmed" notice is shown for this
   * generation (`unverifiedLaunch` in RoleControl.tsx is not null). A silent
   * status then gives no line of its own.
   */
  launchNoticeShown: boolean;
}

const PLACES: Readonly<Record<HookStatusKind, HookStatusPlace>> = {
  none: "none",
  reported: "tooltip",
  reported_unmatched: "problem",
  off: "problem",
  too_old: "problem",
  asks_about_hooks: "problem",
  not_approved: "problem",
  not_recognised: "problem",
  silent: "problem",
  waiting: "none",
  waits_first_message: "none",
};

function status(kind: HookStatusKind, reportedAt?: Common_Timestamp) {
  const result: HookStatus = { kind, place: PLACES[kind] };
  if (reportedAt) result.reportedAt = reportedAt;
  return result;
}

/** Whole milliseconds since `since`; null when the timestamp is unreadable. */
function elapsed(now: number, since: Common_Timestamp): number | null {
  const at = Date.parse(since);
  return Number.isNaN(at) ? null : now - at;
}

/**
 * Codex shows an approval only in a confirmed session. Before that the core
 * sets `waiting_approval` for one thing: Codex's startup question about hooks.
 */
export function codexAsksAboutHooks(
  terminal: HookStatusInput["terminal"],
): boolean {
  const agent = terminal.agent;
  return (
    terminal.state === "running" &&
    agent?.client === "codex" &&
    agent.state === "waiting_approval" &&
    agent.session.verification === "pending"
  );
}

export function hookStatus(input: HookStatusInput): HookStatus {
  const { terminal, now } = input;
  const agent = terminal.agent;
  if (terminal.state !== "running" || !agent) return status("none");
  if (agent.client === "open_code2") return status("none");

  const has = (note: Common_AdapterNote) => agent.notes.includes(note);
  // The notes come before the binding: a launch that was given none of the
  // settings cannot have reported. Codex's report takes `hooks_pending` off as
  // it verifies the session, so while that note stands there was no report.
  if (has("unsupported_version")) return status("too_old");
  if (has("hooks_disabled")) return status("off");
  if (codexAsksAboutHooks(terminal)) return status("asks_about_hooks");
  if (agent.client === "codex") {
    if (has("launch_shape")) return status("not_recognised");
    if (has("hooks_pending")) return status("not_approved");
  }
  if (has("session_unverified")) return status("reported_unmatched");
  if (agent.session.verification === "verified") {
    return status("reported", agent.session.bound_at ?? undefined);
  }
  if (agent.session.verification !== "pending") return status("none");

  if (agent.client === "codex" || agent.client === "antigravity") {
    return status("waits_first_message");
  }
  // Claude Code and Qwen Code report at launch. A state other than the one
  // the launch set means some report already moved it, so silence is not
  // what this binding shows.
  if (agent.state !== "unknown" && agent.state !== "starting") {
    return status("waiting");
  }
  const waited = elapsed(now, agent.state_since);
  if (waited === null || waited < HOOK_REPORT_BOUND_MS) {
    return status("waiting");
  }
  const silent = status("silent");
  if (input.launchNoticeShown) silent.place = "none";
  return silent;
}
