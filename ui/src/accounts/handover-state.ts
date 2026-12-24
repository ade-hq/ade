// What became of the skills and rules that a person handed over in their own
// folder (ADE-682). The core writes them with the handover and keeps the state
// with the account (homes.md 1.8, 1.9); the page says what it names.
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

export type HandoverTrouble = {
  line: string;
  /** The way on that the person has; without one the core goes on by itself. */
  fix: "retry" | "restore" | null;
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
