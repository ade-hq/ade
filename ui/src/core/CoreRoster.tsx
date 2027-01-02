import { RefusedStartRows } from "./RefusedStartRows";
// «Агенты» on the real source: the project's live roles from the core, the
// same terminals the role tabs in «Терминалы» read, and the roles that wait
// for their first start (`role.list`, projects.md 5). Agents seen in plain
// terminals share the roster with the managed role rows.
import { shownRoleTitle } from "../team/role-titles";
import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onSettled,
  untrack,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { useRoleAccountPlan } from "../accounts/AccountPlanStatus";
import { ChargeNoticeScope } from "../accounts/ChargeNoticeScope";
import { ClientName } from "../clients/ClientMark";
import { HooksQuestion } from "../clients/HooksQuestion";
import { createModelOptions, heldModelOptions } from "../clients/ModelPicker";
import { modelIdAttributes, modelName } from "../clients/model-name";
import { RowFold } from "../components/RowFold";
import type {
  Common_AdapterRole,
  Common_ControlRole,
  Common_RoleRecovery,
  Common_Terminal,
} from "../ipc/wire.generated";
import { holdPlace } from "../shell/hold-place";
import { createPress, requireFreshEnter, type Hold } from "../shell/press";
import { strings } from "../strings";
import { AgentRowName, agentShort } from "../team/parts";
import { keepShown } from "../team/roster-target";
import {
  createMinuteClock,
  createStopClock,
  holderMark,
  type HolderWarning,
  type Stopped,
} from "../team/stop";
import { ChevronRight } from "../team/icons";
import { clientNames, terminalClient } from "../terminal/agents";
import { CoreRoleForm, type RoleLaunchDefaults } from "./CoreRoleForm";
import type { RoleDraft } from "./start-draft";
import type { RoleAdoption } from "./RoleAdoption";
import {
  RoleControlLine,
  unverifiedLaunch,
  useRoleControl,
  useRoleRecovery,
} from "./RoleControl";
import { comesBack } from "./comes-back";
import {
  ManagedLaunchNotice,
  RoleTabHeader,
  roleStateLabel,
} from "./RoleTabHeader";
import { handedIn, handedInRound } from "./handed-in";
import { ownerStandingMail } from "../waiting/unread";
import { DeafMark } from "./DeafMark";
import { useControlActions } from "./ApprovalRows";
import { explainsLaunch, HookStatusChip } from "./HookStatusLine";
import { hookStatus } from "./hook-status";
import {
  createAnswerView,
  ErrorMessage,
  PressNote,
  Progress,
  useCore,
} from "./parts";
import { PersonStopButton } from "./PersonStopButton";
import { moveErrorText } from "./moves";
import { plainModel, roleModel, rosterModel } from "./roster-model";
import {
  branchNumbers,
  inSight,
  openBranches,
  readOpenBranches,
  rosterTree,
  startsAgents,
  treeRows,
  writeOpenBranches,
  type TreeRow,
} from "./roster-tree";
import { hasSet, onlyPm } from "./sent-role";
import { StartError } from "./StartError";
import { SavedRoleStart } from "./SavedRoleStart";
import {
  askAtReset,
  createListLaunch,
  type WaitingLaunch,
} from "./waiting-launch";
import type { ProjectTerminalActions } from "./ProjectTerminals";
import { waitsForDecision } from "./waits-for-decision";

const text = strings.team;
const role = strings.terminal.role;
const branch = text.roster.live.branch;

type Tone = "ok" | "warn" | "danger" | "muted";

export function rosterTone(
  terminal: Common_Terminal,
  recovery?: Common_RoleRecovery,
): Tone {
  if (terminal.key_sign_in_refusal)
    return waitsForDecision(terminal)
      ? "warn"
      : terminal.state === "lost"
        ? "danger"
        : "muted";
  const back = comesBack(terminal, recovery);
  if (back && back.kind !== "off")
    return back.kind === "failed" ? "danger" : "warn";
  if (terminal.state === "lost") return "danger";
  if (terminal.waits || waitsForDecision(terminal)) return "warn";
  switch (terminal.agent?.state) {
    case "running":
      return "ok";
    case "starting":
    case "waiting_approval":
    case "at_limit":
      return "warn";
    default:
      return "muted";
  }
}

function folder(path: string): string {
  return (
    path
      .split(/[\\/]+/)
      .filter(Boolean)
      .at(-1) ?? path
  );
}

export function createRoleAccount(
  controls: ProjectTerminalActions,
  terminal: () => Common_Terminal | undefined,
) {
  const bound = () =>
    terminal()?.accounts?.find(
      (binding) => binding.client === terminal()?.agent?.client,
    )?.account_id;
  // The label the registry gives now. On a disconnect the accounts go away
  // for a moment while the terminal keeps its binding: the row then keeps the
  // last label it showed for that binding, and says the label is unknown
  // (never «нет аккаунта») when it has none to keep.
  let last: { id: string; label: string } | undefined;
  const account = createMemo(() => {
    const id = bound();
    if (!id) return undefined;
    const label = controls
      .accounts()
      ?.list()
      .find((item) => item.id === id)?.label;
    if (label) last = { id, label };
    return label ?? (last?.id === id ? last.label : role.unknown);
  });
  return { bound, account };
}

function isStopped(terminal: Common_Terminal) {
  return terminal.state === "exited" || terminal.state === "lost";
}

/** The row offers the tab's action only while the agent is down and needs a press. */
function offersStart(
  terminal: Common_Terminal,
  recovery?: Common_RoleRecovery,
) {
  if (!isStopped(terminal)) return false;
  const back = comesBack(terminal, recovery);
  return back?.kind !== "waiting" && back?.kind !== "starting";
}

/** The core names a folder only where it is not the project's own (control.md 4.2). */
const worksElsewhere = (terminal: Common_Terminal) =>
  Boolean(terminal.worktree_id);

/** Nobody knows whether it started, and its row says so by itself. */
const launchUnconfirmed = (
  terminal: Common_Terminal,
  control: Common_ControlRole | undefined,
) => !explainsLaunch(terminal) && unverifiedLaunch(control, terminal) !== null;

function rosterLaunch(controls: ProjectTerminalActions) {
  const launch = controls.attemptedLaunch();
  return launch?.op === "agent.relaunch" && launch.roster ? launch : undefined;
}

function RoleRow(props: {
  controls: ProjectTerminalActions;
  terminal: Common_Terminal;
  roleKey?: string;
  open: boolean;
  accountPlan: ReturnType<typeof useRoleAccountPlan>;
  hold: Hold;
  sandbox?: true;
  /** It stands in this role's branch: its tab starts it, and it keeps its height. */
  under?: string;
  /** What a row in a branch says beside its rights, on their line. */
  task?: RoleTask | null;
  /** The task it holds, wherever it is said; undefined until the tasks are read. */
  held?: RoleTask | null;
  /** The role is gone; this is what was last known of it. */
  gone?: { control?: Common_ControlRole };
  onOpen: (terminalId: string) => void;
}) {
  const nameId = createUniqueId();
  const detailsId = createUniqueId();
  const controlId = createUniqueId();
  const modelId = createUniqueId();
  const stateId = createUniqueId();
  const noteId = createUniqueId();
  const launchId = createUniqueId();
  const agent = () => props.terminal.agent!;
  const live = useRoleControl(() => agent().role_id);
  const control = () => (props.gone ? props.gone.control : live());
  const title = () => props.terminal.title;
  const now = createMinuteClock(() => Boolean(props.terminal.background));
  const { bound, account } = createRoleAccount(
    props.controls,
    () => props.terminal,
  );
  const recovery = useRoleRecovery(() => agent().role_id);
  const tone = () =>
    props.gone ? "muted" : rosterTone(props.terminal, recovery());
  const stateWords = () =>
    props.gone
      ? branch.removed
      : roleStateLabel(props.terminal, recovery(), now());
  const showStart = createMemo(
    () => props.open && !props.under && offersStart(props.terminal, recovery()),
  );
  let openerButton: HTMLButtonElement | undefined;
  let startBox: HTMLDivElement | undefined;
  createEffect(
    () =>
      !showStart() && props.open && startBox?.contains(document.activeElement),
    (wasInStart) => {
      if (!wasInStart) return;
      onSettled(() => {
        if (props.open && document.activeElement === document.body)
          openerButton?.focus({ preventScroll: true });
      });
    },
  );
  const controls = props.controls;
  const requestedHere = () =>
    props.open && rosterLaunch(controls)?.args.role_id === agent().role_id;
  const running = () => requestedHere() && controls.action.running();
  const refusal = props.hold(() =>
    requestedHere() && controls.operationError()
      ? controls.roleRefusal("agent.relaunch", agent().role_id)
      : undefined,
  );
  const managed = () =>
    requestedHere() && controls.managedLaunchFor(props.terminal, true);
  const showingProgress = () =>
    running() &&
    !managed() &&
    !controls.checkingCharges() &&
    !controls.awaitingFullLimit();
  const answer = createAnswerView(
    () => refusal() ?? (managed() && controls.action.error()),
    running,
    { error: controls.action.error },
  );
  const local = () => Boolean(props.controls.savedModel(agent().role_id).local);
  /** The account, or that the role runs on a person's own server. */
  const runsOn = () =>
    local()
      ? strings.terminal.single.local.source
      : (account() ?? text.noAccount);
  const byHead = () => {
    const by = control()?.started_by;
    return by?.kind === "role" && by.role_id === props.under;
  };
  const notStarted = () =>
    !props.gone && launchUnconfirmed(props.terminal, control());
  /** A row in a branch is one button, so its name has the notice with it. */
  const heardLaunch = () => Boolean(props.under) && notStarted();
  const rights = () => (
    <>
      <Show when={control()}>
        {(current) => (
          <RoleControlLine
            control={current()}
            id={controlId}
            noStarter={byHead()}
            name={title()}
          />
        )}
      </Show>
      <Show
        when={
          !props.sandbox &&
          props.terminal.state === "running" &&
          agent().sandbox === "worktree"
        }
      >
        <span class="worktree-sandbox-mark">
          {strings.worktreeSandbox.mark}
        </span>
      </Show>
    </>
  );
  const named = () => (
    <AgentRowName id={nameId} name={title()}>
      <DeafMark
        shown={props.terminal.deaf}
        terminal={props.terminal}
        task={props.held}
      />
      <HookStatusChip
        terminal={props.terminal}
        launchNoticeShown={unverifiedLaunch(control(), props.terminal) !== null}
      />
    </AgentRowName>
  );
  const waitsForCopy = () => {
    const back = !props.gone && comesBack(props.terminal, recovery());
    return (
      back && back.kind === "held" && back.reason === "claude_copy_approval"
    );
  };
  const hand = () =>
    props.gone ? undefined : handedIn(props.terminal, recovery());
  const stateCell = () => (
    <span id={stateId} class="agent-row-state">
      <span
        class="agent-state"
        data-tone={tone()}
        data-ended={
          stateWords() === strings.terminal.role.state.ended ? "" : undefined
        }
      >
        <span class="state-dot" aria-hidden="true" />
        <span title={props.under || waitsForCopy() ? stateWords() : undefined}>
          <Show when={waitsForCopy()} fallback={stateWords()}>
            <span class="copy-wait-short">
              {strings.control.recovery.waitingCopyApprovalShort}
            </span>
            <span class="copy-wait-full">{stateWords()}</span>
          </Show>
        </span>
      </span>
      <Show when={hand()}>
        {(done) => <span class="agent-row-round">{handedInRound(done())}</span>}
      </Show>
    </span>
  );
  const runsOnCells = () => (
    <>
      <span
        class="agent-row-model"
        {...modelIdAttributes(plainModel(agent().model))}
      >
        <ClientName client={agent().client}>{rosterModel(agent())}</ClientName>
      </span>
      <span
        class="agent-row-account"
        data-missing={local() || bound() ? undefined : ""}
        translate="no"
        title={runsOn()}
      >
        {runsOn()}
      </span>
    </>
  );
  /** Said only of an agent that works elsewhere than in the project's folder. */
  const folderCell = () => (
    <Show when={worksElsewhere(props.terminal)}>
      <span class="agent-row-task" translate="no" title={props.terminal.cwd}>
        {folder(props.terminal.cwd)}
      </span>
    </Show>
  );
  const opener = () => (
    <button
      ref={(element) => (openerButton = element)}
      type="button"
      class="agent-row"
      data-opener={`roster:${props.terminal.id}`}
      data-role-key={props.roleKey}
      data-state={agent().state}
      data-stopped={isStopped(props.terminal) ? "" : undefined}
      data-roster-start={showStart() || running() ? "" : undefined}
      data-gone={props.gone ? "" : undefined}
      data-under={props.under ? "" : undefined}
      data-background={props.terminal.background ? "" : undefined}
      disabled={Boolean(props.gone)}
      aria-labelledby={
        showStart()
          ? undefined
          : heardLaunch()
            ? `${nameId} ${launchId}`
            : nameId
      }
      aria-label={
        showStart() ? strings.control.role.openTabLabel(title()) : undefined
      }
      // The note of a row in a branch has its rights and its task.
      aria-describedby={`${props.under && !heardLaunch() ? noteId : controlId} ${props.under ? `${stateId} ` : ""}${detailsId}${agent().model ? ` ${modelId}` : ""}`}
      onClick={() => {
        if (heardLaunch()) controls.askDetails(props.terminal.id);
        props.onOpen(props.terminal.id);
      }}
    >
      <span class="agent-mark" data-tone={tone()} aria-hidden="true">
        {agentShort(title())}
      </span>
      <Show
        when={props.under}
        fallback={
          <>
            <span class="agent-row-identity">
              {named()}
              {rights()}
            </span>
            <span id={detailsId} class="agent-row-details">
              {runsOnCells()}
              {stateCell()}
              {folderCell()}
            </span>
          </>
        }
      >
        <span class="agent-row-line">
          {named()}
          <span id={noteId} class="agent-row-note">
            {rights()}
            <Show
              when={notStarted()}
              fallback={
                <Show when={props.task}>
                  {(task) => (
                    <span class="roster-task">
                      <TaskWords task={task()} />
                    </span>
                  )}
                </Show>
              }
            >
              <span
                id={launchId}
                class="roster-launch"
                data-launch="unverified"
              >
                <span class="agent-row-launch" role="status">
                  {strings.control.role.unverified}
                </span>
              </span>
            </Show>
          </span>
        </span>
        {stateCell()}
        <span id={detailsId} class="agent-row-more">
          <span class="agent-row-runs">{runsOnCells()}</span>
          {folderCell()}
        </span>
      </Show>
      <span class="agent-row-open">
        <ChevronRight />
      </span>
      <Show when={agent().model}>
        {(model) => (
          <span id={modelId} hidden>
            {plainModel(model())}
          </span>
        )}
      </Show>
    </button>
  );
  return (
    <>
      {opener()}
      <RefusedStartRows
        controls={controls}
        lines={props.terminal.refused_starts}
        running={props.terminal.state === "running"}
        open={() => props.onOpen(props.terminal.id)}
      />
      <Show when={showStart()}>
        <div class="roster-start" ref={(element) => (startBox = element)}>
          <RoleTabHeader
            terminal={props.terminal}
            controls={controls}
            sandbox={props.sandbox}
            accountPlan={props.accountPlan}
            startOnly
            rosterStart={(fresh) =>
              fresh
                ? text.roster.live.startFresh(title())
                : text.roster.live.start(title())
            }
            startRefused={Boolean(!managed() && refusal())}
          />
        </div>
      </Show>
      <Show
        when={!props.under && (managed() || showingProgress() || refusal())}
      >
        <div
          class="press-answer"
          onClick={(event) => {
            if (!managed()) answer.again(event);
          }}
        >
          <ManagedLaunchNotice
            controls={controls}
            terminal={props.terminal}
            roster
            answer={answer}
          />
          <Show when={showingProgress()}>
            <Progress
              action={controls.action}
              what={strings.terminal[controls.activity()]}
              late={controls.startLate()}
            />
          </Show>
          <Show when={!managed() && refusal()}>
            {(error) => (
              <StartError
                controls={controls}
                error={error()}
                texts={moveErrorText}
                attempted={rosterLaunch(controls)}
                place={answer.place}
                byPlan={(plan) => {
                  const attempted = rosterLaunch(controls);
                  if (attempted && requestedHere())
                    controls.relaunch({ ...attempted.args, ...plan }, true);
                }}
                chooseAccount={(roleId) => {
                  props.onOpen(props.terminal.id);
                  controls.askAccount(roleId);
                }}
              />
            )}
          </Show>
        </div>
      </Show>
    </>
  );
}

function RosterLaunch(props: {
  roleId: string;
  terminal: Common_Terminal;
  onScreen: (terminalId: string) => void;
}) {
  const words = strings.control.role;
  const control = useRoleControl(() => props.roleId);
  return (
    <Show
      when={
        !explainsLaunch(props.terminal) &&
        unverifiedLaunch(control(), props.terminal)
      }
    >
      <div class="roster-launch" data-launch="unverified">
        <span class="agent-row-launch" role="status">
          {words.unverified}
        </span>
        <button
          type="button"
          aria-label={words.openTabLabel(props.terminal.title)}
          onClick={() => props.onScreen(props.terminal.id)}
        >
          {words.openTab}
        </button>
      </div>
    </Show>
  );
}

/** A role that never started: no tab yet, started or removed from its row. */
function WaitingRow(props: {
  controls: ProjectTerminalActions;
  role: Common_AdapterRole;
  launch: WaitingLaunch;
  hold: Hold;
  onlyPm: boolean;
  /** It asks for an account before the first start. */
  asks: boolean;
  onInUse: (inUse: boolean) => void;
  open: boolean;
}) {
  const nameId = createUniqueId();
  const launchAccountId = createUniqueId();
  const modelId = createUniqueId();
  const live = text.roster.live;
  const control = useRoleControl(() => props.role.id);
  const title = () => shownRoleTitle(props.role);
  const { launch } = props;
  const { naming } = launch;
  const [asking, setAsking] = createSignal(false);
  /** The card below says whose account it is, so the head does not say that the launch chooses. */
  const [decided, setDecided] = createSignal(false);
  /** Until then no account of the plan has room, and a press would start nobody. */
  const until = props.hold(() =>
    props.asks ? undefined : (launch.full()?.retry_at ?? undefined),
  );
  const waitsForReset = () => until() && !launch.canCheckPlanLimit();
  askAtReset(launch, () => (props.open ? until() : undefined));
  let removeButton: HTMLButtonElement | undefined;
  let confirmButton: HTMLButtonElement | undefined;
  const remove = () => {
    setAsking(false);
    props.controls.mutateRole("role.remove", { role_id: props.role.id });
  };
  return (
    <>
      <div
        class="agent-row agent-row-waiting"
        data-state="never_started"
        data-role-key={props.role.key}
        // The way to the role keeps it on the screen until no row awaits an answer.
        data-settling={naming() ? "" : undefined}
        role="group"
        aria-labelledby={nameId}
        aria-describedby={roleModel(launch.pair()) ? modelId : undefined}
      >
        <span class="agent-mark" data-tone="muted" aria-hidden="true">
          {agentShort(title())}
        </span>
        <span class="agent-row-identity">
          <AgentRowName id={nameId} name={title()} />
          <Show when={control()}>
            {(current) => (
              <RoleControlLine control={current()} name={title()} />
            )}
          </Show>
        </span>
        <span class="agent-row-details">
          <span
            class="agent-row-model"
            {...modelIdAttributes(roleModel(launch.pair()))}
          >
            <Show
              when={props.asks}
              fallback={
                <Show when={launch.pair()?.client} fallback={launch.model()}>
                  {(client) => (
                    <ClientName client={client()}>{launch.model()}</ClientName>
                  )}
                </Show>
              }
            >
              <ClientName client={props.role.client}>
                {rosterModel(props.role)}
              </ClientName>
            </Show>
          </span>
          <span
            class="agent-row-account"
            id={launchAccountId}
            data-paused={!props.asks && launch.wholeRow() ? "" : undefined}
            data-launch-account={
              !props.asks && launch.resolved() ? "" : undefined
            }
            title={props.asks ? undefined : launch.line()}
          >
            {props.role.local
              ? strings.terminal.single.local.source
              : props.asks
                ? !decided() && live.accountAtLaunch
                : launch.line()}
            <Show when={!props.asks && launch.cost()}>
              {(cost) => <small class="role-launch-cost">{cost()}</small>}
            </Show>
          </span>
          <span class="agent-row-state">
            <span class="agent-state" data-tone="muted">
              <span class="state-dot" aria-hidden="true" />
              <span>{live.waiting}</span>
            </span>
          </span>
        </span>
        <span class="agent-row-actions">
          <Show when={!props.asks}>
            <button
              type="button"
              class="ov-button"
              ref={requireFreshEnter}
              data-waiting-start=""
              disabled={props.controls.busy()}
              // The way to the role focuses this button once, maybe before the
              // name is in, and a disabled one takes no focus.
              aria-disabled={naming() || waitsForReset() ? "true" : undefined}
              aria-busy={naming() ? "true" : undefined}
              aria-label={live.start(title())}
              aria-describedby={
                launch.resolved() || until() ? launchAccountId : undefined
              }
              onClick={() => {
                if (!waitsForReset()) launch.start();
              }}
            >
              {live.startShort}
            </button>
          </Show>
          <button
            type="button"
            class="ov-button"
            ref={(element) => (removeButton = element)}
            disabled={props.controls.busy() || asking()}
            aria-label={live.remove(title())}
            onClick={() => {
              if (!props.onlyPm) return remove();
              setAsking(true);
              onSettled(() => confirmButton?.focus());
            }}
          >
            {live.removeShort}
          </button>
        </span>
        <Show when={props.asks}>
          <SavedRoleStart
            controls={props.controls}
            role={props.role}
            open={props.open}
            launch={launch}
            hold={props.hold}
            onInUse={props.onInUse}
            onDecided={setDecided}
          />
        </Show>
        <Show when={roleModel(launch.pair())}>
          {(model) => (
            <span id={modelId} hidden>
              {model()}
            </span>
          )}
        </Show>
      </div>
      <RefusedStartRows
        controls={props.controls}
        lines={props.role.refused_starts}
      />
      <Show when={asking()}>
        <div class="core-confirm">
          <p>
            {live.remove(title())}? {role.lastPm}
          </p>
          <button
            type="button"
            class="danger"
            ref={(element) => (confirmButton = element)}
            disabled={props.controls.busy()}
            onClick={remove}
          >
            {live.removeShort}
          </button>
          <button
            type="button"
            class="quiet"
            onClick={() => {
              setAsking(false);
              onSettled(() => removeButton?.focus());
            }}
          >
            {role.cancel}
          </button>
        </div>
      </Show>
    </>
  );
}

/** The row starts at one press, with no form to say what Codex will ask. */
function WaitingRowQuestion(props: {
  controls: ProjectTerminalActions;
  role: Common_AdapterRole;
  launch: WaitingLaunch;
  hold: Hold;
}) {
  const options = createModelOptions(props.controls.accounts, () => {
    const { launch } = props;
    if (launch.pair()?.client !== "codex") return undefined;
    const account = launch.account();
    // Codex asks per account, and the plan has not named one.
    if (launch.planned() && !account) return undefined;
    return {
      client: "codex",
      ...(account ? { account_id: account } : {}),
      project_id: props.controls.projectId(),
      role_id: props.role.id,
    };
  });
  return <HooksQuestion live={heldModelOptions(options, props.hold)} />;
}

/**
 * How the project's role list was read: not answered yet, answered, or
 * refused with the core's error (ADE-182 shows its reason and waits for it).
 */
export type CoreRoleRead =
  | { state: "pending" }
  | { state: "done" }
  | { state: "failed"; error: unknown };

/**
 * The project's roles that wait for their first start, read again whenever a
 * role tab comes or goes and after each role action.
 */
export function createCoreRoster(
  controls: ProjectTerminalActions,
  liveRoles: () => readonly Common_AdapterRole[] | null,
) {
  const [listed, setListed] = createSignal<readonly Common_AdapterRole[]>([]);
  const [read, setRead] = createSignal<CoreRoleRead>({ state: "pending" });
  const terminals = createMemo(() =>
    controls.terminals().filter((item) => item.agent),
  );
  const roles = () => liveRoles() ?? listed();
  const waiting = createMemo(() => {
    const started = new Set(terminals().map((item) => item.agent?.role_id));
    return roles().filter(
      (role) =>
        role.state === "never_started" &&
        !role.terminal_id &&
        role.removed_at === null &&
        !started.has(role.id),
    );
  });
  const [sought, seek] = createSignal<string>();
  let asked = 0;
  createEffect(
    () => {
      const live = liveRoles();
      if (live !== null) return live;
      const connected = controls.client();
      if (!connected || !controls.roleAvailable() || controls.action.running())
        return null;
      const tabs = terminals()
        .map((item) => item.id)
        .join(",");
      return `${connected.welcome.core.instance_id}|${controls.projectId()}|${tabs}|${controls.rolesRetry()}`;
    },
    (source) => {
      const turn = ++asked;
      if (typeof source !== "string") {
        if (source !== null) {
          setListed(source);
          setRead({ state: "done" });
        }
        return;
      }
      const connected = controls.client();
      if (!connected) return;
      connected
        .request("role.list", { project_id: controls.projectId() })
        .then(({ roles }) => {
          if (turn !== asked) return;
          setRead({ state: "done" });
          setListed(
            roles.map((role) =>
              ownerStandingMail(role, connected.welcome.features),
            ),
          );
        })
        .catch((error: unknown) => {
          if (turn === asked) setRead({ state: "failed", error });
        });
    },
  );
  const pm = () => roles().find((role) => hasSet(role, "pm"));
  const missingPm = () =>
    controls.roleControl() &&
    controls.roleAvailable() &&
    (liveRoles() !== null || read().state === "done") &&
    !pm();
  return {
    terminals,
    roles,
    /** The core sends every change of the roles, so the list is whole. */
    rolesLive: () => liveRoles() !== null,
    waiting,
    failed: () => liveRoles() === null && read().state === "failed",
    /** The role read; the core's own role list counts as read. */
    read: (): CoreRoleRead =>
      liveRoles() === null ? read() : { state: "done" },
    count: () => terminals().length + waiting().length,
    /** The role a link or the palette leads to: its branch stands open for it. */
    sought,
    seek,
    pm,
    missingPm,
    pmTerminal: () => {
      const id = pm()?.id;
      return id
        ? terminals().find((terminal) => terminal.agent?.role_id === id)
        : undefined;
    },
  };
}

export type CoreProjectRoster = ReturnType<typeof createCoreRoster>;

/** A role's task from the journal (tasks.md 9.2), for its line in «Агенты». */
export interface RoleTask {
  key: string;
  title: string;
  /** The role stopped and did not return it. */
  ended: Stopped | null;
  /** What looks wrong about the role while it runs. */
  warning?: HolderWarning | null;
  /** Other open tasks it holds, as a lead or PM does. */
  more: number;
}

/**
 * Under a role's row: its task, and when it stopped without returning it or
 * what looks wrong about it.
 */
function RoleTaskLine(props: { task: RoleTask }) {
  return (
    <p class="roster-task" data-ended={props.task.ended ? "" : undefined}>
      <TaskWords task={props.task} />
    </p>
  );
}

function TaskWords(props: { task: RoleTask }) {
  const now = createStopClock(
    () => props.task.ended?.why,
    () => props.task.warning,
  );
  const mark = () => holderMark(props.task.ended, props.task.warning, now());
  return (
    <>
      <span class="roster-task-key" translate="no">
        {props.task.key}
      </span>{" "}
      <span class="roster-task-title" title={props.task.title}>
        {props.task.title}
      </span>
      <Show when={props.task.more > 0}>
        <span class="muted"> {text.roster.moreTasks(props.task.more)}</span>
      </Show>
      <Show when={mark()}>
        {(mark) => (
          <span
            class="roster-task-ended stop-words"
            data-tone={mark().tone}
            title={mark().words}
            role="status"
          >
            {mark().words}
          </span>
        )}
      </Show>
    </>
  );
}

export function MissingPm(props: {
  busy: boolean;
  onAdd: () => void;
  children?: JSX.Element;
}) {
  return (
    <div class="missing-pm">
      {props.children ?? <p>{text.roster.missingPm}</p>}
      <button
        type="button"
        class="ov-button"
        disabled={props.busy}
        onClick={props.onAdd}
      >
        {text.roster.addPm}
      </button>
    </div>
  );
}

export type RoleForm =
  | { kind: "role" | "pm"; draft: RoleDraft }
  | { kind: "adopt"; draft: RoleDraft; defaults: RoleLaunchDefaults };

export function CoreRoster(props: {
  controls: ProjectTerminalActions;
  roster: CoreProjectRoster;
  open: boolean;
  sandbox?: true;
  adoption: RoleAdoption;
  /** Brings the role's terminal into view. */
  onOpen: (terminalId: string) => void;
  adding?: RoleForm;
  onAdd: (defaults?: RoleLaunchDefaults) => RoleForm;
  onClose: () => void;
  onAddPm: () => void;
  /** The task a role holds; undefined until the task journal is read. */
  taskOf?: (roleId: string) => RoleTask | null | undefined;
}) {
  const titleId = createUniqueId();
  const columns = text.roster.columns;
  const { terminals, waiting, failed, count } = props.roster;
  const core = useCore();
  const control = useControlActions();
  // A line that comes under one row moves the rows below it, so it waits for a press to end.
  const press = createPress();
  const tree = createMemo(() =>
    rosterTree(
      treeRows(
        terminals(),
        waiting(),
        props.roster.roles(),
        props.roster.rolesLive(),
      ),
    ),
  );
  const [opened, setOpened] = createSignal<readonly string[]>(
    untrack(() => readOpenBranches(props.controls.projectId())),
  );
  const isOpen = (roleId: string) => {
    if (opened().includes(roleId)) return true;
    const sought = props.roster.sought();
    return Boolean(
      sought &&
      tree()
        .under.get(roleId)
        ?.some((row) => row.roleId === sought),
    );
  };
  const toggle = (roleId: string) => {
    const others = opened().filter((id) => id !== roleId);
    const next = isOpen(roleId) ? others : [...others, roleId];
    if (next === others) props.roster.seek(undefined);
    setOpened(next);
    writeOpenBranches(props.controls.projectId(), next);
  };
  // Whoever went stays marked while the page is looked at, folded or not.
  const branches = createMemo<ReturnType<typeof openBranches>>((last) =>
    openBranches(tree(), isOpen, props.open ? last : undefined),
  );
  // A client that never reported is told from one that is slow by the time.
  const now = createMinuteClock(() => props.open);
  /**
   * The row says something that the person has to act on. A folded branch counts
   * exactly these agents and leaves their rows in sight, so a new notice of a
   * row is added here as well.
   */
  const needsPerson = (row: TreeRow) => {
    const { terminal, roleId, roleKey, control: own } = row;
    // It never started: only a start that was refused asks for anything.
    if (!terminal)
      return Boolean(
        (roleKey && props.controls.startRefusal(roleKey)) ||
        props.roster.roles().find(({ id }) => id === roleId)?.refused_starts
          ?.length,
      );
    const recovery = control()?.recovery(roleId);
    const back = comesBack(terminal, recovery);
    const task = props.taskOf?.(roleId);
    const why = task?.ended?.why;
    const returnsAt = recovery?.next_check_at ?? why?.until;
    return (
      rosterTone(terminal, recovery) === "danger" ||
      back?.kind === "held" ||
      // Of one that comes back by itself nobody knows when.
      (back?.kind === "waiting" && !recovery?.next_check_at) ||
      // Also of a letter, exactly while its mark is there (`ownerTerminalMail`).
      Boolean(terminal.waits || terminal.refused_starts?.length) ||
      terminal.agent?.state === "waiting_approval" ||
      terminal.agent?.state === "at_limit" ||
      launchUnconfirmed(terminal, own) ||
      hookStatus({
        terminal,
        now: now(),
        launchNoticeShown: unverifiedLaunch(own, terminal) !== null,
      }).place === "problem" ||
      terminal.exit?.reason === "spawn_failed" ||
      // A stop asks for nothing while adehq goes on by itself at a known time.
      (Boolean(task?.ended) &&
        !(why?.goes_on && !why.try_failed && returnsAt)) ||
      Boolean(task?.warning)
    );
  };
  const left = createMemo<ReturnType<typeof inSight>>((last) =>
    inSight(tree(), isOpen, needsPerson, props.open ? last : undefined),
  );
  const rows = press.hold(() => ({
    top: tree().top,
    branches: branches(),
    left: left(),
  }));
  /** The branch whole, or folded with whoever needs the person. */
  const shownIn = (roleId: string): readonly TreeRow[] => {
    const { branches, left } = rows();
    const whole = branches.get(roleId);
    const some = left.get(roleId);
    // The press that folds or unfolds still holds the list as it was.
    return isOpen(roleId)
      ? (whole ?? some ?? [])
      : (some ?? whole?.filter((row) => !row.gone && needsPerson(row)) ?? []);
  };
  const [list, setList] = createSignal<HTMLUListElement>();
  /** Goes to who waits in the branch; the next press, to the next. */
  let visited: string | undefined;
  const [goal, setGoal] = createSignal<
    { head: string; roleId: string } | undefined
  >();
  /** What a press on the row goes to: its tab, or the start of one without. */
  const openerOf = ({ terminal, roleKey }: TreeRow) =>
    terminal
      ? `[data-opener="roster:${CSS.escape(terminal.id)}"]`
      : `[data-role-key="${CSS.escape(roleKey ?? "")}"] [data-waiting-start]`;
  const goalRow = (target: { head: string; roleId: string }) =>
    shownIn(target.head).find(({ roleId }) => roleId === target.roleId);
  const goToAttention = (roleId: string) => {
    const waits = (tree().under.get(roleId) ?? []).filter(needsPerson);
    const next =
      waits[waits.findIndex((row) => row.roleId === visited) + 1] ?? waits[0];
    if (!next) return;
    visited = next.roleId;
    setGoal({ head: roleId, roleId: next.roleId });
  };
  // The press itself still holds the list: the row comes once it has ended.
  createEffect(
    () => {
      const target = goal();
      // The goal itself, so that a change of the list takes no focus again.
      return target && goalRow(target) ? target : undefined;
    },
    (target) => {
      if (!target) return;
      const frame = requestAnimationFrame(() => {
        // Looked up only now: its first tab can have taken the start's place.
        const goes = goalRow(target);
        if (!goes) return;
        const selector = openerOf(goes);
        const row = list()?.querySelector<HTMLElement>(selector);
        if (!row) return;
        row.scrollIntoView({ block: "nearest" });
        row.focus({ preventScroll: true });
        keepShown(row, selector);
      });
      return () => {
        cancelAnimationFrame(frame);
      };
    },
  );
  createEffect(list, (element) =>
    element ? holdPlace(element, ".roster-item, .row-fold") : undefined,
  );
  const planProject = createMemo(() => {
    if (!props.open || props.sandbox) return undefined;
    return tree().top.some(
      ({ terminal, roleId }) =>
        terminal && offersStart(terminal, control()?.recovery(roleId)),
    )
      ? props.controls.projectId()
      : undefined;
  });
  const startPlan = useRoleAccountPlan({
    actions: props.controls.accounts,
    projectId: planProject,
    terminal: () => undefined,
    refusal: () => undefined,
  });
  const standalone = createMemo(() =>
    props.controls.terminals().flatMap((terminal) => {
      if (terminal.agent || terminal.state !== "running") return [];
      const client = terminal.hand_session?.client ?? terminalClient(terminal);
      return client ? [{ terminal, client }] : [];
    }),
  );
  /** A row with its own start shows its operation below the button. */
  const rowAnswers = () =>
    Boolean(rosterLaunch(props.controls)) ||
    waiting().some((role) => props.controls.startRefusal(role.key));
  let addButton: HTMLButtonElement | undefined;
  let opener: { form: RoleForm; button: HTMLButtonElement } | undefined;
  const add = (from: HTMLButtonElement, launch?: RoleLaunchDefaults) => {
    props.controls.action.clear();
    opener = { form: props.onAdd(launch), button: from };
  };
  const close = (form: RoleForm) => {
    if (props.adding !== form) return;
    props.onClose();
    props.controls.action.clear();
    const button = opener?.form === form ? opener.button : undefined;
    opener = undefined;
    onSettled(() => (button?.isConnected ? button : addButton)?.focus());
  };
  /** A role with a tab: its row, and under it what is said of its launch and its task. */
  const roleItem = (row: () => TreeRow, under?: string) => {
    // The tree makes its rows anew: only a change of this agent is one here.
    const item = createMemo(() => row().terminal!);
    const gone = createMemo(() => row().gone);
    const task = () => (gone() ? null : (props.taskOf?.(row().roleId) ?? null));
    return (
      <li class="roster-item">
        <RoleRow
          controls={props.controls}
          terminal={item()}
          roleKey={row().roleKey}
          open={props.open}
          accountPlan={startPlan}
          hold={press.hold}
          sandbox={props.sandbox}
          under={under}
          task={under ? task() : null}
          held={props.taskOf?.(row().roleId)}
          gone={gone() && { control: row().control }}
          onOpen={props.onOpen}
        />
        <Show when={!under}>
          <RosterLaunch
            roleId={row().roleId}
            terminal={item()}
            onScreen={(terminalId) => {
              props.controls.revealTerminal();
              props.controls.askDetails(terminalId);
              props.onOpen(terminalId);
            }}
          />
          <Show when={task()}>{(held) => <RoleTaskLine task={held()} />}</Show>
        </Show>
      </li>
    );
  };
  const waitingItem = (item: () => Common_AdapterRole) => {
    const { controls } = props;
    let place: HTMLLIElement | undefined;
    const { launch, asks, setInUse } = createListLaunch(
      controls,
      item,
      press.hold,
      () => place,
      () => props.open,
    );
    const refusal = press.hold(() => controls.startRefusal(item().key));
    const removal = press.hold(() =>
      controls.roleRefusal("role.remove", item().id),
    );
    // The open form of a new role answers its own start.
    const answer = createAnswerView(
      () => refusal() ?? removal(),
      () => !props.adding && controls.action.running(),
      { error: () => controls.action.error() },
    );
    return (
      <li class="roster-item" ref={(element) => (place = element)}>
        <WaitingRow
          controls={controls}
          onlyPm={
            controls.roleControl() && onlyPm(props.roster.roles(), item().id)
          }
          role={item()}
          launch={launch}
          hold={press.hold}
          asks={asks()}
          onInUse={setInUse}
          open={props.open}
        />
        <WaitingRowQuestion
          controls={controls}
          role={item()}
          launch={launch}
          hold={press.hold}
        />
        <Show when={launch.why()}>
          {(why) => <PressNote presses={launch.asked()}>{why()}</PressNote>}
        </Show>
        <Show when={refusal() ?? removal()}>
          <div class="press-answer" ref={answer.place}>
            <Show
              when={refusal()}
              fallback={<ErrorMessage error={removal()} />}
            >
              {(error) => <StartError controls={controls} error={error()} />}
            </Show>
          </div>
        </Show>
      </li>
    );
  };
  // Untracked, as in a list: what a row reads while it is made does not make it
  // anew, and its focus and answers stay.
  const treeRow = (row: () => TreeRow, under?: string) => (
    <Show
      when={row().terminal !== undefined}
      fallback={untrack(() => waitingItem(createMemo(() => row().waiting!)))}
    >
      {untrack(() => roleItem(row, under))}
    </Show>
  );
  /** The agents a role started, folded until the person opens them. */
  const branchItem = (row: () => TreeRow) => {
    const id = () => row().roleId;
    const shown = () => shownIn(id());
    const numbers = createMemo(() =>
      branchNumbers(tree().under.get(id()) ?? [], needsPerson),
    );
    const title = () => {
      const { terminal, waiting } = row();
      return terminal?.title ?? (waiting ? shownRoleTitle(waiting) : "");
    };
    return (
      <li class="roster-fold">
        <RowFold
          open={isOpen(id())}
          keeps={shown().length > 0}
          onToggle={() => toggle(id())}
          of={branch.of(title())}
          facts={
            <>
              <Show when={numbers().attention > 0}>
                <button
                  type="button"
                  class="quiet row-fold-attention"
                  onClick={() => goToAttention(id())}
                >
                  <span class="state-dot" aria-hidden="true" />
                  <span class="visually-hidden">{branch.of(title())} </span>
                  <span>{branch.attention(numbers().attention)}</span>
                </button>
              </Show>
              <span class="row-fold-numbers">
                <For each={["working", "free", "stopped"] as const}>
                  {(kind) => (
                    <Show when={numbers()[kind] > 0}>
                      <span>{branch[kind](numbers()[kind])}</span>
                    </Show>
                  )}
                </For>
              </span>
            </>
          }
          empty={
            numbers().total === 0 && shown().length === 0
              ? branch.none
              : undefined
          }
          panel={() => (
            <ul class="roster-branch" aria-label={branch.of(title())}>
              <For each={shown()} keyed={(item) => item.key}>
                {(item) => treeRow(item, id())}
              </For>
            </ul>
          )}
        >
          {text.roster.count(numbers().total)}
        </RowFold>
      </li>
    );
  };
  const content = () => (
    <section class="team-section" aria-labelledby={titleId}>
      <div class="team-section-head roster-heading">
        <h3 id={titleId} tabindex="-1" data-view-title>
          {text.roster.title}
        </h3>
        <span class="count">
          {strings.number(count() + standalone().length)}
        </span>
        <div class="roster-heading-actions">
          <Show
            when={
              core?.projectAgents &&
              terminals().some(
                (tab) =>
                  tab.agent &&
                  (tab.state === "running" || tab.state === "starting"),
              )
                ? core.projectAgents
                : undefined
            }
          >
            {(run) => (
              <PersonStopButton
                projectId={props.controls.projectId()}
                run={run()}
                action="stop_all"
              />
            )}
          </Show>
          <Show
            when={
              props.controls.roleAvailable() &&
              (!props.adding || props.adding.kind === "pm")
            }
          >
            <button
              ref={(element) => (addButton = element)}
              type="button"
              class="roster-add ov-button"
              disabled={props.controls.busy() || props.adoption.checking()}
              onClick={(event) => add(event.currentTarget)}
            >
              {text.roster.add}
            </button>
          </Show>
        </div>
      </div>
      <Show when={!props.adding && props.roster.missingPm()}>
        <MissingPm
          busy={props.controls.busy() || props.adoption.checking()}
          onAdd={props.onAddPm}
        />
      </Show>
      <Show when={props.adding} keyed>
        {(form) => (
          <CoreRoleForm
            controls={props.controls}
            defaults={form.kind === "adopt" ? form.defaults : undefined}
            draft={form.draft}
            roles={
              props.roster.read().state === "done"
                ? props.roster.roles()
                : undefined
            }
            hideOperation={rowAnswers()}
            onClose={() => close(form)}
          />
        )}
      </Show>
      <Show when={failed() && !(props.adding && props.controls.roleControl())}>
        <p class="muted" role="status">
          {text.roster.live.failed}
        </p>
      </Show>
      <Show
        when={count() > 0 || standalone().length > 0}
        fallback={
          <div class="region-empty">
            <p class="empty-title">{text.roster.live.empty}</p>
            <p class="muted">{text.roster.live.emptyText}</p>
          </div>
        }
      >
        <div
          class="roster-table"
          data-live=""
          data-standalone={standalone().length ? "" : undefined}
        >
          <div class="roster-columns" aria-hidden="true">
            <span class="roster-column-name">{columns.agent}</span>
            <span>{columns.model}</span>
            <span>{columns.account}</span>
            <span>{columns.state}</span>
            <span>{text.roster.live.folder}</span>
          </div>
          <ul
            class="roster"
            aria-label={text.roster.title}
            ref={(element) => setList(element)}
            onPointerDown={press.begin}
          >
            <For each={rows().top} keyed={(item) => item.key}>
              {(item) => (
                <>
                  {treeRow(item)}
                  <Show
                    when={
                      startsAgents(item()) || tree().under.has(item().roleId)
                    }
                  >
                    {branchItem(item)}
                  </Show>
                </>
              )}
            </For>
            <For each={standalone()} keyed={({ terminal }) => terminal.id}>
              {(item) => {
                const nameId = createUniqueId();
                const terminal = () => item().terminal;
                const client = () => item().client;
                const facts = () => terminal().hand_session;
                const adoption = props.adoption.forTerminal(
                  terminal,
                  client,
                  add,
                );
                const account = () =>
                  props.controls
                    .accounts()
                    ?.list()
                    .find((item) => item.id === facts()?.account_id)?.label;
                const clientName = () => clientNames[client()];
                return (
                  <li class="roster-item roster-standalone">
                    <div class="agent-row agent-row-standalone">
                      <span class="agent-mark" aria-hidden="true">
                        {agentShort(clientName())}
                      </span>
                      <button
                        type="button"
                        class="quiet agent-row-identity"
                        onClick={() => props.onOpen(terminal().id)}
                      >
                        <AgentRowName id={nameId} name={clientName()} />
                      </button>
                      <span class="agent-row-details">
                        <span
                          class="agent-row-model"
                          {...modelIdAttributes(facts()?.model)}
                        >
                          <ClientName client={client()}>
                            {modelName(facts()?.model ?? role.default)}
                          </ClientName>
                        </span>
                        <span
                          class="agent-row-account"
                          translate="no"
                          title={account() ?? text.noAccount}
                        >
                          {account() ?? text.noAccount}
                        </span>
                        <span class="agent-row-state">
                          <span class="agent-state" data-tone="muted">
                            <span class="state-dot" aria-hidden="true" />
                            <span>{strings.terminal.standalone}</span>
                          </span>
                        </span>
                        <span
                          class="agent-row-task"
                          translate="no"
                          title={terminal().cwd}
                        >
                          {folder(terminal().cwd)}
                        </span>
                      </span>
                      <div class="agent-row-adopt">
                        <Show when={adoption.visible()}>
                          <button
                            type="button"
                            class="ov-button"
                            disabled={
                              Boolean(props.adding) ||
                              props.controls.busy() ||
                              props.adoption.checking()
                            }
                            aria-describedby={
                              adoption.reason() ? adoption.id : undefined
                            }
                            onClick={(event) =>
                              void adoption.check(event.currentTarget)
                            }
                          >
                            {adoption.label()}
                          </button>
                        </Show>
                      </div>
                    </div>
                    <Show when={adoption.reason()}>
                      {(reason) => (
                        <p
                          class="muted roster-standalone-choice"
                          id={adoption.id}
                          role="status"
                        >
                          {reason()}
                        </p>
                      )}
                    </Show>
                  </li>
                );
              }}
            </For>
          </ul>
        </div>
      </Show>
    </section>
  );
  return <ChargeNoticeScope>{content()}</ChargeNoticeScope>;
}
