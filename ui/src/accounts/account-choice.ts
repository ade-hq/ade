// Which accounts a project works on, as the page edits it (accounts.md 3.4). The core stores a plan
// of two ordered lists or `accounts: "all"`; a person ticks accounts in one list.
import type {
  Common_Account,
  Common_AccountPlanAutomaticAccount as AutomaticAccount,
  Common_AccountPlan as Plan,
  Common_AccountPlanEntry as Entry,
  Common_AccountPlanOverflow as Overflow,
} from "../ipc/wire.generated";
import type { WorkingAgent } from "../overview/working-agents";
import type { strings } from "../strings";
import { paidByKey } from "./clients";
import {
  askedAccounts,
  lastNoWithoutCurrentAnswer,
  payerUnseen,
  signedInByToken,
} from "./extra-charges";
import { notStopped, unmeasured } from "./unmeasured";

export interface ChosenAccount {
  /** Taken only when the others have no room. */
  spare: boolean;
  week: number | null;
  five: number | null;
  maximum: Overflow["maximum"];
  /** Not shown here: it stops nothing, and what was saved stays. */
  spendCap: Entry["spend_cap"];
}

export interface AccountChoice {
  /** All connected subscriptions, also those connected later. */
  all: boolean;
  autoMove: boolean;
  /** Every connected account, so that a tick moves no row. */
  order: readonly string[];
  chosen: Readonly<Record<string, ChosenAccount>>;
}

const fresh: ChosenAccount = {
  spare: false,
  week: null,
  five: null,
  maximum: null,
  spendCap: null,
};

type Accounts = readonly Common_Account[];

/**
 * The chosen accounts in their order, then the subscriptions, then the paid keys. The core's order
 * for «all»: the default account of each program first, then the oldest, as the list has them.
 */
export function rowOrder(first: readonly string[], accounts: Accounts) {
  const connected = new Set(accounts.map(({ id }) => id));
  const rest = accounts.filter(({ id }) => !first.includes(id));
  return [
    ...first.filter((id) => connected.has(id)),
    ...[true, false].flatMap((main) =>
      rest
        .filter(
          (one) => one.kind === "subscription" && !!one.is_default === main,
        )
        .map(({ id }) => id),
    ),
    ...rest.filter(({ kind }) => kind !== "subscription").map(({ id }) => id),
  ];
}

/** What is saved. An account removed from adehq is no row and leaves with the next save. */
export function choiceOf(
  plan: Plan | null,
  accounts: Accounts,
  /** The list of a project that has no plan, in its order. */
  before: readonly string[] = [],
): AccountChoice {
  // A new project without a choice of its own works on all subscriptions.
  if (!plan)
    return {
      all: true,
      autoMove: true,
      order: rowOrder(before, accounts),
      chosen: {},
    };
  const all = plan.accounts === "all";
  const chosen: Record<string, ChosenAccount> = {};
  if (!all) {
    for (const row of plan.allowed)
      chosen[row.account_id] = {
        ...fresh,
        week: row.limit_share_percent,
        five: row.five_hour_share_percent,
        spendCap: row.spend_cap,
      };
    for (const row of plan.overflow)
      chosen[row.account_id] = { ...fresh, spare: true, maximum: row.maximum };
  }
  return {
    all,
    autoMove: plan.auto_move,
    order: rowOrder(
      [...plan.allowed, ...plan.overflow].map((row) => row.account_id),
      accounts,
    ),
    chosen,
  };
}

/** The connected accounts of the choice, in its order. */
export const chosenIds = (choice: AccountChoice, accounts: Accounts) =>
  rowOrder(choice.order, accounts).filter((id) => choice.chosen[id]);

export function planOf(choice: AccountChoice, accounts: Accounts): Plan {
  if (choice.all)
    return {
      accounts: "all",
      auto_move: choice.autoMove,
      allowed: [],
      overflow: [],
    };
  const plan: Plan = { auto_move: choice.autoMove, allowed: [], overflow: [] };
  for (const id of chosenIds(choice, accounts)) {
    const row = choice.chosen[id]!;
    const client = accounts.find((account) => account.id === id)!.client;
    if (row.spare)
      plan.overflow.push({ account_id: id, client, maximum: row.maximum });
    else
      plan.allowed.push({
        account_id: id,
        client,
        spend_cap: row.spendCap,
        limit_share_percent: row.week,
        five_hour_share_percent: row.five,
      });
  }
  return plan;
}

export const samePlan = (
  a: AccountChoice,
  b: AccountChoice,
  accounts: Accounts,
) =>
  JSON.stringify(planOf(a, accounts)) === JSON.stringify(planOf(b, accounts));

/**
 * Another answer to «which accounts». The ticks stay while the person looks at the other one, and
 * the first list starts with `first`, in that order.
 */
export function withAll(
  choice: AccountChoice,
  all: boolean,
  accounts: Accounts,
  first: readonly string[],
  /** What stood on an account before this choice. */
  kept: (id: string) => Partial<ChosenAccount> = () => ({}),
): AccountChoice {
  if (all || chosenIds(choice, accounts).length > 0) return { ...choice, all };
  const connected = first.filter((id) => accounts.some((one) => one.id === id));
  return {
    ...choice,
    all,
    chosen: Object.fromEntries(
      connected.map((id) => [id, { ...fresh, ...kept(id) }]),
    ),
    order: rowOrder(connected, accounts),
  };
}

export function toggled(
  choice: AccountChoice,
  id: string,
  /** The project's old limit: it stood on every account, so it stands on this one too. */
  limit: number | null = null,
): AccountChoice {
  const chosen = { ...choice.chosen };
  if (chosen[id]) delete chosen[id];
  else chosen[id] = { ...fresh, week: limit };
  return { ...choice, chosen };
}

export function changed(
  choice: AccountChoice,
  id: string,
  part: Partial<ChosenAccount>,
): AccountChoice {
  const row = choice.chosen[id];
  return row
    ? { ...choice, chosen: { ...choice.chosen, [id]: { ...row, ...part } } }
    : choice;
}

/** `id` goes to the place of `target`, which moves on towards where it came from. */
export function moved(
  choice: AccountChoice,
  id: string,
  target: string | undefined,
  accounts: Accounts,
): AccountChoice {
  // One connected since the choice was opened has a row, and no place in its order yet.
  const order = rowOrder(choice.order, accounts);
  const from = order.indexOf(id);
  const to = target === undefined ? -1 : order.indexOf(target);
  if (from < 0 || to < 0 || from === to) return choice;
  order.splice(from, 1);
  order.splice(to, 0, id);
  return { ...choice, order };
}

/** Whether adehq may start an agent there by itself, as far as the account's own state tells. */
export const pickable = (account: Common_Account) =>
  account.kind === "subscription" &&
  account.overage === "none" &&
  !signedInByToken(account) &&
  !paidByKey(account) &&
  !payerUnseen(account) &&
  !account.antigravity_google_cloud &&
  (account.client !== "antigravity" || account.sign_in.state === "signed_in") &&
  account.limit_ceiling_percent !== 0 &&
  account.home.state === "ok" &&
  !account.home.changed &&
  !unmeasured(account) &&
  account.sign_in.state !== "signed_out" &&
  account.sign_in.state !== "expired";

/**
 * How many subscriptions nobody has answered for, among those adehq could pick by itself, and which
 * it leaves out whatever the answer: those signed in with a token, and the programs that never show
 * who pays.
 */
export function uncheckedCharges(accounts: Accounts) {
  const all = askedAccounts(accounts);
  const token = all.filter(signedInByToken).map(({ label }) => label);
  const rest = all.filter(
    (account) => account.overage !== "possible" && !signedInByToken(account),
  );
  const unseen = rest.filter(payerUnseen).map(({ client }) => client);
  const asked = rest.filter((account) => !payerUnseen(account));
  const unchecked = asked.filter(({ overage }) => overage === "unknown").length;
  return {
    unchecked,
    checked: asked.length - unchecked,
    token,
    unseen,
    of: rest.length + token.length,
  };
}

export const automaticCount = (rows: readonly AutomaticAccount[]) =>
  rows.some(({ catalogue_pending }) => catalogue_pending)
    ? null
    : rows.filter(({ reason }) => reason === null).length;

/**
 * The line over the list: how many of its subscriptions adehq picks by itself, and why not the rest.
 * One that can charge extra counts, and only its own row says why. One signed in with a paid key does
 * not count: paid keys are no part of «all subscriptions».
 */
export function chargesLine(
  accounts: Accounts,
  rows: readonly AutomaticAccount[],
  words: typeof strings.accounts,
): string | null {
  const checked = automaticCount(rows);
  if (checked === null) return null;
  const of = rows.filter(
    ({ charge_note }) => charge_note !== "possible",
  ).length;
  if (checked === of) return null;
  const token: string[] = [];
  const programs: string[] = [];
  let unchecked = 0;
  let recheck = 0;
  for (const { account_id, charge_note } of rows) {
    const account = accounts.find(({ id }) => id === account_id);
    if (charge_note === "unchecked") {
      if (account && lastNoWithoutCurrentAnswer(account)) recheck++;
      else unchecked++;
    }
    if (!account) continue;
    if (charge_note === "token") token.push(account.label);
    if (charge_note === "payer_unseen")
      programs.push(words.clients[account.client]);
  }
  if (token.length === of) return words.extraCharges.byToken(token);
  if (programs.length === of)
    return programs.map(words.choice.unseen).join(" ");
  if (of === 1 && unchecked === 1) return words.choice.oneUnchecked;
  if (unchecked === of) return words.choice.noneChecked;
  if (!checked && !unchecked && !recheck && !token.length && !programs.length)
    return words.plan.noCandidate;
  const others =
    rows.length - checked - unchecked - token.length - programs.length;
  const summary = words.choice.few(
    checked,
    rows.length,
    token,
    programs,
    others,
  );
  return recheck
    ? `${summary} ${words.choice.recheckCharges(recheck)}`
    : summary;
}

/** The accounts of the choice: all subscriptions, or the ticked ones. */
export const accountsOf = (choice: AccountChoice, accounts: Accounts) =>
  accounts.filter((account) =>
    choice.all ? account.kind === "subscription" : choice.chosen[account.id],
  );

/** The limits that saving «all subscriptions» ends: one common week limit, or several. */
export function endedLimits(saved: AccountChoice): number | "several" | null {
  const rows = Object.values(saved.chosen);
  if (!rows.some((row) => (row.week ?? row.five ?? row.maximum) !== null))
    return null;
  const week = rows[0]!.week;
  return week !== null &&
    rows.every(
      (row) => row.week === week && row.five === null && row.maximum === null,
    )
    ? week
    : "several";
}

/**
 * Agents outside «all» whose account it did not hold before: one that a person named for them stays
 * theirs. A list keeps nobody outside it, whoever named the account.
 */
export const outsideBefore = (
  choice: AccountChoice,
  before: ReadonlySet<string>,
  accounts: Accounts,
  agents: readonly WorkingAgent[],
) => {
  if (!choice.all) return [];
  const kept = new Set(accountsOf(choice, accounts).map(({ id }) => id));
  return agents.flatMap(({ roleId, accountId }) =>
    roleId && !kept.has(accountId) && !before.has(accountId) ? [roleId] : [],
  );
};

/**
 * Whose agents lose their account with this choice, and whether one of its other accounts can take
 * them. The core decides at the end of their turn; this says it before the save.
 */
export function leaving(
  choice: AccountChoice,
  /** The accounts that the saved choice holds. */
  before: ReadonlySet<string>,
  accounts: Accounts,
  agents: readonly WorkingAgent[],
  /** Agents on an account that a person named for them: beside «all» they keep it. */
  named: (roleId: string) => boolean,
  /** Accounts on hold: adehq starts nobody there until it ends. */
  held: (accountId: string) => boolean = () => false,
) {
  const kept = accountsOf(choice, accounts);
  const gone = agents.flatMap((agent) => {
    const account = accounts.find(({ id }) => id === agent.accountId);
    return agent.roleId &&
      account &&
      !kept.includes(account) &&
      (!choice.all || before.has(account.id) || !named(agent.roleId))
      ? [{ agent, account }]
      : [];
  });
  // Nobody sees the end of a turn there, so adehq stops nothing by itself.
  const stopped = gone.filter(({ account }) => !notStopped(account.client));
  return {
    names: stopped.map(({ agent }) => agent.name),
    accounts: [...new Set(stopped.map(({ account }) => account.label))],
    goOn:
      choice.autoMove &&
      kept.some((account) => pickable(account) && !held(account.id)),
    unstopped: [
      ...new Set(
        gone
          .filter(({ account }) => notStopped(account.client))
          .map(({ account }) => account.client),
      ),
    ],
  };
}
