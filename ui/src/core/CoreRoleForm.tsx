import { createStartLimits } from "../usage/start-limits";
import {
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  untrack,
} from "solid-js";
import {
  createModelOptions,
  heldModelOptions,
  ModelPicker,
} from "../clients/ModelPicker";
import { accountClients as everyClient } from "../accounts/clients";
import { createClientChoice } from "../clients/ClientChoice";
import { ClientMark } from "../clients/ClientMark";
import { HooksQuestion } from "../clients/HooksQuestion";
import { CoreError, newOpId } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AdapterRole,
} from "../ipc/wire.generated";
import { RoleFieldRow } from "./RoleFieldRow";
import { LocalServerField } from "./LocalServerField";
import { SettingsSwitch } from "../components/SettingsSwitch";
import { Dropdown } from "../shell/Dropdown";
import { createPress } from "../shell/press";
import { strings } from "../strings";
import { createMinuteClock } from "../team/stop";
import { FirstTaskField, TeamRoleField } from "../team/FirstMessage";
import { shownRoleTitle } from "../team/role-titles";
import { availableRoleName } from "../team/team-source";
import { firstMessage, type Introduced } from "../team/first-message";
import { RoleForm } from "../team/RoleForm";
import { clientNames } from "../terminal/agents";
import { ClientSetup } from "../wizard/ClientSetup";
import {
  problemText,
  roleTitle,
  setupLabel,
  setupNeed,
  signedIn,
} from "../wizard/creation";
import {
  PermissionWarning,
  RoleProfileFields,
  WorktreeSandboxField,
  ClientStays,
} from "./RoleControl";
import { shownLanguage, speaksWithOwner } from "./answer-language";
import {
  profilePatch,
  shownPermission,
  type RoleProfileValues,
} from "./role-permission";
import { ManagedLaunchNotice } from "./RoleTabHeader";
import { usePlanRead } from "../accounts/AccountPlanStatus";
import {
  antigravityCloudWarning,
  accountName,
  accountOptions,
  describeAccountLimit,
  details as refusalDetails,
  limitDetails,
  previewAccountHint,
  accountsOf,
  chargeCheckHint,
  changedOn,
  clientAtLimit,
  createClientPick,
  createLaunchPreview,
  createNamedModel,
  createUnnamedPress,
  isPaused,
  planClient,
  chargedHint,
  planItem,
  planPick,
  planModelName,
  shownAccount,
  unnamedReason,
  usesAccountLaunchOrder,
} from "./launch-account";
import { createClientPrompts } from "./client-prompts";
import {
  createLegacyResolution,
  DEFAULT_ACCOUNT_WAIT_MS,
} from "./legacy-launch";
import {
  createChargeProgress,
  createEarlyChargeCheck,
  pressChargeAccount,
} from "./launch-charge-check";
import { reasonText, type ErrorTexts } from "./errors";
import {
  availableTeam,
  keyAfterRefusal,
  nextPress,
  roleChoice,
  roleKey,
  roleRights,
  teamAround,
} from "./sent-role";
import { askedModel, lacksModel } from "./waiting-launch";
import { canCheckFullPlan } from "./FullLimitConfirmation";
import { StartError } from "./StartError";
import {
  ChooseLaunchAccount,
  createAnswerView,
  PressNote,
  Progress,
} from "./parts";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import {
  accountChoice,
  createRoleDraft,
  folderChoice,
  goneAccount,
  goneChoice,
  goneOption,
  type Choice,
  type RoleDraft,
} from "./start-draft";

// The clients «Писать в диалоге» is offered for, as the core's
// `check_launch_client` admits them. A client that gets the mode joins both.
const dialogueClients: readonly Common_AccountClient[] = ["claude_code"];

export function writesInDialogue(client: Common_AccountClient) {
  return dialogueClients.includes(client);
}

export type RoleLaunchDefaults = {
  client: Common_AccountClient;
  model?: string;
  effort?: string;
  account_id?: string;
  resume?: Omit<
    NonNullable<Args<"agent.start">["resume_from_session"]>,
    "confirm_stop"
  >;
};

export const adoptionText: ErrorTexts = (code, details) => {
  const reason = details.reason ?? code;
  const messages = strings.team.roster.live.adoptionErrors;
  return typeof reason === "string" && Object.hasOwn(messages, reason)
    ? messages[reason]
    : undefined;
};

export const adoptionReason = (error: unknown) =>
  error instanceof CoreError
    ? adoptionText(error.payload.code, error.payload.details)
    : undefined;

export function CoreRoleForm(props: {
  controls: ProjectTerminalActions;
  defaults?: RoleLaunchDefaults;
  single?: boolean;
  /** The sandbox project starts nobody on an account, so no launch order is read for it. */
  sandbox?: true;
  /** The surrounding roster shows the project's operation state. */
  hideOperation?: boolean;
  /** Kept by the page around the form; without it the choices go with the form. */
  draft?: RoleDraft;
  /** The roles of the project, to know what became of the one sent from here. */
  roles?: readonly Common_AdapterRole[];
  onClose: () => void;
}) {
  const draft = untrack(() => props.draft) ?? createRoleDraft();
  const text = strings.terminal.single;
  const live = strings.team.roster.live;
  const title = createUniqueId();
  const clientId = createUniqueId();
  const clientStaysId = createUniqueId();
  const accountId = createUniqueId();
  const chooseAccountId = createUniqueId();
  const planPickId = createUniqueId();
  const chargedId = createUniqueId();
  const unchosenId = createUniqueId();
  const pausedAccountId = createUniqueId();
  const confirmStopHintId = createUniqueId();
  const warningId = createUniqueId();
  /** ADE-620: the client the person picked. Without a pick a plan gives the client. */
  const [picked, setPicked] = createClientPick(
    () =>
      props.single && !props.defaults?.resume
        ? props.controls.savedChoice("agent")
        : undefined,
    draft.client,
  );
  const ownClient = () => picked() ?? props.defaults?.client ?? "claude_code";
  const givenAccount: Choice | undefined = props.defaults?.account_id
    ? {
        id: props.defaults.account_id,
        name: accountName(props.controls.accounts(), props.defaults.account_id),
      }
    : undefined;
  const [ownAccount, setAccount] = givenAccount
    ? createSignal<Choice | undefined>(givenAccount)
    : draft.account;
  const [sandbox, setSandbox] = draft.sandbox;
  const [language, setLanguage] = draft.language;
  const [permission, setPermission] = draft.permission;
  const saved = (): RoleProfileValues =>
    props.single
      ? props.controls.savedProfile("agent", startClient())
      : props.controls.newRoleProfile(startClient());
  const [managed, setManaged] = draft.managed;
  const [ownFolder, setFolder] = draft.folder;
  const folder = () => ownFolder()?.id ?? "";
  const folderId = createUniqueId();
  const goneAccountId = createUniqueId();
  const goneFolderId = createUniqueId();
  const mode = () =>
    sandbox() ?? (props.single ? props.controls.savedSandbox("agent") : "off");
  const resume = () => props.defaults?.resume;
  const linkedFolder = () => {
    const source = resume();
    const id = source
      ? props.controls.terminals().find((tab) => tab.id === source.terminal_id)
          ?.worktree_id
      : folder();
    return props.controls.worktrees().find((tree) => tree.id === id)?.id;
  };
  const linked = () => linkedFolder() !== undefined;
  const sandboxBlocked = () =>
    mode() === "worktree" &&
    (!props.controls.worktreeSandbox()?.available || !linked());
  const startsFresh = () => resume()?.session_id === null;
  const submitLabel = () => {
    if (props.single)
      return resume() && !startsFresh()
        ? strings.terminal.role.resume
        : strings.team.global.startNewAgent;
    if (resume()) return startsFresh() ? live.startNew : live.resumeAsRole;
  };
  /** ADE-628: a new session of a team's role gets a first message; another one has had its own. */
  const introduces = () => !resume() && !props.single;
  const roleControl = () => props.controls.roleControl();
  const [sentKey, setSentKey] = draft.key;
  const roles = () => props.roles ?? props.controls.projectRoles();
  const team = () =>
    availableTeam(sentKey(), roles() ?? [], props.controls.terminals());
  const teamChoice = createMemo(() =>
    roles() ? roleChoice(team(), draft.area[0](), draft.kind[0]()) : undefined,
  );
  const showLanguage = () =>
    props.single ||
    speaksWithOwner(
      teamChoice()?.kind,
      managed() && writesInDialogue(startClient()),
    );
  const choose = (kind: Introduced) => {
    draft.kind[1](kind);
    if (kind === "pm" && !draft.name[0]().trim())
      draft.name[1](availableRoleName("PM", team().map(shownRoleTitle)));
  };
  const [prompt, setPrompt] = draft.task;
  const [confirmed, setConfirmed] = createSignal(false);
  const busy = () => props.controls.busy();
  const chargeProgress = createChargeProgress(
    props.controls.awaitsCore,
    props.controls.trackChargeCheck,
  );
  // ADE-485: a new role of a project with a plan starts on the plan's account, named here.
  const [asked, setAsked] = createSignal(0);
  const { mode: planMode, atLimit } = usePlanRead({
    actions: props.controls.accounts,
    projectId: props.controls.projectId,
    asked,
  });
  const planned = () => planMode() === "managed";
  const planGivesClient = () => planned() && !resume() && !picked();
  /** The client that a start from here keeps for the role. */
  const stays = () => (planned() && !resume() ? picked() : undefined);
  const choice = createClientChoice(
    props.controls.accounts,
    () => !resume(),
    true,
  );
  const [useLocal, setUseLocal] = draft.local;
  const [destination, setDestination] = draft.destination;
  const local = () => useLocal() && !resume();
  /** The client field stands on «По плану». */
  const onPlan = () => planGivesClient() && !selectedAccount();
  const clientLine = () => clientAtLimit(atLimit(), stays(), onPlan());
  /** Whose accounts the field offers. */
  const accountClients = () =>
    planGivesClient() ? choice.open() : [ownClient()];
  const accounts = () =>
    accountsOf(props.controls.accounts()?.list(), accountClients());
  const pickedAccount = (listed = accounts()) =>
    listed.find((entry) => entry.id === ownAccount()?.id);
  const selectedAccount = (listed = accounts()) =>
    pickedAccount(listed)?.id ?? "";
  const unoffered = () =>
    resume() || local()
      ? undefined
      : goneAccount(ownAccount(), props.controls.accounts()?.list(), {
          known: planMode() !== "loading",
          clients: accountClients(),
          byPlan: planGivesClient(),
          given: givenAccount,
        });
  const goneFolder = () =>
    resume()
      ? undefined
      : goneChoice(
          ownFolder(),
          props.controls.client() && props.controls.worktrees(),
        );
  const gone = () => Boolean(unoffered() || goneFolder());
  /** The client of the form's own fields: an account picked by name brings its client. */
  const client = () =>
    local() ? "open_code2" : (pickedAccount()?.client ?? ownClient());
  const named = createNamedModel(
    client,
    props.defaults,
    props.defaults ? undefined : draft.named,
  );
  const limitNow = createMinuteClock(() => !local() && !resume());
  const launch = createLaunchPreview({
    actions: props.controls.accounts,
    checkCharges: () => !local() && !resume(),
    args: () =>
      !local() && planned() && !resume()
        ? {
            project_id: props.controls.projectId(),
            target: "new_agent",
            ...(picked() ? { client: picked() } : {}),
          }
        : undefined,
    version: () => [
      props.controls.accounts()?.list(),
      props.controls.accounts()?.projectRevision(props.controls.projectId()),
      props.controls.operationError(),
      asked(),
    ],
  });
  createEarlyChargeCheck(props.controls.accounts, () => {
    const account = local() || resume() ? undefined : selectedAccount();
    return account ? [account] : undefined;
  });
  /** The first item has no account yet, so the form starts nothing on it. */
  const naming = () =>
    !local() &&
    !resume() &&
    !selectedAccount() &&
    (planMode() === "loading" || launch.loading());
  /** The core's own answer to the last press is newer than the list's. */
  const changed = () =>
    changedOn(
      picked(),
      props.controls.operationError(),
      props.controls.attemptedLaunch(),
    );
  const nameOf = (id: string) => accountName(props.controls.accounts(), id);
  const firstAccount = () => {
    if (!planned()) {
      const order = shownLaunchOrder();
      return order
        ? strings.terminal.single.launchOrderAccount(order.account.label)
        : text.launchOrder;
    }
    const now = changed();
    return now
      ? strings.core.launchAccount.byPlan(nameOf(now))
      : planItem(launch.preview(), nameOf, picked());
  };
  /** The account the plan's item names. */
  const planAccount = () =>
    planned() ? (changed() ?? shownAccount(launch.preview())) : undefined;
  const press = createPress();
  // The press sends the account the form showed; the core refuses a changed one.
  const shownAccounts = press.hold(accounts);
  const shownPlanAccount = press.hold(planAccount);
  const chargeHint = press.hold(() =>
    planned() && !local() && !resume() && !selectedAccount() && !busy()
      ? chargeCheckHint(launch.preview())
      : undefined,
  );
  const chargesToCheck = press.hold(() =>
    !local() && !resume() && planned() && !selectedAccount()
      ? pressChargeAccount(
          launch.preview(),
          props.controls.accounts()?.list(),
          picked(),
        )
      : undefined,
  );
  const shownPaused = press.hold(() => isPaused(launch.preview()));
  const unnamed = createUnnamedPress(
    () =>
      planMode() !== "none" &&
      !resume() &&
      !selectedAccount() &&
      !planAccount() &&
      !chargesToCheck(),
  );
  const unnamedWhy = press.hold(() =>
    unnamed.waiting() && !naming()
      ? unnamedReason(launch.preview(), picked())
      : undefined,
  );
  /** On the plan's item the plan sets the model, the effort and a client that nobody picked. */
  const byPlan = press.hold(
    () => !local() && planned() && !resume() && !selectedAccount(),
  );
  /** Only the person starts on these accounts, so the field asks for one. */
  const charged = press.hold(() =>
    byPlan() && !planAccount() ? chargedHint(launch.preview()) : undefined,
  );
  const [unchosen, setUnchosen] = createSignal(false);
  createEffect(charged, (line) => {
    if (!line) setUnchosen(false);
  });
  /** The client a press starts, which the rest of the form follows. */
  const startClient = press.hold(() =>
    local()
      ? "open_code2"
      : picked() ||
        (byPlan() &&
          planClient(
            launch.preview()?.next,
            planAccount(),
            props.controls.accounts()?.list(),
          )) ||
        chargesToCheck()?.client ||
        client(),
  );
  /** Without a plan and without a picked account the core's launch order names the account. */
  const legacyRequest = () =>
    !props.sandbox &&
    props.controls.accounts() &&
    !local() &&
    !resume() &&
    !selectedAccount() &&
    planMode() === "none"
      ? { client: startClient(), project_id: props.controls.projectId() }
      : undefined;
  const launchOrder = createLegacyResolution({
    actions: props.controls.accounts,
    waitMs: DEFAULT_ACCOUNT_WAIT_MS,
    request: legacyRequest,
    session: () => "new",
    refusal: props.controls.operationError,
    retry: () => undefined,
    version: () =>
      props.controls.accounts()?.projectRevision(props.controls.projectId()),
  });
  // The press sends this account as its expectation; the core refuses another one.
  const shownLaunchOrder = press.hold(() => launchOrder.shown()?.resolution);
  const orderKey = () => {
    const request = legacyRequest();
    return request && `${request.client} ${request.project_id}`;
  };
  /** The launch order a press asked about, since it named no account. */
  const [orderAsked, setOrderAsked] = createSignal<string>();
  createEffect(shownLaunchOrder, (order) => {
    if (order) setOrderAsked(undefined);
  });
  const askedOrder = () =>
    orderAsked() !== undefined &&
    orderAsked() === orderKey() &&
    !shownLaunchOrder();
  const checkingLaunchAccount = () => askedOrder() && launchOrder.waiting();
  /** The check named nobody and there is an account to name: the person names it in the field. */
  const chooseLaunchAccount = () =>
    askedOrder() && !launchOrder.waiting() && !lacking();
  /** The check found no account of the client: what a refused start would have said. */
  const orderLacks = (): Record<string, unknown> | undefined => {
    if (!askedOrder() || launchOrder.waiting()) return undefined;
    const refusal = launchOrder.refused();
    if (
      refusal instanceof CoreError &&
      refusal.payload.code === "no_account" &&
      !Array.isArray(refusal.payload.details.candidates)
    )
      // Accounts without a default are there to choose: the refusal is said as an alert.
      return refusal.payload.details.reason === "no_default"
        ? undefined
        : refusal.payload.details;
    // No answer and nothing in the field to choose either.
    return accounts().length ? undefined : { client: startClient() };
  };
  const launchOrderAdvice = () => {
    const refusal = chooseLaunchAccount() ? launchOrder.refused() : undefined;
    return refusal instanceof CoreError
      ? reasonText(refusal.code, refusal.payload.details)
      : undefined;
  };
  const [accountListOpen, setAccountListOpen] = createSignal(false);
  const quotaAccountId = () =>
    selectedAccount() || launch.preview()?.next?.account_id;
  const visibleQuota = createStartLimits(
    () => (!local() && !resume() ? props.controls.projectId() : null),
    () =>
      accountListOpen()
        ? accounts().map(({ id }) => id)
        : [quotaAccountId() ?? ""],
  );
  const describedAccounts = () => accounts().map(visibleQuota.account);
  const googleCloudWarning = press.hold(() => {
    if (local()) return;
    const id = resume()
      ? props.defaults?.account_id
      : selectedAccount() ||
        shownPlanAccount() ||
        launchOrder.shown()?.resolution.account.id;
    const account = props.controls
      .accounts()
      ?.list()
      .find((row) => row.id === id);
    return antigravityCloudWarning(account);
  });
  // ADE-550: what «Как у клиента» means for the start that a press would make.
  const clientPrompts = press.hold(
    createClientPrompts({
      client: props.controls.client,
      args: () => {
        if (local() || naming()) return undefined;
        const account = resume()
          ? props.defaults?.account_id
          : selectedAccount() || shownPlanAccount();
        const worktree = linkedFolder();
        return {
          client: startClient(),
          project_id: props.controls.projectId(),
          ...(account ? { account_id: account } : {}),
          cwd: worktree
            ? { kind: "worktree", worktree_id: worktree }
            : { kind: "project" },
          ...(!resume() && managed() && writesInDialogue(startClient())
            ? { managed: true }
            : {}),
        };
      },
    }),
  );
  // A session taken over keeps its account; its models are not chosen here.
  const options = heldModelOptions(
    createModelOptions(props.controls.accounts, () =>
      local()
        ? undefined
        : resume()
          ? props.defaults?.account_id
            ? { client: client(), account_id: props.defaults.account_id }
            : undefined
          : {
              ...(byPlan() && shownPlanAccount()
                ? { client: startClient(), account_id: shownPlanAccount() }
                : {
                    client: client(),
                    account_id: selectedAccount() || undefined,
                  }),
              project_id: props.controls.projectId(),
            },
    ),
    press.hold,
  );
  // ADE-817: a new OpenCode role is asked for its model once there is an account to start it on.
  const modelAsked = press.hold(() => {
    // A role on a person's own server has its model with the server.
    if (props.single || resume() || local()) return undefined;
    const startable =
      !!selectedAccount() ||
      (planMode() === "none"
        ? !!props.controls
            .accounts()
            ?.list()
            .some((account) => account.client === startClient())
        : !!planAccount());
    return startable
      ? askedModel(
          startClient(),
          named.model(),
          !!selectedAccount(),
          byPlan() ? launch.preview()?.next?.model : undefined,
        )
      : undefined;
  });
  const modelWhyId = createUniqueId();
  const planLine = press.hold(() => {
    const next = launch.preview()?.next;
    // ADE-817: the line names the plan's model; for OpenCode the plan can have none.
    return byPlan() && !(next && lacksModel(next))
      ? planPick(next, planAccount(), options.options()?.models, picked())
      : undefined;
  });
  const accountLabel = () =>
    accounts().find((entry) => entry.id === props.defaults?.account_id)?.label;
  let heading: HTMLHeadingElement | undefined;
  onSettled(() => heading?.focus());
  // The project's other operations run on the same action, so only this form's
  // own press counts.
  const answer = createAnswerView(
    () => props.controls.action.error(),
    () => props.controls.action.running(),
    { marked: true },
  );
  // ADE-817: «Добавить роль» has no start later, so a press without an account says what is missing
  // as a waiting role's card does, and leads there. Without a plan the core refuses the press; with
  // one it is not sent.
  const refusedForAccount = () => {
    const error = props.controls.operationError();
    return !props.single &&
      !props.hideOperation &&
      error instanceof CoreError &&
      error.payload.code === "no_account" &&
      !Array.isArray(error.payload.details.candidates)
      ? error.payload.details
      : undefined;
  };
  /** Whether `account` is what the client of a `no_account` lacked. */
  const fills =
    (details: Record<string, unknown>) => (account: Common_Account) =>
      account.client === details.client &&
      (details.reason !== "no_default" || account.is_default);
  const lacking = () => {
    // A role on a person's own server needs no account.
    if (local()) return undefined;
    const details =
      refusedForAccount() ??
      orderLacks() ??
      (!props.single && unnamed.waiting() && !naming() && picked()
        ? { client: picked() }
        : undefined);
    const client = everyClient.find((each) => each === details?.client);
    if (!details || !client) return undefined;
    if (props.controls.accounts()?.list().some(fills(details)))
      return undefined;
    return { client, details };
  };
  // The refusal is answered once the account is there: the same press starts.
  createEffect(
    () => Boolean(lacking()),
    (now, before) => {
      if (before && !now && refusedForAccount()) props.controls.action.clear();
    },
  );
  const [settingUp, setSettingUp] = createSignal<ReturnType<typeof lacking>>();
  const addId = createUniqueId();
  const setupId = createUniqueId();
  const [defaultOffer, setDefaultOffer] = createSignal(false);
  function closeSetup() {
    setSettingUp(undefined);
    onSettled(() =>
      (
        document.getElementById(addId) ?? document.getElementById(accountId)
      )?.focus(),
    );
  }
  createEffect(
    () => {
      const open = settingUp();
      return (
        !!open &&
        !defaultOffer() &&
        !!props.controls
          .accounts()
          ?.list()
          .some((each) => fills(open.details)(each) && signedIn(each))
      );
    },
    (done) => {
      if (!done) return;
      const within = document
        .getElementById(setupId)
        ?.contains(document.activeElement);
      setSettingUp(undefined);
      if (within) onSettled(() => document.getElementById(accountId)?.focus());
    },
  );

  return (
    <div class="core-role-form" onPointerDown={press.begin}>
      <h4 id={title} tabindex="-1" ref={(element) => (heading = element)}>
        {props.single
          ? strings.team.global.makeAgent
          : resume()
            ? live.makeRole
            : strings.team.roleForm.title}
      </h4>
      <RoleForm
        place="live"
        labelledBy={title}
        team={teamAround(sentKey(), roles() ?? [], props.controls.terminals())}
        busy={busy()}
        fixedName={props.single ? roleTitle("agent") : undefined}
        submitLabel={
          chargeProgress.active()
            ? strings.core.launchAccount.checkingCharges
            : checkingLaunchAccount()
              ? strings.accounts.plan.checking
              : submitLabel()
        }
        submitDisabled={
          sandboxBlocked() ||
          gone() ||
          naming() ||
          launchOrder.loading() ||
          checkingLaunchAccount() ||
          chooseLaunchAccount() ||
          (local() ? !destination() : modelAsked()?.missing) ||
          (introduces() && roleControl() && !roles())
        }
        submitDescribedBy={
          [
            modelAsked()?.empty ? modelWhyId : undefined,
            chooseLaunchAccount() ? chooseAccountId : undefined,
          ]
            .filter(Boolean)
            .join(" ") || undefined
        }
        onCancel={props.onClose}
        identity={{ area: draft.area, name: draft.name }}
        onSubmit={({ area, name }) => {
          if (busy()) return;
          const source = resume();
          if (source && !confirmed()) return;
          if (local() && !destination()) return;
          // A pause that came during the press is drawn after it.
          if (!local() && isPaused(launch.preview()) && !shownPaused()) return;
          const id = selectedAccount(shownAccounts());
          const order = legacyRequest();
          // An answer that came during the press is known at its release, so the press is not
          // lost: it starts on the account the core names now, and the core refuses another.
          const expected =
            shownPlanAccount() ??
            (order
              ? launchOrder.shown()?.resolution.binding.account_id
              : undefined);
          // ADE-1096: the launch order still names no account, so this press only asks the core.
          if (order && !expected) {
            if (!chooseLaunchAccount()) {
              setOrderAsked(orderKey());
              launchOrder.readAgain();
            }
            return;
          }
          // The plan may give an account by now, with a client nobody saw: this press only asks.
          if (
            !local() &&
            !source &&
            !id &&
            planMode() !== "none" &&
            !expected &&
            !chargesToCheck() &&
            !canCheckFullPlan(props.controls.client(), launch.preview())
          ) {
            setAsked((times) => times + 1);
            if (charged()) {
              setUnchosen(true);
              document.getElementById(accountId)?.focus();
            } else unnamed.made();
            return;
          }
          const chosenModel =
            byPlan() && !modelAsked()?.asked ? "" : named.model().trim();
          const chosenEffort = byPlan() ? "" : named.effort();
          const controlled = introduces() && roleControl();
          const selection = teamChoice();
          if (controlled && !selection) return;
          const kind = selection?.kind ?? "worker";
          const generated = () => `role-${area}-${newOpId()}`;
          const { key, instead } = nextPress(
            sentKey(),
            // A session that is taken over brings a tab of its own.
            source || props.single ? [] : (roles() ?? []),
            props.controls.terminals(),
            () => (controlled ? roleKey(kind, team(), generated) : generated()),
          );
          // Keep the sent key on a lost reply. A replacement takes it only after removal.
          if (!instead) setSentKey(key);
          answer.pressed();
          chargeProgress.begin(Boolean(chargesToCheck()));
          props.controls.mutateRole(
            "agent.start",
            {
              project_id: props.controls.projectId(),
              role: { key: props.single ? "agent" : key, title: name },
              ...(controlled ? roleRights(key, kind) : {}),
              client: startClient(),
              ...(!local() && picked() && planMode() !== "none"
                ? { client_chosen: true }
                : {}),
              ...(sandbox() ? { sandbox: mode() } : {}),
              ...profilePatch(startClient(), saved(), {
                language: showLanguage() ? language() : undefined,
                permission: permission(),
              }),
              ...(source
                ? { resume_from_session: { ...source, confirm_stop: true } }
                : {
                    cwd: folder()
                      ? { kind: "worktree", worktree_id: folder() }
                      : { kind: "project" },
                    ...(local()
                      ? { local: destination() }
                      : {
                          ...(id
                            ? { account_id: id }
                            : expected
                              ? { expect_account_id: expected }
                              : {}),
                          ...(chosenModel ? { model: chosenModel } : {}),
                          ...(chosenEffort ? { effort: chosenEffort } : {}),
                        }),
                    ...(managed() && writesInDialogue(startClient())
                      ? { managed: true }
                      : {}),
                    ...(introduces()
                      ? firstMessage(kind, prompt(), roleControl())
                      : {}),
                  }),
            },
            () => props.onClose(),
            () => {
              if (controlled && sentKey() === key)
                setSentKey(
                  keyAfterRefusal(
                    key,
                    roles() ?? [],
                    props.controls.startRefusal(key),
                  ),
                );
              // The core started nobody on another account: the form reads the order anew.
              if (
                order &&
                refusalDetails(
                  props.controls.startRefusal(props.single ? "agent" : key),
                ).reason === "account_changed"
              )
                launchOrder.readAgain();
            },
            false,
            instead
              ? { roleId: instead, removed: () => setSentKey(key) }
              : undefined,
          );
        }}
      >
        <Show when={resume()}>
          <div class="role-field">
            <p>
              <ClientMark client={client()} /> {clientNames[client()]}
              <Show when={accountLabel()}>
                {(label) => (
                  <>
                    {" "}
                    · <span translate="no">{label()}</span>
                  </>
                )}
              </Show>
            </p>
            <p>
              {props.single
                ? startsFresh()
                  ? strings.team.global.adoptionFreshHint(clientNames[client()])
                  : strings.team.global.adoptionHint
                : startsFresh()
                  ? live.adoptionFreshHint(clientNames[client()])
                  : live.adoptionHint}
            </p>
            <label class="choice">
              <input
                type="checkbox"
                required
                aria-describedby={confirmStopHintId}
                disabled={busy()}
                checked={confirmed()}
                onChange={(event) => setConfirmed(event.currentTarget.checked)}
              />
              <span>{live.confirmStop}</span>
            </label>
            <p id={confirmStopHintId}>{live.confirmStopHint}</p>
          </div>
        </Show>
        <div class="single-agent-fields role-fields">
          <Show when={!resume() && (choice.local() || choice.localPending())}>
            <SettingsSwitch
              class={
                choice.local()
                  ? "role-model-server"
                  : "role-model-server local-pending"
              }
              label={text.local.source}
              checked={local()}
              onChange={(enabled) => {
                setDestination(undefined);
                setUseLocal(enabled);
                unnamed.forget();
                setSettingUp(undefined);
              }}
              disabled={busy()}
            />
            <Show when={local() && choice.local()}>
              {(support) => (
                <LocalServerField
                  support={support()}
                  client={props.controls.client}
                  busy={busy()}
                  initial={untrack(destination)}
                  change={setDestination}
                />
              )}
            </Show>
          </Show>
          <Show when={!resume() && !local()}>
            <RoleFieldRow>
              <div class="single-agent-field">
                <label for={clientId}>{text.client}</label>
                <Dropdown
                  id={clientId}
                  label={text.client}
                  describedBy={clientLine() ? clientStaysId : undefined}
                  value={onPlan() ? "" : client()}
                  disabled={busy()}
                  options={[
                    ...(planned()
                      ? [{ value: "" as const, label: text.clientByPlan }]
                      : []),
                    ...choice
                      .options(client(), !props.single)
                      .map((option) => ({
                        ...option,
                        label: clientNames[option.value],
                      })),
                  ]}
                  onChange={(value) => {
                    setPicked(value || undefined);
                    setSettingUp(undefined);
                    unnamed.forget();
                    setAccount(undefined);
                    named.clear();
                  }}
                />
              </div>
              <ClientStays id={clientStaysId} line={clientLine()} />
              <div class="single-agent-field">
                <label for={accountId}>{text.account}</label>
                <Dropdown
                  id={accountId}
                  class="start-account"
                  fullValueTitle
                  showSelectedDescription
                  describeSelectedOption={(id) =>
                    !id ||
                    describeAccountLimit(
                      pickedAccount(describedAccounts()),
                      { client: client(), model: named.model() },
                      limitNow(),
                    )
                  }
                  label={text.account}
                  describedBy={
                    [
                      unoffered()?.why ? goneAccountId : undefined,
                      !unoffered() && planLine() ? planPickId : undefined,
                      selectedAccount() && shownPaused()
                        ? pausedAccountId
                        : undefined,
                      charged() && unchosen() ? unchosenId : undefined,
                      charged() ? chargedId : undefined,
                      chooseLaunchAccount() ? chooseAccountId : undefined,
                    ]
                      .filter(Boolean)
                      .join(" ") || undefined
                  }
                  value={unoffered()?.id ?? selectedAccount()}
                  invalid={!!charged() && unchosen()}
                  disabled={busy()}
                  options={[
                    {
                      value: "",
                      label: firstAccount(),
                      ...limitDetails(
                        changed()
                          ? undefined
                          : previewAccountHint(
                              launch.preview(),
                              describedAccounts(),
                              limitNow(),
                            ),
                      ),
                      disabled: !!charged(),
                    },
                    ...accountOptions(
                      describedAccounts(),
                      planGivesClient(),
                      { client: client(), model: named.model() },
                      limitNow(),
                    ),
                    ...goneOption(unoffered()),
                  ]}
                  onOpen={() => setAccountListOpen(true)}
                  onClose={() => setAccountListOpen(false)}
                  onChange={(id) => setAccount(accountChoice(accounts(), id))}
                />
                <Show when={visibleQuota.note(quotaAccountId())}>
                  {(line) => <small class="handover-why">{line()}</small>}
                </Show>
                <Show when={unoffered()?.why}>
                  {(why) => (
                    <small id={goneAccountId} class="handover-why">
                      {why()}
                    </small>
                  )}
                </Show>
                <Show when={!unoffered() && planLine()}>
                  {(line) => (
                    <small id={planPickId} class="handover-why">
                      {line()}
                    </small>
                  )}
                </Show>
                <Show when={charged()}>
                  {(line) => (
                    <small id={chargedId} class="handover-why">
                      {line()}
                    </small>
                  )}
                </Show>
                <Show when={charged() && unchosen()}>
                  <p id={unchosenId} class="role-error" role="alert">
                    {strings.accounts.extraCharges.unchosen}
                  </p>
                </Show>
                {/* The plan's item says it itself. */}
                <Show when={selectedAccount() && shownPaused()}>
                  <small id={pausedAccountId} class="handover-why">
                    {strings.accounts.plan.paused}
                  </small>
                </Show>
              </div>
            </RoleFieldRow>
            <RoleFieldRow>
              <ModelPicker
                roleLayout
                launchOrder={usesAccountLaunchOrder(accounts(), {
                  mode: planMode(),
                  account: unoffered()?.id ?? selectedAccount(),
                })}
                live={options}
                model={named.model()}
                effort={named.effort()}
                disabled={busy()}
                planned={byPlan() && !modelAsked()?.asked}
                plan={
                  byPlan() && !modelAsked()?.asked
                    ? {
                        name: planModelName(
                          launch.currentPreview()?.next,
                          options.options()?.models,
                          planAccount(),
                        ),
                      }
                    : resume() || planMode() === "loading"
                      ? {}
                      : undefined
                }
                typedHint={
                  modelAsked()?.asked
                    ? strings.modelPicker.identifierForm
                    : undefined
                }
                onModel={named.setModel}
                onEffort={named.setEffort}
              />
            </RoleFieldRow>
          </Show>
          <Show when={!local()}>
            <HooksQuestion live={options} />
          </Show>
          <RoleFieldRow class="role-profile-row worktree-sandbox-row">
            <WorktreeSandboxField
              value={mode()}
              busy={busy()}
              capability={props.controls.worktreeSandbox()}
              linked={linked()}
              fixedCheckout={Boolean(resume())}
              change={setSandbox}
            />
            <RoleProfileFields
              client={startClient()}
              showLanguage={showLanguage()}
              language={shownLanguage(
                startClient(),
                saved().language,
                language(),
              )}
              permission={shownPermission(
                startClient(),
                saved().permission,
                permission(),
              )}
              busy={busy()}
              folderTrustOff={props.controls.folderTrustOff()}
              clientPrompts={clientPrompts()}
              warningId={warningId}
              changeLanguage={setLanguage}
              changePermission={(value) => {
                setPermission(value);
                if (value === "full")
                  onSettled(() =>
                    document.getElementById(warningId)?.scrollIntoView({
                      block: "nearest",
                      inline: "nearest",
                    }),
                  );
              }}
            />
          </RoleFieldRow>
          <Show
            when={
              mode() === "worktree" &&
              !resume() &&
              props.controls.worktreeSandbox()?.available
            }
          >
            <div class="single-agent-field role-checkout-field">
              <label for={folderId}>{strings.terminal.checkout}</label>
              <Dropdown
                id={folderId}
                label={strings.terminal.checkout}
                describedBy={goneFolder() ? goneFolderId : undefined}
                value={folder()}
                disabled={busy()}
                options={[
                  { value: "", label: strings.terminal.mainCheckout },
                  ...props.controls
                    .worktrees()
                    .map((tree) => ({ value: tree.id, label: tree.path })),
                  ...goneOption(goneFolder()),
                ]}
                onChange={(id) =>
                  setFolder(folderChoice(props.controls.worktrees(), id))
                }
              />
              <Show when={goneFolder()}>
                <small id={goneFolderId} class="handover-why">
                  {strings.team.task.folderDeleted}
                </small>
              </Show>
            </div>
          </Show>

          <PermissionWarning
            id={warningId}
            client={startClient()}
            value={shownPermission(
              startClient(),
              saved().permission,
              permission(),
            )}
            folderTrustOff={props.controls.folderTrustOff()}
            clientPrompts={clientPrompts()}
          />
          <Show when={!resume() && writesInDialogue(startClient())}>
            <SettingsSwitch
              class="single-agent-managed"
              label={strings.terminal.dialogue.composer.enable}
              hint={strings.terminal.dialogue.composer.enableRoleHint}
              checked={managed()}
              onChange={setManaged}
              disabled={busy()}
            />
          </Show>
          <Show when={introduces()}>
            <Show when={roleControl()}>
              <TeamRoleField
                kind={teamChoice()?.kind}
                kinds={teamChoice()?.kinds ?? []}
                disabled={busy() || !roles()}
                failed={props.controls.rolesFailed()}
                onRetry={props.controls.retryRoles}
                onKind={choose}
              />
            </Show>
            <FirstTaskField
              kind={teamChoice()?.kind ?? "worker"}
              control={roleControl() && !!roles()}
              prompt={prompt()}
              hint={live.firstTaskNow}
              emptyHint={roleControl() && !roles() ? "" : live.firstTaskNone}
              onPrompt={setPrompt}
            />
          </Show>
        </div>
        <Show when={chargeHint()}>
          {(line) => <p class="muted">{line()}</p>}
        </Show>
        <Show when={googleCloudWarning()}>
          {(line) => <p class="role-launch-cost">{line()}</p>}
        </Show>
        <ChooseLaunchAccount
          id={chooseAccountId}
          fieldId={accountId}
          show={chooseLaunchAccount()}
          advice={launchOrderAdvice()}
        />
      </RoleForm>
      <Show when={modelAsked()?.empty}>
        <p id={modelWhyId} class="muted">
          {strings.core.pickPolicy.chooseModel}
        </p>
      </Show>
      <Show when={!lacking() && unnamedWhy()}>
        {(why) => <PressNote presses={asked()}>{why()}</PressNote>}
      </Show>
      <Show when={lacking()}>
        {(missing) => (
          <div
            class="core-role-account press-answer"
            ref={(element) => {
              answer.place(element);
              // The note brings itself into view; its button stands under it.
              requestAnimationFrame(() =>
                element.scrollIntoView({ block: "nearest" }),
              );
            }}
          >
            <PressNote presses={asked()}>
              {problemText(
                { code: "no_account", details: missing().details },
                props.controls.accounts()?.list(),
              )}
            </PressNote>
            <button
              id={addId}
              type="button"
              class="ov-button"
              aria-expanded={settingUp() ? "true" : "false"}
              aria-controls={settingUp() ? setupId : undefined}
              onClick={() => {
                setSettingUp(missing());
                onSettled(() => document.getElementById(setupId)?.focus());
              }}
            >
              {setupLabel(
                setupNeed({
                  code: "no_account",
                  details: missing().details,
                })!,
              )}
            </button>
          </div>
        )}
      </Show>
      <Show when={settingUp()?.client} keyed>
        {(client) => (
          <ClientSetup
            id={setupId}
            client={client}
            actions={props.controls.accounts()}
            onClose={closeSetup}
            onDefaultOffer={setDefaultOffer}
            savedRole
          />
        )}
      </Show>
      <Show when={!props.hideOperation}>
        <ManagedLaunchNotice controls={props.controls} answer={answer} />
        <Show
          when={
            props.controls.action.running() &&
            !props.controls.checkingCharges() &&
            !props.controls.managedPreparing() &&
            !props.controls.awaitingFullLimit()
          }
        >
          <Progress
            action={props.controls.action}
            what={strings.team.roster.live.starting}
            late={props.controls.startLate()}
          />
        </Show>
        <Show when={!lacking() && props.controls.operationError()}>
          {(error) => (
            <div
              class="core-role-refusal press-answer"
              ref={answer.place}
              onClick={answer.again}
            >
              <Show
                when={resume() && adoptionReason(error())}
                fallback={
                  <StartError
                    controls={props.controls}
                    error={error()}
                    openAccountPicker={() =>
                      document.getElementById(accountId)?.click()
                    }
                  />
                }
              >
                {(message) => (
                  <p class="core-error" role="alert">
                    {message()}
                  </p>
                )}
              </Show>
            </div>
          )}
        </Show>
      </Show>
    </div>
  );
}
