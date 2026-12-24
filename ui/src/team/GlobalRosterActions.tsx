import { For, Show, createSignal, onSettled } from "solid-js";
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
import { StartError } from "../core/StartError";
import { createRoleAdoption } from "../core/RoleAdoption";
import { ManagedLaunchNotice } from "../core/RoleTabHeader";
import { StartForm } from "../core/SingleAgent";
import {
  createAction,
  createAnswerView,
  ErrorMessage,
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
import { rosterTargetHref } from "./roster-target";

const text = strings.team.global;

export function RosterOperation(props: { controls: ProjectTerminalActions }) {
  // The controls are of this project's place in the list alone: whatever runs
  // on them was pressed here, and is answered here.
  const answer = createAnswerView(
    () => props.controls.action.error(),
    () => props.controls.action.running(),
  );
  /** The stopped role that was started again; a new agent has no tab yet. */
  const relaunched = () =>
    props.controls
      .terminals()
      .find((terminal) => props.controls.managedLaunchFor(terminal));
  return (
    <>
      <ManagedLaunchNotice
        controls={props.controls}
        terminal={relaunched()}
        answer={answer}
      />
      <Show when={!props.controls.managedPreparing()}>
        <Progress
          action={props.controls.action}
          what={strings.terminal[props.controls.activity()]}
        />
      </Show>
      <Show when={props.controls.operationError()}>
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
  roleNames?: readonly { name: string; state: "idle" }[];
}) {
  const adoption = createRoleAdoption(props.controls, () => props.single);
  const [form, setForm] = createSignal<{
    opener: HTMLButtonElement;
    defaults: RoleLaunchDefaults;
  }>();
  const close = () => {
    const opener = form()?.opener;
    setForm(undefined);
    props.controls.action.clear();
    onSettled(() => {
      if (opener?.isConnected) opener.focus();
    });
  };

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
                  setForm({ opener, defaults });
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
            team={props.roleNames ?? []}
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
    void mode.run(() =>
      actions
        ? actions.setAgentMode(props.project.id, "team")
        : client.request("settings.set", {
            id: "agent_mode",
            project_id: props.project.id,
            value: "team",
          }),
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
      </Show>
      <Show when={mode.error()}>
        {(error) => <ErrorMessage error={error()} />}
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
      <RosterOperation controls={controls} />
    </div>
  );
}
