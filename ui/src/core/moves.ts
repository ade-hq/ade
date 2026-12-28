// The account moves a role tab shows (accounts.md 5): one record per role, the
// newest the core has told, and the line for a refused request.
import { paidByKey } from "../accounts/clients";
import { stopShown } from "../accounts/gates";
import { usageTotal } from "../actions/reasons/role";
import type { PageRead } from "../data/page-read";
import type {
  Common_Account,
  Common_AccountMove,
  Common_AccountMoveSkip,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { clientNames } from "../terminal/agents";
import { boundReached } from "../team/stop";
import type { ErrorTexts } from "./errors";
import { details as detailsOf } from "./launch-account";

export type Moves = Readonly<Record<string, Common_AccountMove>>;

/** A role's moves are told apart by the role; a tab without one by its tab. */
export const moveKey = (move: Common_AccountMove): string =>
  move.role_id ?? move.terminal_id;

/**
 * The moves with `next` in. A reply that was read before the one held (a slow
 * poll that lands after a newer answer) is dropped, so a finished move never
 * goes back to a step it has passed.
 */
export function withMove(moves: Moves, next: Common_AccountMove): Moves {
  const key = moveKey(next);
  const held = moves[key];
  if (held && Date.parse(next.updated_at) < Date.parse(held.updated_at))
    return moves;
  return { ...moves, [key]: next };
}

/** A move that has settled needs no more reads. */
export const settled = (move: Common_AccountMove): boolean =>
  move.state === "done" || move.state === "failed";

/** Reads in a row that may fail before the line stops following the move. */
export const FAILED_READS_ALLOWED = 2;

/** Whether the line reads the move again: it has not settled, and the reads that failed in a row are still few. */
export const keepsFollowing = (
  move: Common_AccountMove,
  failedReads: number,
): boolean => !settled(move) && failedReads < FAILED_READS_ALLOWED;

/**
 * An account that keeps its sessions in its own folder, so a session moves
 * neither from it nor to it (accounts.md 5.5): every Codex or Qwen Code account
 * the app did not create.
 */
export const plainHome = (
  account: Pick<Common_Account, "client" | "home">,
): boolean =>
  (account.client === "codex" || account.client === "qwen_code") &&
  account.home.origin !== "created";

/** Another subscription without an overage, which the core asks for (5.3). */
const uncharged = (
  account: Common_Account,
  currentId: string | undefined,
): boolean =>
  account.id !== currentId &&
  account.kind === "subscription" &&
  account.overage === "none" &&
  !paidByKey(account);

const signedOut = ({ sign_in }: Common_Account): boolean =>
  sign_in.state === "signed_out" || sign_in.state === "expired";

/** The accounts a move by hand offers: signed in as well (accounts.md 5.3). */
export function moveTargets(
  accounts: readonly Common_Account[],
  currentId: string | undefined,
): Common_Account[] {
  const current = accounts.find((account) => account.id === currentId);
  if (current && plainHome(current)) return [];
  return accounts.filter(
    (account) =>
      uncharged(account, currentId) &&
      !signedOut(account) &&
      !plainHome(account),
  );
}

/** Whether signing in to another account would make it a target. */
export const signInBars = (
  accounts: readonly Common_Account[],
  currentId: string | undefined,
): boolean =>
  accounts.some(
    (account) =>
      uncharged(account, currentId) &&
      signedOut(account) &&
      !plainHome(account),
  );

/** Whether an account without charges is barred by its origin, signed in or not. */
export const originBars = (
  accounts: readonly Common_Account[],
  currentId: string | undefined,
): boolean =>
  accounts.some(
    (account) => uncharged(account, currentId) && plainHome(account),
  );

const text = strings.terminal.role;

export function atMoveLimit(terminal: Common_Terminal): boolean {
  return Boolean(
    terminal.restore_limit ||
    (terminal.agent?.state === "at_limit" &&
      terminal.waits?.reason !== "limit_reset"),
  );
}

/** Claude Code writes the session file with its first message. */
export function moveSessionFileReason(terminal: Common_Terminal) {
  const agent = terminal.agent;
  if (agent?.session.resumable) return undefined;
  return agent?.client === "claude_code" && usageTotal(terminal) === 0
    ? text.notWritten
    : text.missing;
}

/** What keeps this session from moving, apart from a busy tab. */
export function moveSessionBlock(
  terminal: Common_Terminal,
  accounts: readonly Common_Account[] | undefined,
  currentAccount?: Common_Account,
): string | undefined {
  const agent = terminal.agent;
  if (!agent) return text.moveNotAtLimit;
  const { client } = agent;
  if (client !== "claude_code" && client !== "qwen_code" && client !== "codex")
    return text.moveClient(strings.accounts.clients[client]);
  const currentId = terminal.accounts?.[0]?.account_id;
  const current =
    currentAccount ?? accounts?.find(({ id }) => id === currentId);
  if (current && plainHome(current)) return text.moveFromPlainHome;
  if (
    !atMoveLimit(terminal) ||
    (!terminal.restore_limit &&
      (terminal.state !== "running" ||
        (client !== "codex" && agent.limit?.kind !== "usage_limit")))
  )
    return text.moveNotAtLimit;
  return (
    moveSessionFileReason(terminal) ??
    noTargetText({ value: accounts }, currentId)
  );
}

/** Why no account can take the session. That there is none, only a list that was read can say. */
export function noTargetText(
  { value }: Pick<PageRead<readonly Common_Account[]>, "value">,
  currentId: string | undefined,
): string | undefined {
  if (!value) return strings.wizard.agents.loadFailed;
  if (moveTargets(value, currentId).length) return undefined;
  if (signInBars(value, currentId)) return text.moveSignedOut;
  return originBars(value, currentId)
    ? text.moveOnlyCreated
    : text.moveNoTarget;
}

export function displayedMoveSkipText(skip: Common_AccountMoveSkip) {
  const shown = skip.explanation;
  if (!shown) return moveSkipText(skip.reason, skip.until);
  if (shown.reason === "paid_key")
    return text.moveSkipExplanation.paidKey(clientNames[shown.client]);
  return (
    text.moveSkipExplanation.words[shown.reason] ??
    moveSkipText(
      shown.reason,
      shown.reason === skip.reason ? skip.until : undefined,
    )
  );
}

export function moveSkipText(reason: string, until?: string) {
  if (until && reason === "account_held") return text.moveSkippedHeld(until);
  if (until && reason === "slowed") return text.moveSkippedSlowed(until);
  if (until && reason === "model_overloaded")
    return text.moveSkippedOverloaded(until);
  return text.moveSkipped[reason] ?? text.autoMoveSkipped[reason];
}

export function returnDelayText(
  delay: Common_Terminal["account_return_delay"],
  accountLabel: (id: string) => string,
  now: number,
): string | undefined {
  if (!delay || Date.parse(delay.show_at) > now) return undefined;
  const account = accountLabel(delay.account_id);
  const reason = delay.reason;
  const words = text.returnDelay;
  switch (reason.kind) {
    case "working":
    case "unfinished_task":
    case "unsent":
      return text.onSpare(words[reason.kind]);
    case "no_reading":
      return text.onSpare(words.noReading(account));
    case "retry":
      return text.onSpare(words.retry(account));
    case "blocked": {
      const until =
        reason.until && Date.parse(reason.until) > now
          ? reason.until
          : undefined;
      switch (reason.reason) {
        case "reading_full":
          return text.onSpare(words.noRoom(account, until));
        case "reading_unknown":
          return text.onSpare(words.noReading(account));
        case "account_held":
          return text.onSpare(words.held(account, until));
        case "billing_route_unknown":
        case "metered":
          return text.onSpare(words.billing(account));
        case "signed_out":
          return text.onSpare(words.signIn(account));
        case "home":
          return text.onSpare(words.home(account));
        case "left_on_limit":
          return text.onSpare(words.leftOnLimit(account));
        case "codex_trust_pending":
          return text.onSpare(words.codexTrust(account));
        case "slowed":
          return text.onSpare(words.slowed(account));
        case "model_overloaded":
          return text.onSpare(words.overloaded(account));
        case "unavailable":
          return undefined;
      }
    }
  }
}

/** Where two end at once, the first one here has the words. */
const passing = [
  "account_held",
  "model_overloaded",
  "slowed",
  "reading_unknown",
] as const;

type Passing = (typeof passing)[number];

/** The accounts that only this keeps from the agent. */
const passingSkips = (terminal: Common_Terminal, reason: Passing) =>
  terminal.account_move_blocked?.skipped.filter(
    (skip) => skip.reason === reason,
  ) ?? [];

/**
 * Whether an account that kept the agent waiting is free again. The core takes
 * `until` away when the hold is lifted or has run out.
 */
export const holdEnded = (terminal: Common_Terminal): boolean =>
  passingSkips(terminal, "account_held").some((skip) => !skip.until);

/** What keeps a stopped or limited agent where it is and ends first, and when. */
function blockedBy(
  terminal: Common_Terminal,
): { reason: Passing; until: string; account: string } | undefined {
  if (holdEnded(terminal)) return undefined;
  const ends = passing.flatMap((reason) =>
    passingSkips(terminal, reason).flatMap(({ account_id, until }) =>
      until ? [{ reason, until, account: account_id }] : [],
    ),
  );
  return ends.sort((one, other) =>
    one.until === other.until ? 0 : one.until < other.until ? -1 : 1,
  )[0];
}

/** When the hold ends that the agent waits for. */
export function blockedByHold(terminal: Common_Terminal): string | undefined {
  const first = blockedBy(terminal);
  return first?.reason === "account_held" ? first.until : undefined;
}

/** When the core tries again for an agent that waits for an overloaded model. */
export function blockedByOverload(
  terminal: Common_Terminal,
): string | undefined {
  const first = blockedBy(terminal);
  return first?.reason === "model_overloaded" ? first.until : undefined;
}

/**
 * When the core tries again for an agent that waits for the end of an account's
 * reserve, or for the reading of that account after it (accounts.md 5.3).
 */
export function blockedByReserve(
  terminal: Common_Terminal,
): string | undefined {
  const first = blockedBy(terminal);
  return first?.reason === "slowed" || first?.reason === "reading_unknown"
    ? first.until
    : undefined;
}

/** What stopped the agent, in the board's words, where that was no limit. */
export function stoppedByPlan(terminal: Common_Terminal): string | undefined {
  const bound = boundReached(terminal.agent?.gate_stop?.gate);
  if (bound || terminal.agent?.gate_stop) return bound;
  // A version that cannot read limits also reports "slowed" without a gate stop.
  const block = terminal.account_move_blocked;
  return block?.evidence?.signal === "slowed" &&
    !block.skipped.some((skip) => skip.client_version)
    ? strings.team.stop.accountRemoved
    : undefined;
}

/**
 * Whether a stopped agent waits for the person because that time has passed and
 * the core moved nothing: automatic moves are off by now. The core takes `until`
 * away then, as for a hold.
 */
export const overloadEnded = (terminal: Common_Terminal): boolean =>
  terminal.state !== "running" &&
  !blockedBy(terminal) &&
  passingSkips(terminal, "model_overloaded").length > 0;

/** The accounts whose client did not say who is signed in (accounts.md 5.3). */
const silentSkips = (terminal: Common_Terminal) =>
  terminal.account_move_blocked?.skipped.filter((skip) => skip.unanswered) ??
  [];

/**
 * The silent account that the line on the agent speaks of: the one that ends
 * its wait next, or any once nobody asks and nothing else ends by itself.
 */
function saidSilent(terminal: Common_Terminal) {
  if (holdEnded(terminal)) return undefined;
  const first = blockedBy(terminal);
  const silent = silentSkips(terminal);
  return (
    silent.find(({ until }) => until && until === first?.until) ??
    (first ? undefined : silent[0])
  );
}

/**
 * What a silent client leaves of the agent's wait: when it is asked again, or
 * that the person has to start the agent.
 */
function silence(terminal: Common_Terminal): string | undefined {
  const said = saidSilent(terminal);
  if (!said?.unanswered) return undefined;
  const program = strings.accounts.clients[said.unanswered.client];
  return said.until
    ? text.moveAsksAgain(program, said.until)
    : text.moveUnanswered(program);
}

/**
 * The account whose limits stayed unknown for an hour after its reserve, once
 * the core looks no more and nothing else ends by itself (accounts.md 5.3). An
 * agent that still runs has nothing to start.
 */
const unreadForGood = (terminal: Common_Terminal) =>
  terminal.state === "running" ||
  holdEnded(terminal) ||
  overloadEnded(terminal) ||
  blockedBy(terminal) ||
  silentSkips(terminal).length
    ? undefined
    : terminal.account_move_blocked?.skipped.find(
        (skip) => skip.unread_since && !skip.until,
      );

/** Whether the line on the agent has to be read to its end. */
export const waitsForTry = (terminal: Common_Terminal): boolean =>
  (blockedByOverload(terminal) ?? blockedByReserve(terminal)) !== undefined ||
  silence(terminal) !== undefined;

/** The accounts that still stand in the way, each with its reason. */
export const standingSkips = (terminal: Common_Terminal) =>
  terminal.account_move_blocked?.skipped.filter(
    ({ reason, until }) =>
      until || (reason !== "account_held" && reason !== "model_overloaded"),
  ) ?? [];

/**
 * The same without what the line above them says already: an account whose
 * reserve or whose unknown limits it names, or a program that is asked again,
 * with its time.
 */
export const noticeSkips = (terminal: Common_Terminal) => {
  const first = blockedBy(terminal);
  const said = saidSilent(terminal);
  const unread = unreadForGood(terminal);
  if (!terminal.account_move_blocked) return terminal.account_move_skips ?? [];
  return standingSkips(terminal).filter(
    ({ account_id, reason, until, unanswered }) =>
      account_id !== unread?.account_id &&
      !(
        unanswered &&
        unanswered.client === said?.unanswered?.client &&
        until === said.until
      ) &&
      (first?.reason !== "slowed" ||
        reason !== first.reason ||
        account_id !== first.account ||
        until !== first.until),
  );
};

/**
 * Why the agent waits with a blocked move: a hold, its model, a reserve, or no
 * room anywhere. `tries` and `nowhere` have the words of the last two.
 */
function blockedText(
  terminal: Common_Terminal,
  tries: (until: string) => string,
  nowhere: () => string,
): string {
  const { title } = terminal;
  if (holdEnded(terminal)) return text.moveHoldEnded(title);
  const first = blockedBy(terminal);
  if (first?.reason === "account_held")
    return text.moveHeld(title, first.until);
  if (first?.reason === "model_overloaded")
    return text.moveOverloaded(title, first.until);
  if (first) return tries(first.until);
  return overloadEnded(terminal) ? text.moveStartAgain(title) : nowhere();
}

export const undatedLimitWait = (wait: Common_Terminal["waits"]) =>
  wait?.reason === "limit" && wait.id.startsWith("limit_undated:");

export function isCutTurnRefusal(terminal: Common_Terminal) {
  const signal = terminal.account_move_blocked?.evidence?.signal;
  return (
    signal === "claude_cut_turn_handover" ||
    signal === "claude_cut_turn_codex_failed" ||
    signal === "claude_cut_turn_antigravity_failed"
  );
}

/** The same with what stopped the agent, for a place that has no other line on it. */
export function moveBlockedText(terminal: Common_Terminal): string {
  const { title, account_move_blocked: block } = terminal;
  const signal = block?.evidence?.signal;
  const program =
    signal === "claude_cut_turn_codex_failed"
      ? strings.accounts.clients.codex
      : signal === "claude_cut_turn_antigravity_failed"
        ? strings.accounts.clients.antigravity
        : undefined;
  const reset =
    terminal.agent?.limit?.resets_at ?? terminal.agent?.gate_stop?.resets_at;
  if (
    block &&
    isCutTurnRefusal(terminal) &&
    (reset || undatedLimitWait(terminal.waits))
  ) {
    const first = block.skipped[0];
    const skip = (first && displayedMoveSkipText(first)) || text.moveNowhere;
    const startsWithName = [
      ...Object.values(strings.accounts.clients),
      "Google Cloud",
    ].some((name) => skip.startsWith(name));
    const why = program
      ? text.moveCutTurnProgramFailed(
          program,
          signal === "claude_cut_turn_antigravity_failed",
        )
      : startsWithName
        ? skip
        : skip.replace(/^\p{Lu}/u, (letter) => letter.toLocaleLowerCase());
    const claude = strings.accounts.clients.claude_code;
    return reset
      ? text.moveCutTurn(title, claude, reset, why)
      : text.moveCutTurnUndated(title, claude, why);
  }
  const stop = stoppedByPlan(terminal);
  const silent = silence(terminal);
  if (silent) return `${title}: ${silent}`;
  return blockedText(
    terminal,
    (until) => text.moveTriesAgain(title, until, stop),
    () => text.moveBlocked(title, stop),
  );
}

/**
 * The same in the agent's own tab, which has the room to name the account. While
 * the tab shows what stopped the agent in a line of its own, that is not said
 * twice; without that line, as after the reset, it stands here. `limitShown`: the
 * tab has a line on the limit of the agent's account.
 */
export function moveNoticeText(
  terminal: Common_Terminal,
  label: (account: string) => string,
  now: number,
  limitShown = false,
): string {
  const stopped = stoppedByPlan(terminal);
  const said =
    stopShown(terminal.agent?.gate_stop, now) || (limitShown && !stopped);
  const first = blockedBy(terminal);
  if (first?.reason === "slowed") {
    const next = text.moveKeepsReserve(label(first.account), first.until);
    return said ? next : `${text.sentence(stopped)} ${next}`;
  }
  const silent = silence(terminal);
  if (silent) return said ? silent : `${text.sentence(stopped)} ${silent}`;
  const unread = unreadForGood(terminal);
  if (unread) {
    const start = text.moveLimitsUnknown(label(unread.account_id));
    return said ? start : `${text.sentence(stopped)} ${start}`;
  }
  if (!said) return moveBlockedText(terminal);
  return blockedText(
    terminal,
    (until) =>
      text.sentence(strings.team.stop.noAccountGoesOn(strings.team.at(until))),
    () => text.moveNowhere,
  );
}

// The subscription was shown as paying, and that ended before the move could go
// on (accounts.md 5.1): refused at once, or taken back before the launch.
const BILLING_CHANGED = "billing_changed";

/** The account a move was refused for because its billing is no longer verified. */
export function refusedForBilling(error: unknown): string | undefined {
  const { reason, account_id } = detailsOf(error);
  return reason === BILLING_CHANGED && typeof account_id === "string"
    ? account_id
    : undefined;
}

export const returnedForBilling = (move: Common_AccountMove): boolean =>
  move.outcome === "rolled_back" &&
  move.failure?.details.reason === BILLING_CHANGED;

/**
 * Whether the role's own move has the line, not the plan's word of the last
 * switch: while it runs, and when only it says why it went back, until a later
 * switch. The core makes both ids, UUIDv7, so their order is that of time.
 */
export const ownMoveSpeaks = (
  move: Common_AccountMove,
  planned: { id: string } | null | undefined,
): boolean =>
  !settled(move) ||
  (returnedForBilling(move) && (!planned || planned.id <= move.move_id));

/** The refusal of the owner's target says why that account was refused. */
export const moveErrorText: ErrorTexts = (code, details) => {
  if (code === "conflict" && details.reason === BILLING_CHANGED)
    return text.moveBillingChanged;
  if (code === "move_not_supported" && details.reason === "codex_trust_pending")
    return strings.terminal.role.moveCodexTrustPending;
  // The core does not say which of the two accounts it is.
  if (code === "move_not_supported" && details.reason === "plain_home")
    return text.movePlainHome;
  if (code === "move_not_supported" && details.reason === "limit_just_reached")
    return text.moveJustReached;
  if (
    code === "move_not_supported" &&
    details.reason === "continuation_pending"
  )
    return text.moveUnproven;
  if (code !== "no_move_target") return undefined;
  const one = details.skipped;
  if (typeof one !== "object" || one === null || !("reason" in one))
    return undefined;
  const { reason } = one;
  // The person's own move to an account the role left: adehq has just asked it.
  if (reason === "left_on_limit" && "asked" in one) {
    const until =
      "until" in one && typeof one.until === "string" ? one.until : undefined;
    if (one.asked === "no_room") return text.moveLeftNoRoom(until);
    if (one.asked === "no_answer") return text.moveLeftNoAnswer(until);
  }
  return typeof reason === "string" ? moveSkipText(reason) : undefined;
};

/**
 * What a running move is doing. A Qwen Code move copies nothing: its history
 * is in the folder every created home shares (accounts.md 5.5).
 */
export const moveStepText = (move: Common_AccountMove): string | undefined =>
  move.client === "qwen_code" && move.state === "preparing"
    ? strings.terminal.role.movePreparingShared
    : strings.terminal.role.moveStep[move.state];
