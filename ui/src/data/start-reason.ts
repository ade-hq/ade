// Why there is no core (ADE-507): one cause for each thing the code can tell
// apart, which the interface has words for, and the error's own line, which
// goes under them and into the desktop's log.
import { BridgeEnded, BridgeError } from "../ipc/carriers";
import {
  ClosedHere,
  CoreBye,
  CoreError,
  CoreSilent,
  RequestLost,
} from "../ipc/client";

export class CoreNotReady extends Error {
  constructor(readonly state: string) {
    super(`The core is ${state}`);
  }
}

/** The connection ended with the request on its way: the core may have done it. */
export function cutShort(error: unknown): boolean {
  return (
    (error instanceof ClosedHere || error instanceof RequestLost) && error.cut
  );
}

/** Nobody was asked: there was no connection, or it had ended by then. */
export function neverSent(error: unknown): boolean {
  return error instanceof ClosedHere || error instanceof RequestLost
    ? !error.cut
    : error instanceof CoreNotReady && error.state === "disconnected";
}

/**
 * For what the page reads by itself: no connection to ask, or this side has
 * closed it. The last answer stands then, and the next connection asks again.
 */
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
