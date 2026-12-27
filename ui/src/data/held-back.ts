import type {
  Common_Terminal,
  Session_RestoreEntry,
} from "../ipc/wire.generated";

/** adehq waits with this agent or does not start it, and says why. */
export const holdsBack = (entry: Session_RestoreEntry) =>
  entry.state === "checking_payer" ||
  entry.state === "payer_silent" ||
  entry.state === "payer_hidden" ||
  Boolean(entry.reason);

/** The row of the agent in this tab while adehq holds it back and nobody has started it since. */
export const heldBack = (
  entries: readonly Session_RestoreEntry[],
  terminal: Common_Terminal,
) =>
  entries.find(
    (entry) =>
      holdsBack(entry) &&
      entry.terminal_id === terminal.id &&
      entry.generation === terminal.generation,
  );
