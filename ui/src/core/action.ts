// The state of one action of the page while the core works on it.
import { createEffect, createSignal, untrack, type Accessor } from "solid-js";
import { arrivalTicket } from "../actions/arrival";
import type { CoreActions } from "../data/projects-source";
import { cutShort, neverSent } from "../data/start-reason";
import type { CoreClient } from "../ipc/client";

export interface Action {
  running: Accessor<boolean>;
  error: Accessor<unknown>;
  /** The phase the core recorded for the running operation. */
  phase: Accessor<string | null>;
  /**
   * Runs `work`; false when it failed, and the error stays on screen.
   *
   * `"shown"`: the next connection brings the outcome of `work` to the page, or
   * `work` only read. The line about a cut request then goes with that
   * connection. Without it the line stays: a form may still be open as if
   * nothing was done (ADE-671).
   */
  run(
    work: (track: (opId: string) => void) => Promise<unknown>,
    outcome?: "shown",
  ): Promise<boolean>;
  clear(): void;
  /**
   * Leaves the running work to finish unseen: its end, its error and its
   * phase no longer show, so another run can start (ADE-266 review B11).
   */
  abandon(): void;
}

export function createAction(core: CoreActions | undefined): Action {
  const [opId, setOpId] = createSignal<string | null>(null);
  const [running, setRunning] = createSignal(false);
  const [error, setError] = createSignal<{
    cause: unknown;
    /** The connection the run began on: it may fail when the next one stands. */
    began: CoreClient | undefined;
    /** Untrue or needless once there is a connection again. */
    passes: boolean;
    /** The page has shown since then that it is not connected. */
    away: boolean;
  } | null>(null);
  // «Нет связи» is untrue once there is a connection again (ADE-658). What had
  // gone out may have been done: unless the page shows it, that line stays
  // until the next press.
  createEffect(
    () => {
      const failed = error();
      if (!failed?.passes) return false;
      const now = core?.terminalClient();
      if (now === undefined) return false;
      if (now !== failed.began) return true;
      // The same connection may prove to live after it was in doubt (ADE-676).
      // One that breaks may refuse a press while the page still calls it live.
      const live = core?.connection().state === "live";
      if (!live) failed.away = true;
      return live && failed.away;
    },
    (connected) => {
      if (connected) setError(null);
    },
  );
  // A run started before the last `abandon` no longer touches the state.
  let generation = 0;
  return {
    running,
    error: () => error()?.cause ?? null,
    phase: () => {
      const id = opId();
      return id ? (core?.phase(id) ?? null) : null;
    },
    async run(work, outcome) {
      const mine = generation;
      const began = untrack(() => core?.terminalClient());
      // A request a palette action started holds its ticket until the
      // reply, however long that takes (arrival.ts, review B37).
      const release = arrivalTicket()?.hold();
      setRunning(true);
      setError(null);
      setOpId(null);
      try {
        await work((id) => {
          if (mine === generation) setOpId(id);
        });
        return true;
      } catch (cause) {
        if (mine === generation)
          setError({
            cause,
            began,
            away: false,
            passes:
              neverSent(cause) || (outcome === "shown" && cutShort(cause)),
          });
        return false;
      } finally {
        if (mine === generation) setRunning(false);
        release?.();
      }
    },
    clear: () => setError(null),
    abandon() {
      generation += 1;
      setRunning(false);
      setOpId(null);
    },
  };
}
