// What became of the skills and rules that a person handed over in their own
// folder (ADE-682). The core writes them with the handover and keeps the state
// with the account (homes.md 1.8, 1.9); the page says what it names.
import { createEffect, createSignal, untrack } from "solid-js";
import type {
  Common_Account,
  Common_AccountProjectionState,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { refusedHome } from "./home-state";

const text = strings.accounts.generator;

/** Under «Передать выбранное»: the row says why nothing is written. */
export function handoverSaved(
  state: Common_AccountProjectionState | undefined,
): string {
  if (!state) return text.saved.unnamed;
  return state.state === "ok" ? text.saved.written : text.saved.unwritten;
}

/**
 * The line under «Передать выбранное» from the answer on. What waited can be
 * written later. What was written stays so: a change that comes after is the
 * row's to say.
 */
export function createHandoverLine(
  /** The state that the account has now. */
  now: () => Common_AccountProjectionState | undefined,
) {
  const [named, setNamed] = createSignal<{
    state: Common_AccountProjectionState | undefined;
  }>();
  createEffect(now, (state) => {
    const before = untrack(named);
    if (state && before && before.state?.state !== "ok") setNamed({ state });
  });
  return {
    answered: (state: Common_AccountProjectionState | undefined) => {
      setNamed({ state });
    },
    line: () => {
      const last = named();
      return last && handoverSaved(last.state);
    },
  };
}

export type HandoverTrouble = {
  line: string;
  /** The way on that the person has; without one the core goes on by itself. */
  fix: "retry" | "restore" | "review" | null;
  /** What the line is about, where the person has to look at it. */
  paths: readonly string[];
};

/** What keeps the files unwritten; null while there is nothing to say. */
export function handoverTrouble(
  account: Pick<
    Common_Account,
    "client" | "home" | "projection" | "projection_state"
  >,
): HandoverTrouble | null {
  const now = account.projection_state;
  if (
    !now ||
    account.projection !== "ade" ||
    account.home.origin !== "adopted" ||
    refusedHome(account)
  )
    return null;
  const { failed } = text.state;
  switch (now.state) {
    case "waiting":
      // Until the core has looked for the client, the first write is under way.
      return now.reason === "client_running"
        ? {
            line: text.state.waiting(strings.accounts.clients[account.client]),
            fix: null,
            paths: [],
          }
        : null;
    case "failed":
      // Another try would find the same change; the person looks at the files anew.
      if (now.reason === "source_changed")
        return { line: failed.source_changed, fix: "review", paths: [] };
      return {
        line:
          now.reason === "rulesync" ||
          now.reason === "io" ||
          now.reason === "link"
            ? failed[now.reason]
            : failed.other,
        fix: "retry",
        paths: now.reason === "link" ? now.paths : [],
      };
    case "paused":
      return { line: text.state.changed, fix: "restore", paths: now.paths };
    default:
      // `never`: nobody has asked for a write in this folder.
      return null;
  }
}
