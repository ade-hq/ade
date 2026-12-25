// What a press on a role that waits for its first start would start, in a project with a plan
// (accounts.md 3.4). Its row in the project's list and in the common one say the same.
import { createEffect, createSignal, onSettled } from "solid-js";
import { usePlanMode } from "../accounts/AccountPlanStatus";
import type { Common_AdapterRole } from "../ipc/wire.generated";
import type { Hold } from "../shell/press";
import { strings } from "../strings";
import {
  accountName,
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
} from "./launch-account";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import { rosterModel } from "./roster-model";

export type WaitingLaunch = ReturnType<typeof createWaitingLaunch>;

/** Start a saved, waiting role from any of its launch controls. */
export function startWaitingRole(
  controls: ProjectTerminalActions,
  role: Common_AdapterRole,
  onFailure?: () => void,
  shown: {
    expect_account_id?: string;
    account_id?: string;
    client_chosen?: true;
  } = {},
) {
  controls.mutateRole(
    "agent.start",
    {
      project_id: controls.projectId(),
      role: { key: role.key, title: role.title },
      client: role.client,
      cwd: { kind: "project" },
      ...namedArgs(role),
      ...shown,
    },
    undefined,
    onFailure,
  );
}

/** `hold`: the list draws what the core says after a press, and the press sends what it showed. */
export function createWaitingLaunch(
  controls: ProjectTerminalActions,
  role: () => Common_AdapterRole,
  hold: Hold,
  keepClient: boolean | (() => boolean) = false,
) {
  const keeps = () =>
    typeof keepClient === "function" ? keepClient() : keepClient;
  const [asked, setAsked] = createSignal(0);
  const planMode = usePlanMode({
    actions: controls.accounts,
    projectId: controls.projectId,
    asked,
  });
  const launch = createLaunchPreview({
    actions: controls.accounts,
    args: () =>
      planMode() === "managed"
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
  const mode = hold(planMode);
  const loading = hold(launch.loading);
  const preview = hold(launch.preview);
  /** The core has not named the account yet, so a press starts nothing. */
  const naming = () => mode() === "loading" || loading();
  const account = () => shownAccount(preview());
  /** No account is named. The press of a paused project goes to the core, which weighs it. */
  const unseen = () => mode() !== "none" && !account() && !isPaused(preview());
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
  return {
    naming,
    account,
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
      if (naming()) return strings.accounts.plan.checking;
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
    /** Why the last press started nothing. */
    why: () =>
      unnamed.waiting() && !naming() ? unnamedReason(preview()) : undefined,
    /** A picked account is explicit. The plan's account is an expectation. */
    start(picked?: string) {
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
      startWaitingRole(controls, role(), undefined, {
        ...(picked ? { account_id: picked } : shownArgs(preview())),
        ...(keeps() ? { client_chosen: true } : {}),
      });
    },
  };
}

/**
 * The launch of a row in the project's list. `asks`: the row asks for an account before the first
 * start, as the PM's always does. Another's does once the registry has none for its client and the
 * plan names none either: a role without a model of its own can start on another client's. It then
 * stays so, and the account panel outlives the account it adds. `place`: the row on the screen.
 */
export function createListLaunch(
  controls: ProjectTerminalActions,
  role: () => Common_AdapterRole,
  hold: Hold,
  place: () => HTMLElement | undefined,
) {
  const [asks, setAsks] = createSignal(role().key === "pm");
  const launch = createWaitingLaunch(controls, role, hold, asks);
  createEffect(
    () => {
      const accounts = controls.accounts();
      return (
        !!accounts &&
        !asks() &&
        !launch.naming() &&
        !launch.account() &&
        !accounts.list().some((account) => account.client === role().client)
      );
    },
    (lacks) => {
      if (!lacks) return;
      const start = () =>
        place()?.querySelector<HTMLElement>("[data-waiting-start]");
      // The way to the role may have put the focus on the button that goes now.
      const focused = !!start() && start() === document.activeElement;
      setAsks(true);
      if (focused) onSettled(() => start()?.focus());
    },
  );
  return { launch, asks };
}
