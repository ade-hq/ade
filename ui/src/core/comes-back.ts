// What adehq does about an agent that has stopped, in place of the bare state
// of its tab (recovery.md): it is starting the agent again, waits for the next
// try, waits for somebody, or has given up.
import { createSignal } from "solid-js";
import type {
  Common_AccountClient,
  Common_RoleRecovery,
  Common_Terminal,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { clientNames } from "../terminal/agents";

type RecoveryLast = NonNullable<Common_RoleRecovery["last"]>;
type SuccessorCharges = NonNullable<RecoveryLast["successor_charges"]>;

export type ComesBack =
  | { kind: "starting" }
  /** The core tries again by itself; `at` is null once that time has come. */
  | {
      kind: "waiting";
      at: string | null;
      reason: string | null;
      resetAccount?: string;
    }
  /** No try succeeds before somebody has acted; `account` names whose sign-in. */
  | { kind: "held"; reason: string; account?: string }
  | {
      kind: "failed";
      reason: string | null;
      successorCharges?: SuccessorCharges;
    }
  /** The recovery was called off, and nobody else starts the agent. */
  | { kind: "off"; reason: string };

/**
 * The waits that end only when a person acts. The core looks at them again as
 * at every other wait (`schedule_wait` in supervisor/duty.rs), but each look
 * is refused until then, and after a day it gives up.
 */
const personActs = new Set([
  "project_paused",
  "invalid_pick_policy",
  "session_open",
  "sign_in",
  "claude_copy_approval",
  // The one try by time failed, so only the person starts the agent.
  "try_failed",
]);

let accountLabel: (id: string) => string | undefined = () => undefined;

/** Where the name of an account comes from, for a sign-in, a copy or a reset. */
export function nameAccounts(lookup: (id: string) => string | undefined) {
  accountLabel = lookup;
}

/** The displayed name of an account, or undefined if it is not in the list. */
export const knownAccountName = (id: unknown): string | undefined =>
  typeof id === "string" ? accountLabel(id) : undefined;

/** The name of an account, for a sentence about it. */
export const accountNamed = (id: unknown): string =>
  knownAccountName(id) ?? strings.accounts.start.unknownAccount;

/** Nothing for an account that is not in the list here. */
function waitedAccount(recovery: Common_RoleRecovery): string | undefined {
  const id = recovery.waiting_account_id;
  return id ? accountLabel(id) : undefined;
}

/** Ends of a recovery that leave the agent down though nobody stopped it. */
const calledOff = new Set([
  "policy_off",
  "policy_removed",
  "authority_changed",
  "core_restart",
]);

/**
 * What setTimeout can take; a longer wait would end at once, over and over.
 * The core looks again within eight days (`deadline_at`), but by its own
 * clock, and a phone's can be far behind.
 */
const longest = 2 ** 31 - 1;

/** Moments of a next try that a shown state still waits for. */
const awaited = new Set<string>();
const [passed, setPassed] = createSignal(0);

/**
 * The time of a try that is still to come. Every state that shows it is drawn
 * again when it comes: the core takes the agents one after another and says
 * nothing about one until its own try has ended, which can take minutes.
 */
function toCome(next: string | null): string | null {
  passed();
  if (!next) return null;
  const left = Date.parse(next) - Date.now();
  if (!(left > 0)) return null;
  if (!awaited.has(next)) {
    awaited.add(next);
    setTimeout(
      () => {
        awaited.delete(next);
        setPassed((count) => count + 1);
      },
      Math.min(left, longest),
    );
  }
  return next;
}

/** Nothing when the agent runs, or when its plain state says it all. */
export function comesBack(
  terminal: Common_Terminal,
  recovery: Common_RoleRecovery | undefined,
): ComesBack | undefined {
  const agent = terminal.agent;
  // A launcher outside adehq owns the session: adehq refuses even its person.
  if (!agent || !recovery || recovery.authority === "outside") return undefined;
  const launches =
    recovery.state === "starting" || recovery.state === "verifying";
  if (terminal.state === "running")
    return launches && agent.state === "starting"
      ? { kind: "starting" }
      : undefined;
  if (launches) return { kind: "starting" };
  if (recovery.state === "waiting") {
    const { next_check_at: next, waiting: reason } = recovery;
    // Under a duty role the core only keeps the deadline.
    if (recovery.authority !== "ade")
      return reason ? { kind: "held", reason } : undefined;
    if (reason && personActs.has(reason))
      return { kind: "held", reason, account: waitedAccount(recovery) };
    const at = toCome(next);
    if (reason === "limit" && recovery.waiting_reset_account_id) {
      const resetAccount = accountLabel(recovery.waiting_reset_account_id);
      const reset = toCome(recovery.waiting_reset_at ?? null);
      if (resetAccount && reset)
        return { kind: "waiting", at: reset, reason, resetAccount };
    }
    return at || reason
      ? { kind: "waiting", at, reason }
      : { kind: "starting" };
  }
  // An outcome from before the last start or stop says nothing about this one.
  const last = recovery.last;
  if (
    recovery.state !== "idle" ||
    !last ||
    Date.parse(last.at) < Date.parse(agent.state_since)
  )
    return undefined;
  if (last.outcome === "failed")
    return last.successor_charges
      ? {
          kind: "failed",
          reason: last.reason,
          successorCharges: last.successor_charges,
        }
      : { kind: "failed", reason: last.reason };
  return last.outcome === "cancelled" &&
    last.reason &&
    calledOff.has(last.reason)
    ? { kind: "off", reason: last.reason }
    : undefined;
}

/** Whether adehq itself has the agent, so that nobody is asked to press Start. */
export function adehqReturns(
  terminal: Common_Terminal | undefined,
  recovery: Common_RoleRecovery | undefined,
): boolean {
  const kind = terminal && comesBack(terminal, recovery)?.kind;
  return kind === "waiting" || kind === "starting";
}

/** «Ждёт сброса лимита», in the words of the role's «Восстановление». */
function waitsFor(
  reason: string,
  account?: string,
  client?: Common_AccountClient,
): string | undefined {
  const words = strings.control.recovery;
  // Nothing is waited for: the words say what the person does.
  if (reason === "claude_copy_approval")
    return words.waitingCopyApproval(account);
  if (reason === "try_failed") return words.tryFailed;
  if (reason === "extra_charges_unanswered" && client)
    return words.comesBack.waitingForCharges(clientNames[client]);
  const known =
    reason === "sign_in" && account
      ? words.waitingSignIn(account)
      : words.waiting[reason];
  return known ? words.waitingFor(known) : undefined;
}

/** The same from the recovery itself; nothing for a reason without words. */
export function recoveryWaitsFor(
  recovery: Common_RoleRecovery,
  client?: Common_AccountClient,
): string | undefined {
  return recovery.waiting
    ? waitsFor(recovery.waiting, waitedAccount(recovery), client)
    : undefined;
}

/** The state in every list; nothing where the plain state stays. */
export function comesBackLabel(back: ComesBack): string | undefined {
  const words = strings.control.recovery;
  switch (back.kind) {
    case "waiting":
      if (back.reason === "key_locked") return waitsFor(back.reason);
      if (back.reason === "extra_charges_unanswered")
        return words.states.waiting;
      if (back.at && back.resetAccount)
        return words.comesBack.nextOn(back.resetAccount, back.at);
      return back.at ? words.comesBack.next(back.at) : words.comesBack.later;
    case "held":
      return waitsFor(back.reason, back.account) ?? words.states.waiting;
    case "off":
      return undefined;
    default:
      return words.comesBack[back.kind];
  }
}

/**
 * The state in the list of projects, which has a few words' room: only what
 * adehq does by itself. Nothing where the plain state stays.
 */
export function comesBackShort(back: ComesBack): string | undefined {
  switch (back.kind) {
    case "starting":
      return strings.shell.card.agentState.starting;
    case "waiting":
      return back.reason === "extra_charges_unanswered"
        ? strings.control.recovery.states.waiting
        : strings.control.recovery.comesBack.short;
    default:
      return undefined;
  }
}

/** The reason shown in both the tab and the recovery settings. */
export function recoveryReasonWords(
  reason: string | null,
  client?: Common_AccountClient,
): string | undefined {
  if (!reason) return undefined;
  const recovery = strings.control.recovery;
  const words = recovery.reasons[reason];
  if (reason !== "client_not_installed") return words;
  const name = client && clientNames[client];
  return name ? words?.replace("{client}", name) : recovery.missingAgentProgram;
}

export function successorChargeNote(charges: SuccessorCharges): string {
  const text = strings.control.recovery;
  return text.successorCharges(
    text.successorAccountNames(charges.possible),
    text.successorAccountNames(charges.unchecked),
  );
}

export function freshRecoveryNote(
  last: RecoveryLast | null | undefined,
): string | undefined {
  if (last?.outcome !== "recovered") return undefined;
  const { freshSession, freshAfterBilling: text } = strings.control.recovery;
  if (last.fresh_session) {
    const { switched_to } = last.fresh_session;
    const first = switched_to
      ? freshSession.switched(clientNames[switched_to])
      : freshSession.sameProgram;
    return `${first} ${freshSession.withContext}`;
  }
  if (last.reason === "fresh_after_billing_with_context")
    return text.withContext;
  if (last.reason === "fresh_after_billing_without_context")
    return text.withoutContext;
  return undefined;
}

/** Under the state in the tab: why, and what the person has to do. */
export function comesBackNote(
  back: ComesBack,
  client?: Common_AccountClient,
): string | undefined {
  const words = strings.control.recovery;
  const { act, because, press } = words.comesBack;
  if (
    (back.kind === "waiting" || back.kind === "held") &&
    back.reason === "antigravity_subscription_unverified"
  ) {
    const proof = strings.accounts.antigravity.proof;
    return `${proof.missing} ${back.kind === "waiting" ? proof.retry : proof.checkSignIn}`;
  }
  switch (back.kind) {
    case "starting":
      return undefined;
    case "waiting":
      return back.reason ? waitsFor(back.reason, undefined, client) : undefined;
    case "held":
      if (back.reason === "claude_copy_approval")
        return strings.overview.limits.projectAccounts;
      return back.account
        ? words.comesBack.signInTo(back.account)
        : act[back.reason];
    default: {
      if (back.kind === "failed" && back.successorCharges)
        return successorChargeNote(back.successorCharges);
      if (back.reason === "handover_transcript_unavailable")
        return words.unreadableConversation;
      if (back.reason === "extra_charges_unchecked")
        return words.comesBack.chargesUnchecked;
      if (back.reason === "client_not_installed") {
        return words.comesBack.installMissingProgram(
          client && clientNames[client],
          strings.terminal.role.start,
        );
      }
      const why = recoveryReasonWords(back.reason, client);
      const todo = [
        back.reason ? act[back.reason] : undefined,
        press(strings.terminal.role.start),
      ];
      return [why ? because(why) : undefined, ...todo]
        .filter((part) => part !== undefined)
        .join(" ");
    }
  }
}
