// «Настройки»: the project's record as ADE keeps it, and what the overview
// shows. Removing a project from the list comes with `project.remove`.
import type { JSX } from "@solidjs/web";
import { Show, createMemo, createSignal, createUniqueId } from "solid-js";
import { AccountPlanEditor } from "../accounts/AccountPlanEditor";
import { LimitPolicySettings } from "../accounts/LimitPolicySettings";
import { ProjectAccounts } from "../accounts/ProjectAccounts";
import { ProjectCatalogue } from "../catalogue/ProjectCatalogue";
import { ProjectCleanupSettings } from "../core/CleanupSettings";
import { DocumentLanguageSetting } from "../core/DocumentLanguageSetting";
import { createAction, createAnswerView, ErrorMessage } from "../core/parts";
import { useControlActions } from "../core/ApprovalRows";
import {
  ProjectCompaction,
  ProjectConsents,
  ProjectMode,
} from "../core/ProjectControl";
import type { CoreActions, Project } from "../data/projects-source";
import { useNotice } from "../shell/notice";
import { showPlaceholderControls } from "../shell/placeholder-controls";
import { strings } from "../strings";
import { settingText } from "../core/settings-registry";
import { saveDeployPreference } from "./deploy-preference";
import { projectLayout, resetLayout } from "./layout";
import { MergePolicySettings } from "./MergePolicy";
import { TerminalHistorySettings } from "./TerminalHistory";
import "./overview.css";

const text = strings.overview.settings;

export function SettingsTab(props: {
  project: Project;
  core?: CoreActions;
  open: boolean;
  /** The removal control provided by the project source. */
  remove?: JSX.Element;
  run?: JSX.Element;
}) {
  const notice = useNotice();
  const remove = createMemo(() => props.remove);
  const action = createAction(props.core);
  const answer = createAnswerView(action.error, action.running);
  const refusal = (control: string) => (
    <Show when={answer.at(control) && action.error()}>
      {(error) => <ErrorMessage error={error()} plain place={answer.place} />}
    </Show>
  );
  // control.md section 10: on a core that offers role control.
  const control = useControlActions();
  const titleId = createUniqueId();
  const overviewId = createUniqueId();
  const deployLabelId = createUniqueId();
  const hintId = createUniqueId();
  const resetId = createUniqueId();
  const removeId = createUniqueId();
  // ADE-167: a card per group, as on the app's Settings page; rows put the
  // name on the left and the control on the right.
  return (
    <section class="tab-panel project-settings" aria-labelledby={titleId}>
      <div class="settings-section">
        <h3 id={titleId}>{text.title}</h3>
        <dl class="facts">
          <div>
            <dt>{text.name}</dt>
            <dd>{props.project.name}</dd>
          </div>
          <div>
            <dt>{text.key}</dt>
            <dd class="path" translate="no">
              {props.project.key}
            </dd>
          </div>
          <div>
            <dt>{text.path}</dt>
            <dd class="path" translate="no">
              {props.project.path}
            </dd>
          </div>
          <div>
            <dt>{text.branch}</dt>
            <dd translate="no">
              {props.project.default_branch ?? strings.page.defaultBranch(null)}
            </dd>
          </div>
        </dl>
        <Show when={props.core}>
          {(core) => (
            <DocumentLanguageSetting
              core={core()}
              projectId={props.project.id}
              open={props.open}
            />
          )}
        </Show>
      </div>
      {props.run}
      <section class="settings-section" aria-labelledby={overviewId}>
        <h4 id={overviewId}>{text.overview}</h4>
        <div class="settings-group">
          <label class="settings-switch">
            <span class="settings-switch-text">
              <span id={deployLabelId}>
                {settingText("show_deploy", "label")}
              </span>
              <span id={hintId} class="muted">
                {settingText("show_deploy", "description")}
              </span>
            </span>
            <input
              type="checkbox"
              role="switch"
              aria-labelledby={deployLabelId}
              aria-describedby={hintId}
              checked={
                !projectLayout(props.project.id).hidden.includes("deploy")
              }
              disabled={action.running()}
              onChange={(event) => {
                const visible = event.currentTarget.checked;
                event.currentTarget.checked = !projectLayout(
                  props.project.id,
                ).hidden.includes("deploy");
                answer.pressed("deploy");
                void action.run(
                  () =>
                    saveDeployPreference(props.core, props.project.id, visible),
                  "shown",
                );
              }}
            />
          </label>
          {refusal("deploy")}
          <div class="settings-row">
            <span class="settings-row-text">
              <span>{text.layout}</span>
              <span id={resetId} class="muted">
                {text.resetLayoutHint}
              </span>
            </span>
            <button
              type="button"
              class="ov-button quiet"
              aria-describedby={resetId}
              disabled={action.running()}
              onClick={() => {
                answer.pressed("layout");
                void action.run(async () => {
                  await saveDeployPreference(
                    props.core,
                    props.project.id,
                    true,
                  );
                  resetLayout(props.project.id);
                  notice.say(text.layoutReset);
                });
              }}
            >
              {text.resetLayout}
            </button>
          </div>
          {refusal("layout")}
        </div>
      </section>
      {/* ADE-193: on a core that keeps the history per project. */}
      <Show
        when={props.core && props.project.terminal_history_lines !== undefined}
      >
        <TerminalHistorySettings
          project={props.project}
          core={props.core!}
          lines={props.project.terminal_history_lines ?? 0}
        />
      </Show>
      <Show when={props.core}>
        {(core) => (
          <ProjectCleanupSettings
            core={core()}
            projectId={props.project.id}
            open={props.open}
          />
        )}
      </Show>
      <Show when={!props.project.sandbox && props.core && control()}>
        {(actions) => (
          <ProjectMode project={props.project} actions={actions()} />
        )}
      </Show>
      <Show when={props.core && control()?.localRoleSettings()}>
        <ProjectCompaction
          projectId={props.project.id}
          core={props.core!}
          sandbox={props.project.sandbox}
        />
      </Show>
      {/* S3-T6: the merge policy, on the core and on demo data alike. */}
      <MergePolicySettings projectId={props.project.id} open={props.open} />
      {/* S11-f: on demo data until the catalogue's wire lands. */}
      <Show when={!props.core}>
        <ProjectCatalogue
          projectKey={props.project.key}
          projectId={props.project.id}
        />
      </Show>
      <Show keyed when={props.open && !props.project.sandbox && props.core}>
        {(core) => (
          <Show keyed when={props.project.id}>
            {(id) => <ProjectAccountSettings core={core} projectId={id} />}
          </Show>
        )}
      </Show>
      <Show when={!props.project.sandbox && control()}>
        {(actions) => (
          <ProjectConsents
            projectId={props.project.id}
            actions={actions()}
            open={props.open}
          />
        )}
      </Show>
      <Show when={remove() || showPlaceholderControls}>
        <section class="settings-section" aria-labelledby={removeId}>
          <h4 id={removeId}>{text.removeTitle}</h4>
          <div class="settings-group">
            <div class="settings-row project-settings-remove">
              {/* The button names the action; this is its hint, small as the
                  other rows' hints. */}
              <span class="settings-row-text">
                <span class="muted">
                  {props.project.sandbox
                    ? text.removeSandboxHint
                    : text.removeHint}
                </span>
              </span>
              {remove() ?? (
                <Show when={showPlaceholderControls}>
                  <button
                    type="button"
                    class="ov-button quiet"
                    onClick={() => notice.say(strings.shell.later.remove)}
                  >
                    {text.remove}
                  </button>
                </Show>
              )}
            </div>
          </div>
        </section>
      </Show>
    </section>
  );
}

function ProjectAccountSettings(props: {
  core: CoreActions;
  projectId: string;
}) {
  const offered = () => props.core.accounts();
  const lastActions = createMemo<ReturnType<typeof offered>>(
    (previous) => offered() ?? previous ?? null,
  );
  const [limitDirty, setLimitDirty] = createSignal(false);
  const [planDirty, setPlanDirty] = createSignal(false);
  const limitAvailable = () => offered()?.limitPolicy?.available() ?? false;
  const planAvailable = () => offered()?.planAvailable() ?? false;

  return (
    <>
      <Show when={lastActions()}>
        {(actions) => (
          <>
            <Show when={limitAvailable() || limitDirty()}>
              <LimitPolicySettings
                core={props.core}
                actions={actions()}
                projectId={props.projectId}
                projectDraft={{
                  available: limitAvailable,
                  onDirty: setLimitDirty,
                }}
              />
            </Show>
            <Show
              when={planAvailable() || planDirty()}
              fallback={
                <Show when={offered()}>
                  {(legacy) => (
                    <ProjectAccounts
                      core={props.core}
                      actions={legacy()}
                      projectId={props.projectId}
                    />
                  )}
                </Show>
              }
            >
              <AccountPlanEditor
                core={props.core}
                actions={actions()}
                projectId={props.projectId}
                projectDraft={{
                  available: planAvailable,
                  onDirty: setPlanDirty,
                }}
              />
            </Show>
          </>
        )}
      </Show>
      <Show
        when={
          !offered() &&
          props.core.connection().state !== "live" &&
          (!limitDirty() || !planDirty())
        }
      >
        <p class="muted" role="status">
          {strings.handover.disconnected}
        </p>
      </Show>
    </>
  );
}
