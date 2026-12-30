import type {
  Common_AdapterRole,
  Common_ControlSet,
  Common_Terminal,
  Common_Waits,
} from "../ipc/wire.generated";

export const UNREAD_WAIT = "unread_wait";
export const UNREAD_WAIT_ROUTING = "unread_wait_routing";

export const isWorkSeat = (set: Common_ControlSet | undefined) =>
  set === "worker" || set === "reviewer";

export function usesUnreadWait(
  features: readonly string[],
  set: Common_ControlSet | undefined,
  state?: Common_Terminal["state"],
) {
  const stopped = state === "exited" || state === "lost" || state === "closed";
  return (
    set !== undefined &&
    set !== "agent" &&
    set !== "duty" &&
    !(stopped && (set === "pm" || set === "lead")) &&
    features.includes(UNREAD_WAIT)
  );
}

export const heldDispatchWait = (wait: Common_Waits | undefined) =>
  wait?.reason === "limit" && wait.id.startsWith("limit_dispatch:");

export const undatedLimitWait = (wait: Common_Waits | undefined) =>
  wait?.reason === "limit" && wait.id.startsWith("limit_undated:");

/** Before routing was available, worker and reviewer waits could be addressed to their leads. */
export function ownerTerminalMail(
  terminal: Common_Terminal,
  features: readonly string[],
  set: Common_ControlSet | undefined,
  seatPending = false,
): Common_Terminal {
  const legacy = !features.includes(UNREAD_WAIT_ROUTING);
  const legacyWorkSeat = isWorkSeat(set) && legacy;
  const unreadWait = terminal.waits?.reason === "unread";
  const hideWait = (legacyWorkSeat || (legacy && seatPending)) && unreadWait;
  const hideMark =
    legacyWorkSeat ||
    seatPending ||
    (usesUnreadWait(features, set, terminal.state) && !unreadWait);
  if (!hideWait && (!hideMark || !terminal.unread_mail)) return terminal;
  // The limit line counts the letters even when the separate unread mark is hidden.
  const limitLine =
    undatedLimitWait(terminal.waits) || heldDispatchWait(terminal.waits);
  const clearCount = hideMark && (hideWait || !unreadWait) && !limitLine;
  return {
    ...terminal,
    waits: hideWait ? undefined : terminal.waits,
    unread_mail: hideMark ? false : terminal.unread_mail,
    unread_mail_count: clearCount ? undefined : terminal.unread_mail_count,
    unread_mail_from_owner: hideMark
      ? undefined
      : terminal.unread_mail_from_owner,
  };
}

export function ownerStandingMail(
  role: Common_AdapterRole,
  features: readonly string[],
): Common_AdapterRole {
  const set = role.control?.set;
  return role.unread_mail && (isWorkSeat(set) || usesUnreadWait(features, set))
    ? { ...role, unread_mail: false, unread_mail_count: undefined }
    : role;
}

/**
 * Whom it concerns that an agent does not listen for messages (tasks.md 3.6):
 * - `person`: a main role, a letter that is the person's, or a task that stopped or
 *   looks wrong: they are asked to write to it.
 * - `team`: any other worker. Whoever gave its task, or the PM, is told of a letter that
 *   lies unread, and without a task and a letter nothing waits there.
 * - `reading`: a worker whose task is not known yet.
 * - `unsaid`: a worker on a core that does not say whom it tells.
 */
export type DeafFor = "person" | "team" | "reading" | "unsaid";

/** What of a role's open task says whom its silence concerns. */
export interface HeldTask {
  ended?: unknown;
  warning?: unknown;
}

export function deafFor(
  features: readonly string[],
  set: Common_ControlSet | undefined,
  /** Its open task; undefined until the tasks are read. */
  task: HeldTask | null | undefined,
  waits: Common_Terminal["waits"],
): DeafFor {
  if (!isWorkSeat(set)) return "person";
  if (!features.includes(UNREAD_WAIT_ROUTING)) return "unsaid";
  // The core shows this wait to the person only when it is theirs.
  if (waits?.reason === "unread") return "person";
  if (task === undefined) return "reading";
  return task?.ended || task?.warning ? "person" : "team";
}
