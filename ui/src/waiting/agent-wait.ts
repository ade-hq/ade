// What an agent's tab waits for the owner with, by the core's one rule
// (docs/contracts/waiting.md). A refused account move has a row of its own,
// also beside another wait of the same tab.
import type { Common_Terminal, Common_Waits } from "../ipc/wire.generated";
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
export const restartObstacle = (wait: Common_Waits) =>
  wait.obstacle && strings.waiting.restartObstacle[wait.obstacle];

export const waitTitle = (terminal: Common_Terminal, wait: Common_Waits) =>
  wait.reason === "move_blocked"
    ? moveBlockedText(terminal)
    : titles[wait.reason](terminal.title, terminal.unread_mail_count ?? 1);
