import {
  For,
  Show,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  onSettled,
} from "solid-js";
import { ClientName } from "../clients/ClientMark";
import { useControlActions } from "../core/ApprovalRows";
import {
  adoptionReason,
  CoreRoleForm,
  type RoleLaunchDefaults,
} from "../core/CoreRoleForm";
import {
  createProjectTerminals,
  type ProjectTerminalActions,
} from "../core/ProjectTerminals";
import { accountName } from "../core/launch-account";
import { StartError } from "../core/StartError";
import { createRoleAdoption } from "../core/RoleAdoption";
import {
  ManagedLaunchNotice,
  RoleAction,
  createRoleStartLine,
} from "../core/RoleTabHeader";
import { StartForm } from "../core/SingleAgent";
import { closeWhenStarted } from "../core/sent-role";
import { createRoleDraft, type RoleDraft } from "../core/start-draft";
import {
  createAction,
  createAnswerView,
  ActionError,
  Progress,
} from "../core/parts";
import {
  singleAgentMode,
  type CoreActions,
  type Project,
} from "../data/projects-source";
import type { Common_Terminal } from "../ipc/wire.generated";
import { ChevronRight } from "../shell/icons";
import { keepPlace } from "../shell/list-place";
import { followInApp } from "../shell/section-list";
import { strings } from "../strings";
import { clientNames } from "../terminal/agents";
import { terminalsHosts } from "../actions/hosts";
import { projectHref, rosterTargetHref } from "./roster-target";

const text = strings.team.global;

export function RowStart(props: {
  controls: ProjectTerminalActions;
  terminal: Common_Terminal;
  sandbox?: true;
  accountId?: string;
  onNextAccount: (line: { label: string; title: string } | undefined) => void;
}) {
  const line = createRoleStartLine({
    get controls() {
      return props.controls;
    },
    get terminal() {
      return props.terminal;
    },
    get sandbox() {
      return props.sandbox;
    },
    get startRefused() {
      return Boolean(
        props.controls.operationError() &&
        props.controls.roleRefusal(
          "agent.relaunch",
          props.terminal.agent?.role_id ?? "",
        ),
      );
    },
  });
  const busy = () => line.action.reason === strings.terminal.role.busy;
  const checkingCharges = () => {
    const launch = props.controls.attemptedLaunch();
    return (
      launch?.op === "agent.relaunch" &&
      launch.args.role_id === props.terminal.agent?.role_id &&
      props.controls.checkingCharges()
    );
  };
  const presentation = () => {
    const account = line.selectedAccount();
    return {
      generation: props.terminal.generation,
      next:
        account && account.id !== props.accountId && !line.hasChargeDisclosure()
          ? {
              label: accountName(props.controls.accounts(), account.id),
              title: account.line,
            }
          : undefined,
      label:
        props.terminal.state === "exited" &&
        !checkingCharges() &&
        !line.primaryStartsFresh()
          ? strings.terminal.role.start
          : line.action.label,
      reason: busy() ? undefined : line.action.reason,
      hint: line.action.hint,
      note: line.action.hintNote,
    };
  };
  // A charge check has its own label. Never carry it into the start that follows.
  type View = ReturnType<typeof presentation>;
  const settled = createMemo((last?: View): View | undefined => {
    if (!busy() && !checkingCharges()) return presentation();
    return last?.generation === props.terminal.generation ? last : undefined;
  });
  const view = createMemo(() =>
    checkingCharges() ? presentation() : (settled() ?? presentation()),
  );
  createEffect(() => view().next, props.onNextAccount);
  onCleanup(() => props.onNextAccount(undefined));
  return (
    <div
      class="global-roster-relaunch"
      data-checking-charges={checkingCharges() ? "" : undefined}
    >
      <RoleAction
        {...line.action}
        label={view().label}
        busyDescription={busy() ? strings.terminal.role.busy : undefined}
        reason={view().reason}
        hint={view().hint}
        hintNote={view().note}
        showReason={!busy() || Boolean(view().reason || view().note)}
      />
      {line.checkCharges()}
    </div>
  );
}

/** The full refusal and its follow-up actions belong to the pressed row. */
export function RowRefusal(props: {
  controls: ProjectTerminalActions;
  terminal: Common_Terminal;
  progressInState: boolean;
}) {
  const refusal = () =>
    props.controls.roleRefusal(
      "agent.relaunch",
      props.terminal.agent?.role_id ?? "",
    );
  const chooseAccount = (roleId: string) => {
    const project = props.controls.projectId();
    const terminal = props.terminal.id;
    const url = new URL(projectHref(project), location.href);
    url.searchParams.set("tab", "terminals");
    url.searchParams.set("terminal", terminal);
    keepPlace();
    history.pushState(null, "", url);
    window.dispatchEvent(new PopStateEvent("popstate"));
    terminalsHosts.whenShown(project, (host) =>
      host.showTerminal(terminal, roleId),
    );
  };
  const answer = createAnswerView(refusal, () =>
    props.controls.action.running(),
  );
  const launch = () => {
    const managed = props.controls.managedLaunchFor(props.terminal);
    return props.progressInState &&
      managed?.state === "preparing" &&
      !managed.instead
      ? undefined
      : managed;
  };
  return (
    <Show when={launch() || (props.controls.operationError() && refusal())}>
      <div
        class="press-answer global-roster-refusal"
        data-progress-in-state={props.progressInState ? "" : undefined}
        ref={answer.place}
      >
        <Show
          when={launch()}
          fallback={
            <StartError
              controls={props.controls}
              chooseAccount={chooseAccount}
              error={refusal()}
            />
          }
        >
          <ManagedLaunchNotice
            controls={props.controls}
            terminal={props.terminal}
          />
        </Show>
      </div>
    </Show>
  );
}

export function RosterOperation(props: {
  controls: ProjectTerminalActions;
  progressInState?: boolean;
}) {
  // The controls are of this project's place in the list alone: whatever runs
  // on them was pressed here, and is answered here or in a role's row.
  const inRow = () =>
    props.controls
      .terminals()
      .some(
        ({ agent }) =>
          agent && props.controls.roleRefusal("agent.relaunch", agent.role_id),
      );
  const answer = createAnswerView(
    () => !inRow() && props.controls.action.error(),
    () => props.controls.action.running(),
  );
  return (
    <>
      <Show when={!props.progressInState}>
        <ManagedLaunchNotice controls={props.controls} answer={answer} />
        <Show
          when={
            !props.controls.managedPreparing() &&
            !props.controls.checkingCharges() &&
            !props.controls.awaitingFullLimit()
          }
        >
          <Progress
            action={props.controls.action}
            what={strings.terminal[props.controls.activity()]}
            late={props.controls.startLate()}
          />
        </Show>
      </Show>
      <Show when={!inRow() && props.controls.operationError()}>
        {(error) => (
          <div class="press-answer" ref={answer.place}>
            <Show
              when={adoptionReason(error())}
              fallback={
                <StartError controls={props.controls} error={error()} />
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
    </>
  );
}

export function StandaloneAgents(props: {
  controls: ProjectTerminalActions;
  terminals: readonly Common_Terminal[];
  single: boolean;
  canAdopt: boolean;
}) {
  const adoption = createRoleAdoption(props.controls, () => props.single);
  const [form, setForm] = createSignal<{
    opener: HTMLButtonElement;
    defaults: RoleLaunchDefaults;
    draft: RoleDraft;
  }>();
  const close = () => {
    const opener = form()?.opener;
    setForm(undefined);
    props.controls.action.clear();
    onSettled(() => {
      if (opener?.isConnected) opener.focus();
    });
  };

  closeWhenStarted(() => form()?.draft.key[0](), {
    waits: props.controls.action.running,
    roles: () => props.controls.projectRoles() ?? [],
    terminals: props.controls.terminals,
    close,
  });

  return (
    <div class="global-roster-standalone">
      <For each={props.terminals} keyed={(item) => item.id}>
        {(terminal) => (
          <Show when={terminal().hand_session?.client} keyed>
            {(client) => {
              const entry = adoption.forTerminal(
                terminal,
                () => client,
                (opener, defaults) => {
                  props.controls.action.clear();
                  setForm({ opener, defaults, draft: createRoleDraft() });
                },
              );
              return (
                <div
                  class="global-roster-standalone-row"
                  data-terminal={terminal().id}
                >
                  <div class="global-roster-actions">
                    <div class="global-roster-standalone-name">
                      <ClientName client={client}>
                        {clientNames[client]}
                      </ClientName>
                      <span class="muted">
                        {props.single ? text.handStarted : text.outsideRole}
                      </span>
                    </div>
                    <Show when={props.canAdopt && entry.visible()}>
                      <button
                        type="button"
                        class={props.single ? "primary" : "ov-button"}
                        disabled={
                          props.controls.busy() ||
                          adoption.checking() ||
                          Boolean(form())
                        }
                        aria-describedby={entry.reason() ? entry.id : undefined}
                        onClick={(event) =>
                          void entry.check(event.currentTarget)
                        }
                      >
                        {entry.label(
                          props.single ? text.makeAgent : undefined,
                          props.single ? text.startNewAgent : undefined,
                        )}
                      </button>
                    </Show>
                  </div>
                  <Show when={entry.reason()}>
                    {(reason) => (
                      <p id={entry.id} class="muted" role="status">
                        {reason()}
                      </p>
                    )}
                  </Show>
                </div>
              );
            }}
          </Show>
        )}
      </For>
      <Show when={props.canAdopt && form()}>
        {(open) => (
          <CoreRoleForm
            controls={props.controls}
            draft={open().draft}
            defaults={open().defaults}
            single={props.single}
            hideOperation
            onClose={close}
          />
        )}
      </Show>
    </div>
  );
}

export function ProjectWithoutRoles(props: {
  project: Project;
  core: CoreActions;
  hand: readonly Common_Terminal[];
}) {
  const controls = createProjectTerminals(props.core, () => props.project.id);
  const mode = createAction(props.core);
  const settings = useControlActions();
  const single = () => singleAgentMode(props.project, true);
  const overview = () => rosterTargetHref(props.project.id, "", true);
  const [starting, setStarting] = createSignal(false);
  let startForm: HTMLDivElement | undefined;
  const toggleStart = () => {
    controls.action.clear();
    const next = !starting();
    setStarting(next);
    if (next)
      onSettled(() =>
        startForm
          ?.querySelector<HTMLButtonElement>('button[type="submit"]')
          ?.focus(),
      );
  };
  const switchMode = () => {
    const client = controls.client();
    if (!client || mode.running()) return;
    const actions = settings();
    void mode.run(
      () =>
        actions
          ? actions.setAgentMode(props.project.id, "team")
          : client.request("settings.set", {
              id: "agent_mode",
              project_id: props.project.id,
              value: "team",
            }),
      "shown",
    );
  };
  return (
    <div class="global-roster-project-controls">
      <div class="global-roster-actions">
        <Show when={single() && controls.roleAvailable()}>
          <button
            type="button"
            class={props.hand.length ? "ov-button" : "primary"}
            aria-expanded={starting() ? "true" : "false"}
            disabled={controls.busy() || mode.running()}
            onClick={toggleStart}
          >
            {strings.projectRun.startAgent}
          </button>
        </Show>
        <a
          class="quiet role-tab-team"
          href={overview()}
          onClick={(event) => followInApp(event, overview())}
        >
          {text.openProject}
        </a>
        <Show
          when={
            single() &&
            (settings() ||
              controls.client()?.welcome.principal.kind === "owner")
          }
        >
          <button
            type="button"
            class="quiet role-tab-team"
            disabled={controls.busy() || mode.running()}
            onClick={switchMode}
          >
            {strings.terminal.single.team}
            <ChevronRight />
          </button>
        </Show>
      </div>
      <ActionError action={mode} />
      <Show when={single() && starting()}>
        <div ref={(element) => (startForm = element)}>
          <StartForm
            controls={controls}
            open
            onTerminals={() => {
              const url = new URL(overview(), location.href);
              url.searchParams.set("tab", "terminals");
              keepPlace();
              history.pushState(null, "", url);
              window.dispatchEvent(new PopStateEvent("popstate"));
            }}
          />
        </div>
        <RosterOperation controls={controls} />
      </Show>
      <Show when={props.hand.length}>
        <StandaloneAgents
          controls={controls}
          terminals={props.hand}
          single={single()}
          canAdopt={
            controls.roleAvailable() &&
            !(single() && starting()) &&
            !mode.running()
          }
        />
      </Show>
      <Show when={!(single() && starting())}>
        <RosterOperation controls={controls} />
      </Show>
    </div>
  );
}
