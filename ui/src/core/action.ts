// The state of one action of the page while the core works on it.
import { createEffect, createSignal, untrack, type Accessor } from "solid-js";
import { arrivalTicket } from "../actions/arrival";
import type { CoreActions } from "../data/projects-source";
import { cutShort, notConnected } from "../data/start-reason";
import type { CoreClient } from "../ipc/client";

export interface Action {
  running: Accessor<boolean>;
  error: Accessor<unknown>;
  /** The phase the core recorded for the running operation. */
  phase: Accessor<string | null>;
  /** Runs `work`; false when it failed, and the error stays on screen. */
  run(
    work: (track: (opId: string) => void) => Promise<unknown>,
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
  } | null>(null);
  // «Нет связи» is untrue once there is a connection again (ADE-658). What had
  // gone out may have been done, so that line stays until the next press.
  createEffect(
    () => {
      const failed = error();
      if (!failed || !notConnected(failed.cause) || cutShort(failed.cause))
        return false;
      const now = core?.terminalClient();
      return now !== undefined && now !== failed.began;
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
    async run(work) {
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
        if (mine === generation) setError({ cause, began });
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
