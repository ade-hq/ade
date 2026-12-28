// What an agent's tab waits for the owner with, by the core's one rule
// (docs/contracts/waiting.md). A refused account move has a row of its own,
// also beside another wait of the same tab.
import type {
  Common_AccountClient,
  Common_PaidElsewhere,
  Common_Terminal,
  Common_Waits,
} from "../ipc/wire.generated";
import { accountName } from "../core/comes-back";
import { heldLine } from "../core/letters-held";
import { moveBlockedText } from "../core/moves";
import { strings } from "../strings";

export function agentWait(terminal: Common_Terminal): Common_Waits | undefined {
  const { waits } = terminal;
  if (waits?.reason === "move_blocked") return undefined;
  if (heldDispatchWait(waits) && !terminal.agent?.limit?.resets_at)
    return undefined;
  return waits;
}

export const heldDispatchWait = (wait: Common_Waits | undefined) =>
  wait?.reason === "limit" && wait.id.startsWith("limit_dispatch:");

export const undatedLimitWait = (wait: Common_Waits | undefined) =>
  wait?.reason === "limit" && wait.id.startsWith("limit_undated:");

/**
 * A client has not said for half an hour who is signed in (accounts.md 1.7).
 * Nobody knows that the payer has changed, so no word says it.
 */
export const silentPayerWait = (wait: Common_Waits | undefined) =>
  wait?.reason === "payer_changed" && !wait.paid_elsewhere;

/** The account that an agent's tab works on. */
export const accountOf = ({ accounts, agent }: Common_Terminal) =>
  accounts?.find(({ client }) => client === agent?.client)?.account_id;

/** What stands under the title of a tab's row in a list. */
export function rowReason(terminal: Common_Terminal, wait: Common_Waits) {
  const client = terminal.agent?.client;
  const account = silentPayerWait(wait) ? accountOf(terminal) : undefined;
  const name = account && accountName(account);
  return client && name
    ? strings.waiting.payerSilent(strings.accounts.clients[client], name)
    : waitReason(wait, client);
}

const noLimitReader = (wait: Common_Waits) =>
  wait.id.startsWith("limit_undated:manual:");

export function undatedTabLine(
  wait: Common_Waits,
  client: Common_AccountClient,
) {
  const text = strings.waiting.undatedLimit;
  const program = strings.accounts.clients[client];
  return noLimitReader(wait)
    ? text.tabWithoutReader(program)
    : text.tab(program);
}

// Read at each call, since the person can change the language.
const titles = (): Record<
  Exclude<Common_Waits["reason"], "move_blocked">,
  (role: string, letters: number) => string
> => ({
  permission: strings.waiting.asksPermission,
  question: strings.waiting.asksAnswer,
  hooks_question: strings.waiting.asksAboutHooks,
  limit: strings.waiting.atLimit,
  start_unconfirmed: strings.waiting.startUnconfirmed,
  resumed_idle: strings.waiting.resumedIdle,
  limit_reset: strings.waiting.limitReset,
  unread: strings.waiting.idleUnread,
  try_failed: strings.waiting.tryFailed,
  payer_changed: strings.waiting.payerChanged,
});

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
  if (reason === undefined) return undefined;
  const words = reasons[reason];
  return typeof words === "function"
    ? words(client && strings.accounts.clients[client])
    : words;
}

/** adehq went on for room once, and the limit refused again (ADE-987). */
export const refusedAgain = (wait: Common_Waits) =>
  wait.obstacle === "limit_refused_again";

export function waitTitle(terminal: Common_Terminal, wait: Common_Waits) {
  if (wait.reason === "move_blocked") return moveBlockedText(terminal);
  if (refusedAgain(wait)) return strings.waiting.limitRefused(terminal.title);
  if (wait.by_room) return strings.waiting.limitRoom(terminal.title);
  if (keptLetter(wait)) return strings.waiting.payer.letterKept(terminal.title);
  if (silentPayerWait(wait)) return terminal.title;
  return titles()[wait.reason](terminal.title, terminal.unread_mail_count ?? 1);
}

/** A letter that adehq does not hand over, since the plan does not pay there. */
const keptLetter = (wait: Common_Waits) =>
  wait.reason === "unread" && Boolean(wait.paid_elsewhere);

/** Why adehq does not go on by itself: the small line under the title. */
export function waitReason(
  wait: Common_Waits,
  client?: Common_AccountClient,
): string | undefined {
  if (undatedLimitWait(wait)) {
    const program = strings.accounts.clients[client ?? "codex"];
    return noLimitReader(wait)
      ? strings.waiting.undatedLimit.adviceWithoutReader(program)
      : strings.waiting.undatedLimit.advice(program);
  }
  // The line of the tab, word for word.
  if (wait.reason === "payer_changed") return heldLine(wait, client);
  if (keptLetter(wait))
    return payerUnknown(wait) ?? strings.waiting.payer.letterByKey;
  const unknown =
    wait.reason === "limit_reset" ? payerUnknown(wait) : undefined;
  return unknown ?? restartObstacle(wait, client);
}

/** The title where no small line stands under it: what keeps the letters is said there too. */
export function waitSentence(terminal: Common_Terminal, wait: Common_Waits) {
  if (undatedLimitWait(wait))
    return undatedTabLine(wait, terminal.agent?.client ?? "codex");
  if (silentPayerWait(wait)) return heldLine(wait, terminal.agent?.client);
  const title = waitTitle(terminal, wait);
  return keptLetter(wait) || wait.reason === "payer_changed"
    ? `${title}. ${waitReason(wait, terminal.agent?.client)}`
    : title;
}
