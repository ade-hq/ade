// Why the holder of a task stopped, in the words of docs/contracts/tasks.md
// 9.2: the roster, the role's tab, the board, the task and its journal.
import { createEffect, createSignal } from "solid-js";
import type { Common_TaskWorkerEnded } from "../ipc/wire.generated";
import { strings } from "../strings";
import type { Task } from "./team-source";

/** The core's record; the demo has no moment for it. */
export type HolderStop = Omit<Common_TaskWorkerEnded, "at"> &
  Partial<Pick<Common_TaskWorkerEnded, "at">>;

/** A stop of a task's holder. */
export interface Stopped {
  /** When the core recorded it, in this window's time. */
  at: string;
  /** null when the core did not say why. */
  why: HolderStop | null;
}

const minute = 60_000;

export function stoppedOf(task: Task): Stopped | null {
  return task.holderEnded
    ? { at: task.holderEnded, why: task.holderStop ?? null }
    : null;
}

/** Nothing proves that the turn has ended: the agent only gives no sign. */
export function silent(why: HolderStop | null | undefined): boolean {
  return why?.reason === "turn_ended" && why.evidence === "quiet";
}

/**
 * The colour of a stop, for every place that says its words: red only where
 * somebody must act. Amber where adehq or the client goes on without anybody,
 * and while a silent agent may still be working.
 */
export function stopTone(why: HolderStop | null): "warn" | "danger" {
  return why?.goes_on || silent(why) ? "warn" : "danger";
}

/** The bound that a person set and adehq stopped the agent at. */
export function boundReached(gate: string | undefined): string | undefined {
  const words = strings.team.stop;
  const bounds: Partial<Record<string, string>> = {
    ceiling: words.ceiling,
    project_share: words.share,
    five_hour_share: words.share,
    overflow_maximum: words.overflow,
  };
  return bounds[gate ?? ""];
}

/** The bound that adehq stopped the agent at, and what follows. */
function boundWords(why: HolderStop, until: string | null): string {
  const words = strings.team.stop;
  const bound = boundReached(why.gate);
  // A newer core can name a bound that this window does not know.
  if (!bound) return words.unknown;
  if (why.goes_on) return words.goesOnAfter(bound, until);
  return until ? words.resetsAt(bound, until) : bound;
}

/** `review`: said on the task whose review the holder did not finish. */
export function stopWords(
  why: HolderStop | null,
  now: number,
  review = false,
): string {
  const words = strings.team.stop;
  if (!why) return words.unknown;
  const until = why.until ? strings.team.at(why.until) : null;
  switch (why.reason) {
    case "turn_ended": {
      if (!silent(why)) return words.turnEnded;
      // A record from before `since` existed counts from its own time.
      const from = why.since ?? why.at;
      if (!from) return words.unknown;
      return words.silent(
        Math.max(1, Math.floor((now - Date.parse(from)) / minute)),
      );
    }
    case "exited":
      return why.goes_on ? words.exitedGoesOn : words.exited;
    case "needs_answer":
      return words.needsAnswer;
    case "needs_approval":
      return words.needsApproval;
    case "at_limit":
      if (why.goes_on) return words.goesOnAfter(words.limit, until);
      return until ? words.limitUntil(until) : words.limit;
    case "limit_reset":
      return words.limitReset;
    case "no_account":
      if (why.goes_on) return words.noAccountGoesOn(until);
      if (why.wait_over) return words.waitOver;
      return until ? words.noAccountUntil(until) : words.noAccount;
    case "gate_stop":
      return boundWords(why, until);
    case "account_removed":
      return words.accountRemoved;
    case "resumed_idle":
      return words.resumedIdle;
    case "start_unconfirmed":
      return words.startUnconfirmed;
    case "signed_out":
      return words.signedOut;
    case "turn_failed":
      return words.turnFailed;
    case "refused":
      return review ? words.refusedReview : words.refused;
    default:
      // A newer core can name a reason that this window does not know.
      return words.unknown;
  }
}

/**
 * The words with their time; a silent agent's minutes are its time. Behind a
 * time in the words, as of a reset, the line says what the second one is.
 */
export function stopLine(stopped: Stopped, now: number): string {
  const { at, why } = stopped;
  const words = stopWords(why, now);
  if (silent(why)) return words;
  return why?.until && words.includes(strings.team.at(why.until))
    ? strings.team.stop.stoppedSince(words, at)
    : `${words} · ${at}`;
}

/** Goes on by the minute while the words of a silent agent stand. */
export function createStopClock(
  why: () => HolderStop | null | undefined,
): () => number {
  const [now, setNow] = createSignal(Date.now());
  createEffect(
    () => silent(why()),
    (counts) => {
      setNow(Date.now());
      if (!counts) return;
      const timer = setInterval(() => setNow(Date.now()), minute);
      return () => clearInterval(timer);
    },
  );
  return now;
}
