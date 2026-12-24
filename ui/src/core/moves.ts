// The account moves a role tab shows (accounts.md 5): one record per role, the
// newest the core has told, and the line for a refused request.
import type {
  Common_Account,
  Common_AccountMove,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";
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
  account.overage === "none";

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

export function moveSkipText(reason: string, until?: string) {
  if (until && reason === "account_held") return text.moveSkippedHeld(until);
  if (until && reason === "slowed") return text.moveSkippedSlowed(until);
  return text.moveSkipped[reason] ?? text.autoMoveSkipped[reason];
}

const heldSkips = (terminal: Common_Terminal) =>
  terminal.account_move_blocked?.skipped.filter(
    (skip) => skip.reason === "account_held",
  ) ?? [];

/**
 * Whether an account that kept the agent waiting is free again. The core takes
 * `until` away when the hold is lifted or has run out.
 */
export const holdEnded = (terminal: Common_Terminal): boolean =>
  heldSkips(terminal).some((skip) => !skip.until);

/** When the first hold ends that keeps a stopped or limited agent where it is. */
export const blockedByHold = (terminal: Common_Terminal): string | undefined =>
  holdEnded(terminal)
    ? undefined
    : heldSkips(terminal)
        .flatMap((skip) => skip.until ?? [])
        .sort()[0];

/** The accounts that still stand in the way, each with its reason. */
export const standingSkips = (terminal: Common_Terminal) =>
  terminal.account_move_blocked?.skipped.filter(
    (skip) => skip.reason !== "account_held" || skip.until,
  ) ?? [];

/** Why the agent waits with a blocked move: a hold, or no room anywhere. */
export function moveBlockedText(terminal: Common_Terminal): string {
  if (holdEnded(terminal)) return text.moveHoldEnded(terminal.title);
  const until = blockedByHold(terminal);
  return until
    ? text.moveHeld(terminal.title, until)
    : text.moveBlocked(terminal.title);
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
  (returnedForBilling(move) && (!planned || planned.id === move.move_id));

/** The refusal of the owner's target says why that account was refused. */
export const moveErrorText: ErrorTexts = (code, details) => {
  if (code === "conflict" && details.reason === BILLING_CHANGED)
    return text.moveBillingChanged;
  if (code === "move_not_supported" && details.reason === "codex_trust_pending")
    return strings.terminal.role.moveCodexTrustPending;
  // The core does not say which of the two accounts it is.
  if (code === "move_not_supported" && details.reason === "plain_home")
    return text.movePlainHome;
  if (code !== "no_move_target") return undefined;
  const one = details.skipped;
  const reason =
    typeof one === "object" && one !== null && "reason" in one
      ? one.reason
      : undefined;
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
