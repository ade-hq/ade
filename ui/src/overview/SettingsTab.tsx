// «Настройки»: the project's record as ADE keeps it, and what the overview
// shows. Removing a project from the list comes with `project.remove`.
import type { JSX } from "@solidjs/web";
import { Show, createUniqueId } from "solid-js";
import { ProjectAccounts } from "../accounts/ProjectAccounts";
import { ProjectCatalogue } from "../catalogue/ProjectCatalogue";
import { useControlActions } from "../core/ApprovalRows";
import { ProjectConsents, ProjectMode } from "../core/ProjectControl";
import type { CoreActions, Project } from "../data/projects-source";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { projectLayout, resetLayout, setBlockHidden } from "./layout";
import { MergePolicySettings } from "./MergePolicy";
import { TerminalHistorySettings } from "./TerminalHistory";
import "./overview.css";

const text = strings.overview.settings;

export function SettingsTab(props: {
  project: Project;
  core?: CoreActions;
  open: boolean;
  /** The real source's removal (ADE-10o); the demo says it comes later. */
  remove?: JSX.Element;
}) {
  const notice = useNotice();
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
      </div>
      <section class="settings-section" aria-labelledby={overviewId}>
        <h4 id={overviewId}>{text.overview}</h4>
        <div class="settings-group">
          <label class="settings-switch">
            <span class="settings-switch-text">
              <span id={deployLabelId}>{text.showDeploy}</span>
              <span id={hintId} class="muted">
                {text.showDeployHint}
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
              onChange={(event) =>
                setBlockHidden(
                  props.project.id,
                  "deploy",
                  !event.currentTarget.checked,
                )
              }
            />
          </label>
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
              onClick={() => {
                resetLayout(props.project.id);
                notice.say(text.layoutReset);
              }}
            >
              {text.resetLayout}
            </button>
          </div>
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
      <Show when={!props.project.sandbox && props.core && control()}>
        {(actions) => (
          <ProjectMode project={props.project} actions={actions()} />
        )}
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
      <Show
        when={props.open && !props.project.sandbox && props.core?.accounts()}
      >
        {(actions) => (
          <ProjectAccounts
            core={props.core!}
            actions={actions()}
            projectId={props.project.id}
          />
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
            {props.remove ?? (
              <button
                type="button"
                class="ov-button quiet"
                onClick={() => notice.say(strings.shell.later.remove)}
              >
                {text.remove}
              </button>
            )}
          </div>
        </div>
      </section>
    </section>
  );
}
