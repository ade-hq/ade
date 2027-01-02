// What an agent's tab waits for the owner with, by the core's one rule
// (docs/contracts/waiting.md). A refused account move has a row of its own,
// also beside another wait of the same tab.
import type {
  Common_AccountClient,
  Common_LettersHeld,
  Common_PaidElsewhere,
  Common_Terminal,
  Common_Waits,
} from "../ipc/wire.generated";
import { accountNamed, knownAccountName } from "../core/comes-back";
import { heldLine } from "../core/letters-held";
import { moveBlockedText } from "../core/moves";
import { strings } from "../strings";
import { heldDispatchWait, undatedLimitWait } from "./unread";

export { heldDispatchWait, undatedLimitWait };

export function agentWait(terminal: Common_Terminal): Common_Waits | undefined {
  const { waits } = terminal;
  if (waits?.reason === "move_blocked") return undefined;
  if (heldDispatchWait(waits) && !terminal.agent?.limit?.resets_at)
    return undefined;
  return waits;
}

/** The account that an agent's tab works on. */
export const accountOf = ({ accounts, agent }: Common_Terminal) =>
  accounts?.find(({ client }) => client === agent?.client)?.account_id;

/** A letter waits for room that adehq cannot ask about: the person starts the agent. */
export const letterWait = (wait: Common_Waits | undefined) =>
  wait?.reason === "limit" && wait.id.startsWith("limit_letter:");

/**
 * The client has long not said who is signed in (waiting.md 2). A signed-out
 * account has an answer of its own and is never called silent.
 */
export const silentPayerWait = (
  terminal: Pick<Common_Terminal, "letters_held"> | undefined,
  wait: Common_Waits | undefined,
) =>
  wait?.reason === "payer_changed" &&
  !wait.paid_elsewhere &&
  !terminal?.letters_held?.signed_out &&
  !wait.id.endsWith(":nobody") &&
  !wait.id.endsWith(":expired");

export function letterLine(terminal: Common_Terminal) {
  const account = terminal.accounts?.find(
    ({ client }) => client === terminal.agent?.client,
  );
  return strings.waiting.letter.unaskable(accountNamed(account?.account_id));
}

const noLimitReader = (wait: Common_Waits) =>
  wait.id.startsWith("limit_undated:manual:") ||
  wait.id.startsWith("limit_dispatch:manual:");

export function undatedTabLine(
  wait: Common_Waits,
  client: Common_AccountClient,
  letters = 0,
) {
  const text = strings.waiting.undatedLimit;
  if (letters > 0) return text.heldLetters(letters, noLimitReader(wait));
  const program = strings.accounts.clients[client];
  return noLimitReader(wait)
    ? text.tabWithoutReader(program)
    : text.tab(program);
}

const titles = {
  permission: "asksPermission",
  question: "asksAnswer",
  hooks_question: "asksAboutHooks",
  limit: "atLimit",
  start_unconfirmed: "startUnconfirmed",
  resumed_idle: "resumedIdle",
  limit_reset: "limitReset",
  try_failed: "tryFailed",
  payer_changed: "payerChanged",
} as const satisfies Record<
  Exclude<Common_Waits["reason"], "move_blocked" | "unread" | "key_sign_in">,
  keyof typeof strings.waiting
>;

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
  if (letterWait(wait) || silentPayerWait(terminal, wait))
    return terminal.title;
  if (terminal.agent?.notes.includes("ownership_question"))
    return `${terminal.title}: ${strings.terminal.role.copyQuestion}`;
  if (wait.reason === "key_sign_in")
    return strings.terminal.single.waiting.key_sign_in;
  if (refusedAgain(wait)) return strings.waiting.limitRefused(terminal.title);
  if (wait.reason === "limit_reset" && payerUnknown(wait))
    return wait.by_room
      ? strings.waiting.limitRoomPayer(terminal.title)
      : strings.waiting.limitResetPayer(terminal.title);
  if (wait.by_room) return strings.waiting.limitRoom(terminal.title);
  if (keptLetter(wait)) return strings.waiting.payer.letterKept(terminal.title);
  if (wait.reason === "unread")
    return strings.waiting.idleUnread(
      terminal.title,
      terminal.unread_mail_count ?? 1,
      terminal.unread_mail_from_owner === false,
    );
  return strings.waiting[titles[wait.reason]](terminal.title);
}

/** A letter that adehq does not hand over, since the plan does not pay there. */
const keptLetter = (wait: Common_Waits) =>
  wait.reason === "unread" && Boolean(wait.paid_elsewhere);

export const unreadOpensLetters = (wait: Common_Waits) =>
  wait.reason === "unread" && !keptLetter(wait);

/** Why adehq does not go on by itself: the small line under the title. */
export function waitReason(
  wait: Common_Waits,
  client?: Common_AccountClient,
  held?: Common_LettersHeld,
): string | undefined {
  if (undatedLimitWait(wait)) {
    const program = strings.accounts.clients[client ?? "codex"];
    return noLimitReader(wait)
      ? strings.waiting.undatedLimit.adviceWithoutReader(program)
      : strings.waiting.undatedLimit.advice(program);
  }
  // The line of the tab, word for word.
  if (wait.reason === "payer_changed") return heldLine(held ?? wait, client);
  if (keptLetter(wait))
    return payerUnknown(wait) ?? strings.waiting.payer.letterByKey;
  const unknown =
    wait.reason === "limit_reset" ? payerUnknown(wait) : undefined;
  return unknown ?? restartObstacle(wait, client);
}

/** What stands under the title of a tab's row in a list. */
export function rowReason(terminal: Common_Terminal, wait: Common_Waits) {
  if (silentPayerWait(terminal, wait)) {
    const name = knownAccountName(accountOf(terminal));
    if (name) {
      const program =
        strings.accounts.clients[terminal.agent?.client ?? "claude_code"];
      return strings.waiting.payer.silent(program, name);
    }
  }
  return waitReason(wait, terminal.agent?.client, terminal.letters_held);
}

/** The title where no small line stands under it: what keeps the letters is said there too. */
export function waitSentence(terminal: Common_Terminal, wait: Common_Waits) {
  if (undatedLimitWait(wait)) {
    const client = terminal.agent?.client ?? "codex";
    return noLimitReader(wait)
      ? strings.waiting.undatedLimit.adviceWithoutReader(
          strings.accounts.clients[client],
        )
      : undatedTabLine(wait, client);
  }
  if (silentPayerWait(terminal, wait))
    return heldLine(terminal.letters_held ?? wait, terminal.agent?.client);
  const title = waitTitle(terminal, wait);
  if (letterWait(wait)) return `${title}. ${letterLine(terminal)}`;
  return keptLetter(wait) || wait.reason === "payer_changed"
    ? `${title}. ${waitReason(wait, terminal.agent?.client, terminal.letters_held)}`
    : title;
}
