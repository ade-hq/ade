// What a press on a role that waits for its first start would start, in a project with a plan
// (accounts.md 3.4). Its row in the project's list and in the common one say the same.
import { createEffect, createMemo, createSignal, onSettled } from "solid-js";
import { leftToPerson, someFull } from "../accounts/extra-charges";
import { usePlanMode } from "../accounts/AccountPlanStatus";
import { reportedKind } from "../accounts/clients";
import type { AccountActions, CoreActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AdapterRole,
} from "../ipc/wire.generated";
import type { Hold } from "../shell/press";
import { strings } from "../strings";
import { signedIn } from "../wizard/creation";
import { onReturn } from "../wizard/plan-check";
import { canCheckFullPlan } from "./FullLimitConfirmation";
import { isFullReason } from "./holds";
import {
  accountName,
  chargeCheckHint,
  createLaunchPreview,
  createUnnamedPress,
  isPaused,
  launchLine,
  namedArgs,
  needsWholeRow,
  newSessionPair,
  refusedBeforePress,
  shownAccount,
  shownArgs,
  unnamedReason,
  type LaunchPreview,
} from "./launch-account";
import {
  createLegacyResolution,
  describeResolution,
  type ShownResolution,
} from "./legacy-launch";
import { useCore } from "./parts";
import { paymentWarning, shownPayment } from "./payment-terms";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import { rosterModel } from "./roster-model";

export type WaitingLaunch = ReturnType<typeof createWaitingLaunch>;

/** The accounts a card's panel has created. */
const [addedHere, setAddedHere] = createSignal<ReadonlySet<string>>(new Set());
/** By account, the last sign-in tab opened from a card's panel. */
const [signIns, setSignIns] = createSignal<ReadonlyMap<string, string>>(
  new Map(),
);
const watched = new WeakMap<AccountActions, AccountActions>();
/** Sign-in tabs the page's list has shown: one that is no longer there was closed. */
const seenTabs = new Set<string>();

/** The accounts as a card's panel gets them: what it creates and signs in to is remembered. */
export function watchPanel(accounts: AccountActions) {
  const known = watched.get(accounts);
  if (known) return known;
  const note = (account: string, tab: unknown) => {
    if (typeof tab === "string")
      setSignIns((tabs) => new Map(tabs).set(account, tab));
  };
  const wrapped: AccountActions = {
    ...accounts,
    async create(args, track) {
      const account = await accounts.create(args, track);
      setAddedHere((ids) => new Set(ids).add(account.id));
      return account;
    },
    async signIn(account, track) {
      try {
        const tab = await accounts.signIn(account, track);
        note(account, tab);
        return tab;
      } catch (error) {
        // The tab is already running: the panel shows that one.
        if (error instanceof CoreError && error.code === "conflict")
          note(account, error.payload.details.terminal_id);
        throw error;
      }
    },
  };
  watched.set(accounts, wrapped);
  return wrapped;
}

/**
 * The person went through a sign-in and its tab has ended or been closed. Whatever the client then
 * says, or if it says nothing, the account is like any other nobody has checked. A tab not yet seen
 * has not ended: `signIn` may answer before the list has it.
 */
function wentThroughSignIn(core: CoreActions | undefined, account: string) {
  const tab = signIns().get(account);
  if (!tab) return false;
  const listed = core?.terminal(tab);
  if (!listed) return seenTabs.has(tab);
  seenTabs.add(tab);
  return listed.state === "exited" || listed.state === "lost";
}

/**
 * Added here, and its sign-in is still to be done (ADE-809). An older account nobody has checked
 * may well be signed in and starts. So does OpenCode's, whose local models need no sign-in
 * (accounts.md 1.5), and an account with no sign-in to offer: a key, or Antigravity. A sign-in
 * gone through counts only while the client says nothing: a confirmed sign-out still waits.
 */
export function awaitsSignIn(
  core: CoreActions | undefined,
  account: Common_Account,
) {
  return (
    addedHere().has(account.id) &&
    !signedIn(account) &&
    !(
      account.sign_in.state === "unknown" && wentThroughSignIn(core, account.id)
    ) &&
    (account.client === "claude_code" ||
      account.client === "codex" ||
      account.client === "qwen_code") &&
    account.kind === "subscription" &&
    reportedKind(account.sign_in) === "subscription"
  );
}

/**
 * ADE-817: OpenCode 2 has no model list before an account, so its role can wait without a model,
 * and a launch is refused where OpenCode's settings name none either (adapters.md 6.8). A role on
 * a person's own server has its model with the server.
 */
export const lacksModel = (
  role: Pick<Common_AdapterRole, "client" | "model" | "local">,
) => role.client === "open_code2" && !role.model && !role.local;

/**
 * ADE-817: whether a start asks the person for a model. OpenCode starts only on one somebody
 * names: the plan's goes on where nothing is typed and no account is picked, and what is typed
 * stays and is sent. `missing`: asked, and not yet a provider and a model.
 */
export function askedModel(
  client: Common_AccountClient,
  typed: string,
  picked: boolean,
  planModel?: string | null,
) {
  const value = typed.trim();
  const asked = client === "open_code2" && (!!value || picked || !planModel);
  return {
    asked,
    empty: asked && !value,
    missing: asked && !/^[^/]+\/[^/]/.test(value),
  };
}

/** Start a saved, waiting role from any of its launch controls. */
export function startWaitingRole(
  controls: ProjectTerminalActions,
  role: Common_AdapterRole,
  onFailure?: () => void,
  shown: {
    expect_account_id?: string;
    account_id?: string;
    client_chosen?: true;
    /** Chosen on the card of a role that has none. */
    model?: string;
    payment_terms?: Args<"agent.start">["payment_terms"];
  } = {},
  resolution?: ShownResolution,
  keepFullAccountUnpinned?: boolean,
) {
  controls.mutateRole(
    "agent.start",
    {
      project_id: controls.projectId(),
      role: { key: role.key, title: role.title },
      client: role.client,
      cwd: { kind: "project" },
      ...(role.local
        ? {
            local: {
              address: role.local.address,
              model: role.local.model,
              key_id: role.local.key_id,
            },
          }
        : namedArgs(role)),
      ...(role.local
        ? {}
        : shownPayment(controls.client(), resolution?.resolution.account)),
      ...shown,
    },
    undefined,
    onFailure,
    false,
    undefined,
    undefined,
    resolution,
    keepFullAccountUnpinned,
  );
}

/** `hold`: the list draws what the core says after a press, and the press sends what it showed. */
export function createWaitingLaunch(
  controls: ProjectTerminalActions,
  role: () => Common_AdapterRole,
  hold: Hold,
  keepClient: boolean | (() => boolean) = false,
  /** The row asks for an account by itself: the client is chosen only with a picked account. */
  asksAlone?: () => boolean,
  directLegacy?: () => boolean,
  open: () => boolean = () => true,
) {
  const keeps = () =>
    typeof keepClient === "function" ? keepClient() : keepClient;
  const [asked, setAsked] = createSignal(0);
  const planMode = usePlanMode({
    actions: controls.accounts,
    projectId: () => (open() ? controls.projectId() : undefined),
    asked,
  });
  const launch = createLaunchPreview({
    actions: controls.accounts,
    args: () =>
      !role().local && planMode() === "managed"
        ? {
            project_id: controls.projectId(),
            role_id: role().id,
            session: "new",
            ...(keeps() ? { client: role().client } : {}),
            ...namedArgs(role()),
          }
        : undefined,
    version: () => [
      controls.accounts()?.list(),
      controls.accounts()?.projectRevision(controls.projectId()),
      controls.operationError(),
      asked(),
    ],
  });
  const mode = hold(() => (role().local ? ("none" as const) : planMode()));
  const legacy = createLegacyResolution({
    actions: controls.accounts,
    request: () =>
      open() && !role().local && mode() === "none" && directLegacy?.()
        ? {
            project_id: controls.projectId(),
            role_id: role().id,
            client: role().client,
          }
        : undefined,
    session: () => "new",
    refusal: () => controls.startRefusal(role().key),
    retry: controls.launchResolutionRetry,
    version: () => controls.accounts()?.projectRevision(controls.projectId()),
  });
  const shownLegacy = hold(legacy.shown);
  const legacyWords = () =>
    describeResolution(shownLegacy()?.resolution, "new", role().model);
  const loading = hold(launch.loading);
  const preview = hold(launch.preview);
  /** The core has not named the account yet, so a press starts nothing. */
  const naming = () => mode() === "loading" || loading();
  const account = () => shownAccount(preview());
  const canCheckPlanLimit = () =>
    canCheckFullPlan(controls.client(), preview());
  /** A paused plan or a checkable limit still needs the core's answer to a press. */
  const unseen = () =>
    mode() !== "none" &&
    !account() &&
    !isPaused(preview()) &&
    !chargeCheckHint(preview()) &&
    !canCheckPlanLimit();
  const unnamed = createUnnamedPress(unseen);
  /**
   * The client and the model that start. A model of the role's own keeps its client; without one
   * the plan can give any, so nothing is named before the core names it.
   */
  const pair = () => {
    const own = role();
    if (mode() === "none") return own;
    return newSessionPair(preview(), own) ?? (own.model ? own : undefined);
  };
  /** The plan's answer that it starts nobody, where nobody chose an account for the role. */
  const refusal = () => {
    const shown = preview();
    if (!shown || mode() === "none" || naming()) return;
    if (account() || isPaused(shown) || shown.choice?.applies) return;
    return shown;
  };
  const paymentAccounts = hold(() => controls.accounts()?.list() ?? []);
  const paymentAccount = hold(() => {
    const sent = shownArgs(preview());
    const id = sent.expect_account_id;
    return (
      shownLegacy()?.resolution.account ??
      paymentAccounts().find((row) => row.id === id)
    );
  });
  return {
    naming,
    preview,
    account,
    refusal,
    canCheckPlanLimit,
    /** The same where the project's accounts are only full: nothing to set up, only to wait. */
    full: () => {
      const refused = refusal();
      return refused &&
        (isFullReason(refused.reason ?? "") || someFull(refused.skipped))
        ? refused
        : undefined;
    },
    accountRefusal: () => refusedBeforePress(preview(), role().id),
    pair,
    /** The pair in the list's words. */
    model: () => {
      const known = pair();
      if (known) return rosterModel(known);
      return mode() === "managed" && preview()
        ? strings.core.launchAccount.planPicks
        : strings.team.roster.live.accountAtLaunch;
    },
    /** Whether the account is the plan's to name, whatever it names now. */
    planned: () => mode() !== "none",
    /** The account cell holds a sentence, too long for its column. */
    wholeRow: () => !naming() && needsWholeRow(preview()),
    resolved: () => Boolean(legacyWords()),
    cost: () =>
      role().local
        ? undefined
        : (legacyWords()?.cost ??
          paymentWarning(controls.client(), paymentAccount())),
    /** The account a person chose for the role, by its name, whether or not it can start now. */
    chosenAccount: () => {
      const choice = preview()?.choice;
      return choice?.applies
        ? accountName(controls.accounts(), choice.account_id)
        : undefined;
    },
    /** The core answered, and the account is the plan's to give: nobody chose one for the role. */
    accountByPlan: () => {
      const shown = preview();
      return mode() === "managed" && !!shown && !shown.choice?.applies;
    },
    /** The account cell of the row. */
    line: hold(() => {
      if (role().local) return strings.terminal.single.local.source;
      if (naming()) return strings.accounts.plan.checking;
      if (mode() === "none")
        return legacyWords()?.line ?? strings.team.roster.live.accountAtLaunch;
      const line = launchLine(
        preview(),
        "new",
        undefined,
        (id) => accountName(controls.accounts(), id),
        // The row has no list of accounts to send the person to.
        strings.core.paused.noPlanHere,
      );
      return (
        line ??
        (unseen()
          ? unnamedReason(undefined)
          : strings.team.roster.live.accountAtLaunch)
      );
    }),
    asked,
    /** Asks the plan again, as a press that starts nobody does. */
    askAgain: () => setAsked((times) => times + 1),
    /** Why the last press started nothing. */
    why: () =>
      unnamed.waiting() && !naming() ? unnamedReason(preview()) : undefined,
    /** A picked account is explicit. The plan's account is an expectation. */
    start(
      picked?: string,
      model?: string,
      fromCard?: ShownResolution,
      defaultFullAccount?: string,
    ) {
      if (!picked) {
        if (naming()) return;
        // A pause that came during the press is drawn after it.
        if (isPaused(launch.preview()) && !isPaused(preview())) return;
        // The plan may give an account by now, with a client nobody saw: this press only asks.
        if (unseen()) {
          setAsked((times) => times + 1);
          unnamed.made();
          return;
        }
      }
      const resolution = fromCard ?? shownLegacy();
      startWaitingRole(
        controls,
        role(),
        undefined,
        {
          ...(picked ? { account_id: picked } : shownArgs(preview())),
          ...(defaultFullAccount
            ? { expect_account_id: defaultFullAccount }
            : resolution
              ? { expect_account_id: resolution.resolution.binding.account_id }
              : {}),
          ...(keeps() || (asksAlone?.() && (picked || mode() === "none"))
            ? { client_chosen: true }
            : {}),
          ...(model ? { model } : {}),
          ...(role().local
            ? {}
            : shownPayment(
                controls.client(),
                picked || defaultFullAccount
                  ? paymentAccounts().find(
                      (row) => row.id === (picked ?? defaultFullAccount),
                    )
                  : (resolution?.resolution.account ?? paymentAccount()),
              )),
        },
        resolution,
        Boolean(defaultFullAccount),
      );
    },
  };
}

/** A computer that slept keeps no exact time, so a far reset is asked about each hour. */
const LONGEST_WAIT_MS = 3_600_000;

/**
 * Stands for a start that is off until a reset. The core tells no page that the reset has passed,
 * so the plan is asked at that time, each minute after it while there is still no room, and when
 * the person comes back to the window.
 */
export function askAtReset(
  launch: Pick<WaitingLaunch, "askAgain">,
  until: () => string | undefined,
) {
  const reset = createMemo(until);
  onReturn(() => {
    if (reset()) launch.askAgain();
  });
  createEffect(reset, (time) => {
    if (!time) return;
    const at = Date.parse(time);
    let timer: ReturnType<typeof setTimeout>;
    const wait = () => {
      const left = at - Date.now();
      timer = setTimeout(
        () => {
          launch.askAgain();
          wait();
        },
        left > 0 ? Math.min(left + 1_000, LONGEST_WAIT_MS) : 60_000,
      );
    };
    wait();
    return () => clearTimeout(timer);
  });
}

const NOBODY = new Set(["no_eligible_option", "no_account_in_plan"]);
/** The plan answered that it has nobody for the role at all. Any other reason passes. */
export const plansNobody = (preview: LaunchPreview | undefined) =>
  NOBODY.has(preview?.reason ?? "");
/** What the plan says of an account of its own that still has its sign-in to do. */
const NOT_SIGNED_IN = new Set([
  "signed_out",
  "expired",
  "vendor_limit_unknown",
  "billing_unverified",
]);

/**
 * The launch of a row in the project's list. `asks`: the row asks for an account before the first
 * start, as the PM's always does, and so does one that lacks a model, which is chosen there.
 * Another's does once no account can start it. Without a plan: the registry has none for its
 * client, or what there is still awaits the sign-in, and the row then stays so. Under a plan the
 * plan's answer decides: it has nobody for the role, whatever the registry holds, since an account
 * picked outside the plan still starts, it leaves the account to the person,
 * or the account it gives awaits its sign-in. No room now or
 * a failed answer is not «no account»: the row goes back once the plan can start it, but not while
 * `setInUse` says a person is at work in its card. `place`: the row on the screen.
 */
export function createListLaunch(
  controls: ProjectTerminalActions,
  role: () => Common_AdapterRole,
  hold: Hold,
  place: () => HTMLElement | undefined,
  open: () => boolean,
) {
  const core = useCore();
  const always = role().key === "pm" || lacksModel(role());
  const [alone, setAlone] = createSignal(false);
  const [inUse, setInUse] = createSignal(false);
  const launch = createWaitingLaunch(
    controls,
    role,
    hold,
    always,
    alone,
    () => !always && !alone(),
    open,
  );
  /** Whether the row is to ask by itself; `undefined` leaves it as it is. */
  const wanted = () => {
    const accounts = controls.accounts();
    // A role on a person's own server starts without an account.
    if (!open() || always || role().local || !accounts || launch.naming())
      return undefined;
    const list = accounts.list();
    const waits = (account: Common_Account) => awaitsSignIn(core, account);
    const own = list.filter((account) => account.client === role().client);
    const none = own.every(waits);
    // Without a plan it asks for good: the account panel outlives the account it adds.
    if (!launch.planned()) return alone() || none;
    const preview = launch.preview();
    if (!preview) return undefined;
    const named = shownAccount(preview);
    if (named) {
      const account = list.find((account) => account.id === named);
      return account && waits(account);
    }
    if (plansNobody(preview)) return true;
    // Only the person starts there, and the card says so with both ways out.
    if (leftToPerson(preview.skipped, role().client, list)) return true;
    return own.length > 0 && none && NOT_SIGNED_IN.has(preview.reason ?? "");
  };
  createEffect(
    () => {
      const next = wanted();
      return next === false && inUse() ? undefined : next;
    },
    (next) => {
      if (next === undefined || next === alone()) return;
      // The row's start button, or the whole card that stands for it.
      const start = () =>
        place()?.querySelector<HTMLElement>("[data-waiting-start]");
      const focused = !!start()?.contains(document.activeElement);
      setAlone(next);
      // The focus moves to the new control; the page stays where the person has it.
      if (focused) onSettled(() => start()?.focus({ preventScroll: true }));
    },
  );
  return { launch, asks: () => always || alone(), setInUse };
}
