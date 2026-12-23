// The account moves a role tab shows (accounts.md 5): one record per role, the
// newest the core has told, and the line for a refused request.
import type { Common_Account, Common_AccountMove } from "../ipc/wire.generated";
import { strings } from "../strings";
import type { ErrorTexts } from "./errors";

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

/**
 * Another account that a move could use, its origin aside. The core refuses one
 * with an overage or without a sign-in (accounts.md 5.3).
 */
const usable = (
  account: Common_Account,
  currentId: string | undefined,
): boolean => uncharged(account, currentId) && !signedOut(account);

/** The accounts a move by hand offers. */
export function moveTargets(
  accounts: readonly Common_Account[],
  currentId: string | undefined,
): Common_Account[] {
  const current = accounts.find((account) => account.id === currentId);
  if (current && plainHome(current)) return [];
  return accounts.filter(
    (account) => usable(account, currentId) && !plainHome(account),
  );
}

/** Whether an account is left out of the targets for its origin alone. */
export const originBars = (
  accounts: readonly Common_Account[],
  currentId: string | undefined,
): boolean =>
  accounts.some((account) => usable(account, currentId) && plainHome(account));

/** Whether an account without charges is left out for its sign-in. */
export const signInBars = (
  accounts: readonly Common_Account[],
  currentId: string | undefined,
): boolean =>
  accounts.some(
    (account) => uncharged(account, currentId) && signedOut(account),
  );

const text = strings.terminal.role;

export const moveSkipText = (reason: string) =>
  text.moveSkipped[reason] ?? text.autoMoveSkipped[reason];

/** The refusal of the owner's target says why that account was refused. */
export const moveErrorText: ErrorTexts = (code, details) => {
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
