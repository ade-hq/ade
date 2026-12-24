// Why there is no core (ADE-507): one cause for each thing the code can tell
// apart, which the interface has words for, and the error's own line, which
// goes under them and into the desktop's log.
import { BridgeEnded, BridgeError } from "../ipc/carriers";
import { ClosedHere, CoreBye, CoreError, CoreSilent } from "../ipc/client";

export class CoreNotReady extends Error {
  constructor(readonly state: string) {
    super(`The core is ${state}`);
  }
}

/**
 * This side closed the connection while the request was on its way: the core may
 * have done what it asked.
 */
export function cutShort(error: unknown): boolean {
  return error instanceof ClosedHere && error.cut;
}

/** There is no answer: no connection to ask, or this side has closed it. */
export function notConnected(error: unknown): boolean {
  return (
    error instanceof ClosedHere ||
    (error instanceof CoreNotReady && error.state === "disconnected")
  );
}

/** Causes the desktop bridge names (app/src-tauri/src/start_cause.rs). */
const bridgeCauses = [
  "program_missing",
  "exited",
  "confined",
  "pending",
  "previous_core",
  "no_answer",
  "start_timeout",
  "denied",
  "disk_full",
  "session",
  "stopped",
] as const;

export type StartCause =
  | (typeof bridgeCauses)[number]
  /** The core answers, but its own start does not come to an end. */
  | "still_starting"
  /** There was a connection, and it ended without a word from the core. */
  | "lost"
  /** The core speaks another version of the protocol. */
  | "other_version"
  | "unknown";

export interface StartReason {
  cause: StartCause;
  /** The technical line, in English. */
  detail: string;
}

function causeOf(error: unknown): StartCause {
  if (error instanceof BridgeError)
    return (
      bridgeCauses.find((cause) => cause === error.cause) ??
      (error.code === "connection_closed" ? "lost" : "unknown")
    );
  if (error instanceof CoreSilent) return "no_answer";
  if (error instanceof BridgeEnded) return "lost";
  if (error instanceof CoreBye)
    return error.frame.code === "shutting_down"
      ? "stopped"
      : error.frame.code === "unsupported_version"
        ? "other_version"
        : "lost";
  if (error instanceof CoreError && error.code === "shutting_down")
    return "stopped";
  if (error instanceof CoreNotReady)
    return error.state === "starting"
      ? "still_starting"
      : error.state === "stopping"
        ? "stopped"
        : "lost";
  return "unknown";
}

function detailOf(error: unknown): string {
  if (error instanceof CoreError) return `${error.code}: ${error.message}`;
  if (error instanceof CoreBye)
    return `${error.frame.code}: ${error.frame.message}`;
  return error instanceof Error ? error.message : String(error);
}

export function startReason(error: unknown): StartReason {
  return { cause: causeOf(error), detail: detailOf(error) };
}
