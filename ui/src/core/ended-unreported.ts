// A new session that began with a message and ended before the client's first report
// (adapters.md 5.1): what the stopped card and the Dialogue say about it.
import type { Common_AdapterBinding } from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.terminal.endedUnreported;

export function endedUnreported(
  agent: Pick<Common_AdapterBinding, "notes" | "session"> | null | undefined,
): string | undefined {
  if (!agent?.notes.includes("ended_unreported")) return undefined;
  return [
    text.ended,
    // The role can also be back at a session that nothing confirmed, or have had none.
    ...(agent.session.verification === "verified" ? [text.back] : []),
    text.worked,
    // A role that writes in the Dialogue has no terminal to read.
    agent.notes.includes("managed_dialogue") ? text.check : text.output,
  ].join(" ");
}
