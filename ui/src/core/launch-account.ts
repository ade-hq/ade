// The account a role starts on in a project with a plan (accounts.md 3.4): said before the press,
// sent with it, and the words of a refusal about it.
import { createEffect, createMemo, createSignal, type Signal } from "solid-js";
import { modelName } from "../clients/model-name";
import { entryName, modelEntry } from "../clients/model-entry";
import { clientFacts } from "../accounts/clients";
import {
  accountLimitLeft,
  hasAccountLimitDetail,
  previewLimitLeft,
} from "../accounts/limit-left";
import {
  labelsOf,
  leftReason,
  leftToPerson,
  type LeftToPerson,
} from "../accounts/extra-charges";
import { paidBilling, usesPaidBilling } from "../accounts/paid-billing";
import { refusedUnasked, unmeasuredName } from "../accounts/unmeasured";
import type { PlanAtLimit, PlanMode } from "../accounts/AccountPlanStatus";
import { sameStamp } from "../data/kept";
import type { AccountActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountModelOption,
  Common_AdapterRole,
  Common_PaidElsewhere,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { chosenClientLine, endsWithReset } from "./holds";
import {
  createEarlyChargeCheck,
  previewChargeAccounts,
} from "./launch-charge-check";
import { isOwnServerModel } from "./roster-model";

const text = strings.core.launchAccount;
const paused = strings.core.paused;

type Asked = Args<"account.plan.preview">;
export type LaunchPreview = Result<"account.plan.preview"> & {
  /** The names of the accounts that adehq leaves to the person. */
  left?: LeftToPerson<string>;
};
export type LaunchSession = "new" | "resume";
type Name = (accountId: string) => string;

/** Whether the form lets the launch order choose the account. */
export function usesAccountLaunchOrder(
  accounts: readonly Common_Account[],
  selection: {
    mode?: PlanMode;
    account?: string;
    requiresChoice?: boolean;
  },
): boolean {
  return (
    (selection.mode ?? "none") === "none" &&
    !selection.account &&
    !selection.requiresChoice &&
    accounts.length > 0
  );
}

export function accountName(actions: AccountActions | null, id: string) {
  return (
    actions?.list().find((account) => account.id === id)?.label ??
    strings.accounts.start.unknownAccount
  );
}

/** An answer that names no account, with the names of those that only the person starts. */
export function withCharged(
  preview: Result<"account.plan.preview">,
  actions: Pick<AccountActions, "list">,
): LaunchPreview {
  if (preview.next || preview.charge_check || !preview.skipped?.length)
    return preview;
  const found = leftToPerson(preview.skipped, undefined, actions.list());
  return found ? { ...preview, left: labelsOf(found) } : preview;
}

/**
 * What the core would start, asked while `args` gives a press to ask about. An answer stays only
 * for the press it was asked for: another one is never shown or sent in its place.
 */
export function createLaunchPreview(input: {
  actions: () => AccountActions | null;
  args: () => Asked | undefined;
  /** The values that can change the answer without changing the request. */
  version: () => readonly unknown[];
  /** An older answer can stand only for the same launch context. */
  scope?: () => unknown;
  /** A start form or menu is open. Previews used only as descriptions make no extra reads. */
  checkCharges?: () => boolean;
}) {
  const [refresh, setRefresh] = createSignal(0);
  const key = () => {
    const args = input.args();
    return args && JSON.stringify(args);
  };
  const request = createMemo(
    () => {
      const actions = input.actions();
      const connection = actions?.shownConnection();
      return [
        actions,
        key(),
        connection,
        input.scope?.(),
        refresh(),
        ...input.version(),
      ] as const;
    },
    { equals: sameStamp },
  );
  const [answer, setAnswer] = createSignal<{
    stamp: ReturnType<typeof request>;
    key: string;
    preview?: LaunchPreview;
    receivedAt: number;
  }>();
  let asked:
    { stamp: ReturnType<typeof request>; pending: boolean } | undefined;
  createEffect(request, (stamp) => {
    const [actions, key] = stamp;
    if (!actions || !key) return;
    // An earlier lookup of this press failed, and this one may name the account after all.
    setAnswer((held) =>
      held?.key === key && !held.preview ? undefined : held,
    );
    const current = { stamp, pending: true };
    asked = current;
    const finish = (preview?: LaunchPreview) => {
      if (!current.pending || request() !== stamp) return;
      current.pending = false;
      setAnswer({ stamp, key, preview, receivedAt: performance.now() });
    };
    actions.previewPlan(JSON.parse(key) as Asked).then(
      (preview) => finish(withCharged(preview, actions)),
      // The press goes without the account then, and the core still picks it.
      () => finish(),
    );
    return () => {
      current.pending = false;
    };
  });
  const own = () => {
    const held = answer();
    const [actions, key, connection, scope] = request();
    return held &&
      held.key === key &&
      held.stamp[0] === actions &&
      held.stamp[2] === connection &&
      held.stamp[3] === scope
      ? held
      : undefined;
  };
  if (input.checkCharges) {
    const open = input.checkCharges;
    createEarlyChargeCheck(input.actions, () => {
      if (!open()) return;
      const preview = own()?.preview;
      return preview ? previewChargeAccounts(preview) : [];
    });
  }
  return {
    preview: () => own()?.preview,
    currentPreview: () => {
      const held = own();
      return held?.stamp === request() ? held?.preview : undefined;
    },
    loading: () => key() !== undefined && own() === undefined,
    /** Reuse a recent answer or wait for the next answer to this request. */
    checkFresh(maxAge: number) {
      const stamp = request();
      const [actions, key] = stamp;
      if (!actions || !key) return;
      const previous = own();
      if (asked?.stamp === stamp && !asked.pending) {
        if (previous && performance.now() - previous.receivedAt < maxAge)
          return;
        setRefresh((revision) => revision + 1);
      }
      return () => {
        const next = own();
        return !next || next === previous || next.key !== key;
      };
    },
  };
}

/** The account the press starts on. `byPlan`: the person goes back to the plan. */
export function shownAccount(
  preview: LaunchPreview | undefined,
  byPlan = false,
): string | undefined {
  const choice = byPlan ? undefined : preview?.choice;
  return choice?.applies ? choice.account_id : preview?.next?.account_id;
}

/** What use of the account named for this start may cost. */
export function launchCostHint(
  preview: LaunchPreview | undefined,
  role: LaunchPair,
  listed: readonly Common_Account[] | undefined,
): string | undefined {
  return accountCostHint(launchCostAccount(preview, role, listed));
}

export function launchCostAccount(
  preview: LaunchPreview | undefined,
  role: LaunchPair,
  listed: readonly Common_Account[] | undefined,
): Common_Account | undefined {
  if (preview?.choice?.applies && preview.choice.reason) return undefined;
  if (isOwnServerModel(newSessionPair(preview, role)?.model)) return undefined;
  const accountId = shownAccount(preview);
  return listed?.find((entry) => entry.id === accountId);
}

export const antigravityCloudWarning = (account: Common_Account | undefined) =>
  account?.client === "antigravity" && account.antigravity_google_cloud
    ? strings.core.antigravityRoute.warning
    : undefined;

export function conversationPayerWarning(
  payer: Common_PaidElsewhere | undefined,
  account: Common_Account | undefined,
  start: { client?: Common_AccountClient; resume: boolean },
): string | undefined {
  if (!payer) return;
  if (
    payer.kind === "key" &&
    !payer.path &&
    !payer.variable &&
    account &&
    usesPaidBilling(account)
  )
    return;
  const words = strings.waiting.payer;
  const warning = words.unknown(payer);
  if (payer.path || payer.variable) return warning;
  const client = account?.client ?? start.client;
  const advice =
    client === "codex" && start.resume
      ? words.resumeCodex
      : client === "claude_code" && payer.kind === "way"
        ? words.signInClaude
        : words.retry;
  return `${warning} ${advice}`;
}

export function accountCostHint(
  account: Common_Account | undefined,
  context?: "full-limit",
): string | undefined {
  if (!account) return undefined;
  const cloud = antigravityCloudWarning(account);
  if (cloud) return cloud;
  const billing = paidBilling(account);
  if (billing === "paid") return text.paidStart;
  if (billing === "unknown") return text.maybePaidStart;
  if (account.overage === "possible")
    return context === "full-limit"
      ? text.overageStart
      : text.overagePossible(account.label);
  if (account.overage === "unknown")
    return context === "full-limit"
      ? strings.accounts.extraCharges.unchecked
      : text.overageUnknown(account.label);
}

/**
 * The core has answered, and a press by this answer would start nobody. A paused project says so
 * itself, and a chosen account that cannot start has its own refusal.
 */
export const startsNobody = (
  preview: LaunchPreview | undefined,
  byPlan = false,
) =>
  preview !== undefined &&
  !isPaused(preview) &&
  preview.charge_check === undefined &&
  shownAccount(preview, byPlan) === undefined;

/** The model and the effort of a role that waits: asked in the preview, then sent by the press. */
export function namedArgs(role: {
  model?: string | null;
  effort?: string | null;
}) {
  return {
    ...(role.model ? { model: role.model } : {}),
    ...(role.effort ? { effort: role.effort } : {}),
  };
}

/** What the press sends of the account it showed. */
export function shownArgs(preview: LaunchPreview | undefined) {
  const account = shownAccount(preview);
  return account ? { expect_account_id: account } : {};
}

/**
 * The first item of an account list: the plan and the account it gives now. `chosen`: the client
 * that the person picked, which the plan was asked for.
 */
export function planItem(
  preview: LaunchPreview | undefined,
  name: Name,
  chosen?: Common_AccountClient,
) {
  if (!preview) return strings.accounts.plan.title;
  const next = preview.next;
  if (next) return text.byPlan(name(next.account_id));
  if (chargeCheckHint(preview)) return strings.accounts.plan.title;
  // A sentence is no value of a list: it stands under the field (`chargedHint`).
  return preview.left && !isPaused(preview) && !isOverloaded(preview)
    ? strings.wizard.core.pickAccount
    : noAccount(preview, chosen);
}

/** Under a field that asks for an account: whose it is to start, and why adehq does not choose. */
export const chargedHint = (preview: LaunchPreview | undefined) =>
  preview?.left &&
  !chargeCheckHint(preview) &&
  !preview.next &&
  !isPaused(preview) &&
  !isOverloaded(preview)
    ? `${leftReason(preview.left)}.`
    : undefined;

export const chargeCheckHint = (preview: LaunchPreview | undefined) =>
  preview?.charge_check &&
  !preview.next &&
  !preview.choice?.applies &&
  !isPaused(preview) &&
  !isOverloaded(preview)
    ? text.byPlanChargeCheck
    : undefined;

function noAccount(
  preview: LaunchPreview,
  chosen?: Common_AccountClient,
): string {
  if (isPaused(preview)) return paused.planItem;
  if (isOverloaded(preview)) return text.byPlanOverloaded;
  const check = chargeCheckHint(preview);
  if (check) return check;
  if (preview.left) return leftReason(preview.left);
  const client = chosen && strings.accounts.clients[chosen];
  if (client && preview.reason === "no_account_in_plan")
    return text.byPlanNoAccountOf(client);
  if (client && preview.reason === "client_not_in_table")
    return text.byPlanNoModelFor(client);
  return text.byPlanNone;
}

/** ADE-519: slowing down near a limit is why the plan names no account. A pause comes before it. */
export const isSlowed = (preview: LaunchPreview) =>
  !!preview.slowed_from && !isPaused(preview);

/**
 * `launchLine` says that no account of the plan has room and when one will, and does not speak of
 * an account or of the person's choice.
 */
export const saysNoRoom = (preview: LaunchPreview | undefined) =>
  preview !== undefined &&
  preview.charge_check === undefined &&
  (isSlowed(preview) || (!isPaused(preview) && endsWithReset(preview))) &&
  shownAccount(preview) === undefined;

/** The same on a line of its own, with the time of the next try. */
function noAccountLine(
  preview: LaunchPreview,
  chosen?: Common_AccountClient,
): string {
  const until = preview.retry_at ?? undefined;
  const check = chargeCheckHint(preview);
  if (check) return check;
  if (isSlowed(preview)) return text.byPlanSlowed(until);
  if (isOverloaded(preview)) return text.byPlanOverloadedLine(until);
  if (isPaused(preview)) return noAccount(preview);
  if (preview.left) return `${noAccount(preview)}.`;
  if (!chosen) return until ? text.byPlanNoneUntil(until) : noAccount(preview);
  // The plan's item locks the model, so only an account can be chosen beside it.
  return chosenClientLine(
    strings.accounts.clients[chosen],
    preview.reason,
    until,
    text.chosenClient.noModelLocked,
  );
}

/** What a person picked: a client, or none, which leaves it to the plan. */
export type ClientPick = { client?: Common_AccountClient };

/**
 * ADE-620: the client the person picked in a start form, which opens on the one they chose for the
 * role before. `undefined`: nobody chose, and a plan gives the client.
 */
export function createClientPick(
  /** `null` while nobody chose, `undefined` while the roles are not read. */
  saved: () => Common_AccountClient | null | undefined,
  [pick, setPick]: Signal<ClientPick | undefined> = createSignal<ClientPick>(),
) {
  // Roles that are not read say nothing, as on a lost connection: what was read last holds.
  const kept = createMemo<Common_AccountClient | null | undefined>((last) => {
    const now = saved();
    return now === undefined ? last : now;
  });
  // A choice saved since, by a start or in the agent's menu, is newer than the pick. The first one
  // read is not: it was saved before.
  createEffect(kept, (_, before) => {
    if (before !== undefined) setPick(undefined);
  });
  const picked = () => {
    const own = pick();
    return own ? own.client : (kept() ?? undefined);
  };
  return [
    picked,
    (client: Common_AccountClient | undefined) => {
      setPick(client ? { client } : {});
    },
  ] as const;
}

/**
 * What the client field of a project with a plan means for the agent at a limit (ADE-620): of the
 * client that a person chose, or of the plan, on which the field stands without one. Until the plan
 * is read nothing is said.
 */
export function clientAtLimit(
  plan: PlanAtLimit | undefined,
  chosen: Common_AccountClient | undefined,
  onPlan: boolean,
): string | undefined {
  if (!plan) return undefined;
  const words = strings.terminal.single;
  if (chosen) {
    const name = strings.accounts.clients[chosen];
    return plan === "waits" ? words.clientWaits(name) : words.clientStays(name);
  }
  return onPlan && plan === "changes_client" ? words.clientFromPlan : undefined;
}

/**
 * A press while the plan's item names no account starts nothing, it asks the plan again.
 * `waiting`: from such a press until an account comes or another start is picked.
 */
export function createUnnamedPress(unnamed: () => boolean) {
  const [waiting, setWaiting] = createSignal(false);
  createEffect(unnamed, (still) => {
    if (!still) setWaiting(false);
  });
  return {
    waiting,
    made: () => setWaiting(unnamed()),
    /** Another client was picked, and no press asked about it yet. */
    forget: () => setWaiting(false),
  };
}

/** Why such a press started nothing; without a preview the core gave no answer. */
export const unnamedReason = (
  preview: LaunchPreview | undefined,
  chosen?: Common_AccountClient,
) =>
  preview
    ? noAccountLine(preview, chosen)
    : strings.terminal.single.limitsNoAnswer;

/** `models`: the list of the account the plan names. It names a model better than its id does. */
export const planModelName = (
  next: LaunchPreview["next"] | undefined,
  models: readonly Common_AccountModelOption[] | undefined,
  named?: string,
) => {
  if (!next?.model || (named !== undefined && next.account_id !== named))
    return undefined;
  const entry = modelEntry(models ?? [], next.model);
  return entry ? entryName(entry) : modelName(next.model);
};

/**
 * What a new agent on the plan's item starts with: the plan sets the model and the effort, and the
 * client unless the person picked it (`chosen`). `named`: the account the item names, which the
 * core's last refusal can change before the next preview is in.
 */
export function planPick(
  next: LaunchPreview["next"] | undefined,
  named: string | undefined,
  models: readonly Common_AccountModelOption[] | undefined,
  chosen?: Common_AccountClient,
): string | undefined {
  if (!next || next.account_id !== named) return undefined;
  const name = planModelName(next, models);
  if (!name) return undefined;
  return chosen
    ? text.planModel(name)
    : text.planPick(strings.accounts.clients[next.client], name);
}

/** The option keeps its label and exposes the second line as a description. */
export const limitDetails = (hint: string | undefined) => ({
  hint,
  description: hint,
});

const accountLimitModel = (
  client: Common_AccountClient,
  selection?: LaunchPair,
) => (selection?.client === client ? (selection.model ?? "") : "");

/** The closed control describes a named account's known quota or billing. */
export const describeAccountLimit = (
  account: Common_Account | undefined,
  selection: LaunchPair,
  now: number,
) =>
  !!account &&
  hasAccountLimitDetail(
    account,
    accountLimitModel(account.client, selection),
    now,
  );

/**
 * The accounts that a start form offers: the picked client's own, or those of every client under
 * its name while the plan gives the client.
 */
export const accountOptions = (
  listed: readonly Common_Account[],
  everyClient: boolean,
  selection?: LaunchPair,
  now = Date.now(),
) =>
  listed.map((account) => {
    const { id, label, client } = account;
    const model = accountLimitModel(client, selection);
    const hint = accountLimitLeft(account, model, now);
    return {
      value: id,
      label,
      ...limitDetails(hint),
      ...(everyClient ? { group: strings.accounts.clients[client] } : {}),
    };
  });

/** The plan has already named this account and model in the preview. */
export function previewAccountHint(
  preview: LaunchPreview | undefined,
  accounts: readonly Common_Account[] | undefined,
  now: number,
) {
  const next = preview?.next;
  const account = next && accounts?.find(({ id }) => id === next.account_id);
  if (!next || !account) return undefined;
  return previewLimitLeft(account, next.model, now);
}

export type ModelNames = {
  client: Common_AccountClient;
  model?: string;
  effort?: string;
};

/**
 * The model and the effort named in a start form. Each holds only on the client it was named on,
 * since an account picked by name can bring another client.
 */
export function createNamedModel(
  client: () => Common_AccountClient,
  initial?: ModelNames,
  [named, setNamed]: Signal<ModelNames | undefined> = createSignal(initial),
) {
  const own = () => (named()?.client === client() ? named() : undefined);
  const model = () => own()?.model ?? "";
  return {
    model,
    effort: () => own()?.effort ?? "",
    setModel: (value: string) => setNamed({ client: client(), model: value }),
    setEffort: (value: string) =>
      setNamed({ client: client(), model: model(), effort: value }),
    clear: () => setNamed(undefined),
  };
}

/** Accounts of these clients, one client after another. */
export const accountsOf = (
  listed: readonly Common_Account[] | undefined,
  clients: readonly Common_AccountClient[],
) =>
  clients.flatMap((client) =>
    (listed ?? []).filter((account) => account.client === client),
  );

/** A client and its model; without a model it starts on its own default. */
export type LaunchPair = Pick<Common_AdapterRole, "client" | "model">;

/**
 * What a new session of the role runs. The plan sets the client and the model; an account the
 * person chose keeps the role's model on the role's own client. `undefined`: the core names nobody.
 */
export function newSessionPair(
  preview: LaunchPreview | undefined,
  role: LaunchPair,
): LaunchPair | undefined {
  const choice = preview?.choice;
  if (choice?.applies)
    return choice.client === role.client
      ? { client: role.client, model: role.model }
      : { client: choice.client, model: null };
  const next = preview?.next;
  return next ? { client: next.client, model: next.model || null } : undefined;
}

/** The client of the account the plan's item names. */
export function planClient(
  next: LaunchPreview["next"] | undefined,
  named: string | undefined,
  listed: readonly Common_Account[] | undefined,
): Common_AccountClient | undefined {
  if (next && next.account_id === named) return next.client;
  return listed?.find(({ id }) => id === named)?.client;
}

/** The project is on pause: only the person starts an agent there, and knows of it first. */
export const isPaused = (preview: LaunchPreview | undefined) =>
  preview?.reason === "project_paused";

/** The provider has no capacity for the model now (pick.md, "An overloaded model"). */
export const isOverloaded = (preview: LaunchPreview | undefined) =>
  preview?.reason === "capacity_block";

/** The line of a waiting role is a sentence then, too long for the account's column. */
export const needsWholeRow = (preview: LaunchPreview | undefined) =>
  isPaused(preview) || isOverloaded(preview);

/**
 * Of an overloaded model that the person named. The press starts it all the same, so this is said
 * before it.
 */
export const overloadedLine = (preview: LaunchPreview | undefined) =>
  isOverloaded(preview) && preview?.next
    ? strings.core.overloaded.named(modelName(preview.next.model))
    : undefined;

export function choiceReason(
  reason: unknown,
  until: unknown,
  client?: Common_AccountClient,
): string {
  if (
    reason === "ceiling_unknown" &&
    client &&
    !clientFacts[client].useMeasured
  )
    return strings.accounts.unmeasured.reason(unmeasuredName(client));
  const words = text.reasons;
  const at = typeof until === "string" ? until : undefined;
  switch (reason) {
    case "vendor_limit_reached":
    case "restore_limit":
    case "reading_full":
    case "left_on_limit":
      return at ? words.limitUntil(at) : words.limit;
    case "ceiling_reached":
      return words.ceiling;
    case "share_reached":
      return words.share;
    case "overflow_maximum_exceeded":
      return words.reserve;
    case "vendor_limit_unknown":
    case "ceiling_unknown":
    case "share_unknown":
    case "overflow_maximum_unknown":
    case "reading_unknown":
      return words.unread;
    case "account_held":
      return at ? words.held(at) : words.unavailable;
    case "signed_out":
    case "expired":
      return words.signedOut;
    default:
      return words.unavailable;
  }
}

/** The line under an action, before the press. */
export function launchLine(
  preview: LaunchPreview | undefined,
  session: LaunchSession,
  current: string | undefined,
  name: Name,
  /** Said of a paused project whose plan gives no account. */
  noPlan: string = paused.noPlan,
): string | undefined {
  if (!preview) return undefined;
  const line = accountLine(preview, session, current, name);
  if (isPaused(preview))
    return line === undefined ? noPlan : paused.starts(line);
  if (line === undefined)
    return chargeCheckHint(preview) ?? noAccountLine(preview);
  const starts = !(preview.choice?.applies && preview.choice.reason);
  const overloaded = starts ? overloadedLine(preview) : undefined;
  return overloaded ? `${overloaded} ${line}` : line;
}

/** `undefined`: neither the person's choice nor the plan gives an account. */
function accountLine(
  { choice, next }: LaunchPreview,
  session: LaunchSession,
  current: string | undefined,
  name: Name,
): string | undefined {
  if (choice?.applies) {
    const account = name(choice.account_id);
    if (choice.reason)
      return text.chosenBlocked(
        account,
        choiceReason(choice.reason, choice.retry_at, choice.client),
      );
    return session === "new"
      ? text.newChosen(account)
      : text.sameChosen(account);
  }
  if (!next) return undefined;
  const account = name(next.account_id);
  if (session === "new") return text.newByPlan(account);
  if (choice) return text.sameNotCarried(account, name(choice.account_id));
  return current && current !== next.account_id
    ? text.sameMoved(account)
    : text.same(account);
}

/** What the core says about a refusal; empty for any other failure. */
export function details(error: unknown): Record<string, unknown> {
  return error instanceof CoreError ? error.payload.details : {};
}

/**
 * The refusal the core would give: the press shows it at once, asks nothing about a running agent
 * and sends nothing, so the agent works on until the person takes one of the two ways out.
 */
export function refusedBeforePress(
  preview: LaunchPreview | undefined,
  roleId: string,
): CoreError | undefined {
  const choice = preview?.choice;
  if (!choice?.applies || !choice.reason) return undefined;
  const { account_id, reason, retry_at } = choice;
  return new CoreError({
    code: "account_unusable",
    message: "The chosen account cannot start",
    retryable: false,
    admitted: false,
    details: {
      chosen_by: "person",
      role_id: roleId,
      account_id,
      reason,
      ...(retry_at ? { retry_at } : {}),
    },
  });
}

/** The account that would have started instead of the one the form showed. */
export function changedAccount(error: unknown): string | undefined {
  const { reason, account_id } = details(error);
  return reason === "account_changed" && typeof account_id === "string"
    ? account_id
    : undefined;
}

/** The preview may still show the silent account. Only the refusal names its replacement. */
export function resumeAfterChange(
  attempted: AttemptedLaunch | undefined,
  error: unknown,
) {
  if (
    attempted?.op !== "agent.relaunch" ||
    attempted.args.session !== "resume" ||
    attempted.args.account_id ||
    attempted.args.by_plan
  )
    return;
  // The role is already on its current generation. Use that tab's ordinary action.
  if (typeof details(error).current === "number") return;
  const account = changedAccount(error);
  if (!account) return;
  return {
    role: attempted.args.role_id,
    // Retrying by the plan would clear even a choice that does not apply now.
    offer: (preview: LaunchPreview | undefined) =>
      preview?.choice === null ? account : undefined,
  };
}

/** The client of a start that somebody chose, for the plan's preview of the same start. */
export const askedClient = (args: Args<"agent.start">) =>
  args.client_chosen && args.client ? { client: args.client } : {};

/** `changedAccount` for a form on `chosen`: a refusal of a start on another choice says nothing. */
export function changedOn(
  chosen: Common_AccountClient | undefined,
  error: unknown,
  attempted: AttemptedLaunch | undefined,
): string | undefined {
  const asked =
    attempted?.op === "agent.start"
      ? askedClient(attempted.args).client
      : undefined;
  return asked === chosen ? changedAccount(error) : undefined;
}

/**
 * A refusal about the account in words; undefined for every other error. `running`: the role's
 * earlier agent works on. `replacing`: its replacement was refused, not a restart.
 */
export function launchErrorText(
  error: unknown,
  name: Name,
  running = false,
  replacing = false,
  client?: (id: string) => Common_AccountClient | undefined,
) {
  const { reason, chosen_by, account_id, expected_account_id, ...rest } =
    details(error);
  if (typeof account_id !== "string") return undefined;
  const account = name(account_id);
  if (chosen_by === "person") {
    const unasked = refusedUnasked("account_unusable", details(error));
    if (unasked && !running) return unasked;
    const why = choiceReason(
      reason,
      rest.until ?? rest.resets_at ?? rest.retry_at,
      client?.(account_id),
    );
    return running
      ? text.refusedRunning(account, why, replacing)
      : text.refused(account, why);
  }
  if (reason !== "account_changed" || typeof expected_account_id !== "string")
    return undefined;
  const from = name(expected_account_id);
  return running
    ? text.changedRunning(from, account, replacing)
    : text.changed(from, account);
}

/** The start or the relaunch that was refused, to send it again by the plan. */
export type AttemptedLaunch =
  | {
      op: "agent.start";
      args: Args<"agent.start">;
      onSuccess?: (result: Result<"agent.start">) => void;
    }
  | {
      op: "agent.relaunch";
      args: Args<"agent.relaunch">;
      /** Pressed in «Заменить агента», with or without a pack. */
      replaces?: boolean;
      /** Pressed in the project's «Агенты» row. */
      roster?: true;
    };
