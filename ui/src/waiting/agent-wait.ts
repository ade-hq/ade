// What an agent's tab waits for the owner with, by the core's one rule
// (docs/contracts/waiting.md). A refused account move has a row of its own,
// also beside another wait of the same tab.
import type {
  Common_AccountClient,
  Common_PaidElsewhere,
  Common_Terminal,
  Common_Waits,
} from "../ipc/wire.generated";
import { moveBlockedText } from "../core/moves";
import { strings } from "../strings";

export function agentWait(terminal: Common_Terminal): Common_Waits | undefined {
  const { waits } = terminal;
  return waits?.reason === "move_blocked" ? undefined : waits;
}

const titles: Record<
  Exclude<Common_Waits["reason"], "move_blocked">,
  (role: string, letters: number) => string
> = {
  permission: strings.waiting.asksPermission,
  question: strings.waiting.asksAnswer,
  hooks_question: strings.waiting.asksAboutHooks,
  limit: strings.waiting.atLimit,
  start_unconfirmed: strings.waiting.startUnconfirmed,
  resumed_idle: strings.waiting.resumedIdle,
  limit_reset: strings.waiting.limitReset,
  unread: strings.waiting.idleUnread,
  try_failed: strings.waiting.tryFailed,
};

/** Nobody can say who pays there: the whole sentence, with what to do. */
export function payerUnknown(wait: Common_Waits): string | undefined {
  const named = wait.paid_elsewhere;
  return named && !byKey(named)
    ? strings.waiting.payer.notStarted(named)
    : undefined;
}

const byKey = ({ kind }: Common_PaidElsewhere) =>
  kind === "key" || kind === "key_command";

/** Why adehq did not restart the agent by itself after its limit had reset. */
export function restartObstacle(
  wait: Common_Waits,
  client?: Common_AccountClient,
) {
  const reasons = strings.waiting.restartObstacle;
  // A dialogue names its payer without an obstacle.
  const paid = wait.reason === "limit_reset" && wait.paid_elsewhere;
  const reason = wait.obstacle ?? (paid ? "metered" : undefined);
  return reason === "unsupported"
    ? reasons.unsupported(client && strings.accounts.clients[client])
    : reason && reasons[reason];
}

export function waitTitle(terminal: Common_Terminal, wait: Common_Waits) {
  if (wait.reason === "move_blocked") return moveBlockedText(terminal);
  if (wait.reason === "unread" && wait.paid_elsewhere) {
    const { letterKept, letterByKey } = strings.waiting.payer;
    return letterKept(terminal.title, payerUnknown(wait) ?? letterByKey);
  }
  return titles[wait.reason](terminal.title, terminal.unread_mail_count ?? 1);
}
