// Why a role's action cannot run now, said the same way by the role tab's
// header and by the palette (ADE-281). The header adds what only it reads:
// the restore's wait and the moves; the palette reads the role's tab as the
// core last published it.
import type { Common_Terminal } from "../../ipc/wire.generated";
import { strings } from "../../strings";

const text = strings.terminal.role;

export interface RoleFacts {
  terminal: Common_Terminal;
  /** The connection to the core is up. */
  connected: boolean;
  /** One of the project's terminal operations waits for the core. */
  busy: boolean;
  /** The role's handover is under way (handover.md 3.1). */
  handingOver: boolean;
}

/** The generation's recorded tokens, 0 before its first record. */
export function usageTotal(terminal: Common_Terminal): number {
  const usage = terminal.agent?.usage;
  return usage
    ? usage.input_tokens +
        usage.output_tokens +
        usage.cache_read_tokens +
        usage.cache_write_tokens
    : 0;
}

/** Why no operation of the role may start now. */
export function roleBusyReason(facts: RoleFacts): string | undefined {
  if (!facts.connected) return text.disconnected;
  if (facts.busy) return text.busy;
  if (facts.handingOver) return strings.handover.busy;
  if (facts.terminal.state === "starting") return text.starting;
  return undefined;
}

/** ADE-58 N4: Claude Code writes the session file with the first message. */
export function sessionFileReason(
  terminal: Common_Terminal,
): string | undefined {
  if (terminal.agent?.session.resumable) return undefined;
  return usageTotal(terminal) > 0 ? text.missing : text.notWritten;
}

/** Why the session cannot be resumed; `wait` is the restore's own line. */
export function resumeReason(
  facts: RoleFacts,
  wait?: string,
): string | undefined {
  if (wait) return wait;
  const busy = roleBusyReason(facts);
  if (busy) return busy;
  const agent = facts.terminal.agent;
  if (!agent) return text.unknown;
  if (agent.notes.includes("lease_held")) return text.leaseHeld;
  if (agent.client === "codex" && !agent.session.resumable)
    return text.codexResumeUnavailable;
  if (agent.session.verification === "pending") return text.pending;
  if (agent.session.verification === "unverified") return text.unverified;
  return sessionFileReason(facts.terminal);
}

/** A stop during a handover ends it, as the core says (handover.md 3.1). */
export function stopReason(facts: RoleFacts): string | undefined {
  const busy =
    facts.handingOver && facts.connected && !facts.busy
      ? undefined
      : roleBusyReason(facts);
  return (
    busy ?? (facts.terminal.state === "running" ? undefined : text.stopped)
  );
}
