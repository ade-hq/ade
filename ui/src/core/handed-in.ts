// What a worker or a reviewer handed in before adehq stopped it, in place of
// «Остановлен» (docs/contracts/tasks.md 2.8 and 9.2).
import type {
  Common_HandedIn,
  Common_RoleRecovery,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { comesBack, comesBackLabel } from "./comes-back";

/**
 * The core says what was handed in. A limit, a refused start, a wait that is
 * not for unread letters and what adehq does about the agent are said first.
 */
export function handedIn(
  terminal: Common_Terminal,
  recovery?: Common_RoleRecovery,
): Common_HandedIn | undefined {
  const { handed_in: hand, waits } = terminal;
  if (!hand || terminal.state !== "exited") return undefined;
  if (terminal.restore_limit || terminal.refused_starts?.length)
    return undefined;
  if (waits && waits.reason !== "unread") return undefined;
  const back = comesBack(terminal, recovery);
  return back && comesBackLabel(back) ? undefined : hand;
}

export function handedInTitle(hand: Common_HandedIn): string {
  const text = strings.terminal.handedIn;
  return "verdict" in hand
    ? text.verdict[hand.verdict]
    : text.result[hand.result];
}

/** For the project's card. Work that was not done keeps the word of a stop. */
export function handedInCard(hand: Common_HandedIn): string | undefined {
  const text = strings.terminal.handedIn.card;
  if ("verdict" in hand) return text.review;
  return hand.result === "ready" ? text.work : undefined;
}

/** The round and the time of the hand-in, under the title. */
export function handedInRound(hand: Common_HandedIn): string {
  return strings.terminal.handedIn.round(hand.round, strings.team.at(hand.at));
}
