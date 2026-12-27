// What an agent's tab waits for the owner with, by the core's one rule
// (docs/contracts/waiting.md). A refused account move has a row of its own,
// also beside another wait of the same tab.
import type {
  Common_AccountClient,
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

/** Why adehq did not restart the agent by itself after its limit had reset. */
export function restartObstacle(
  wait: Common_Waits,
  client?: Common_AccountClient,
) {
  const reasons = strings.waiting.restartObstacle;
  const reason = wait.obstacle;
  return reason === "unsupported"
    ? reasons.unsupported(client && strings.accounts.clients[client])
    : reason && reasons[reason];
}

/** adehq went on for room once, and the limit refused again (ADE-987). */
export const refusedAgain = (wait: Common_Waits) =>
  wait.obstacle === "limit_refused_again";

export const waitTitle = (terminal: Common_Terminal, wait: Common_Waits) =>
  wait.reason === "move_blocked"
    ? moveBlockedText(terminal)
    : refusedAgain(wait)
      ? strings.waiting.limitRefused(terminal.title)
      : wait.by_room
        ? strings.waiting.limitRoom(terminal.title)
        : titles[wait.reason](terminal.title, terminal.unread_mail_count ?? 1);
