// «Настройки»: the project's record as ADE keeps it, and what the overview
// shows. Removing a project from the list comes with `project.remove`.
import type { JSX } from "@solidjs/web";
import { Show, createUniqueId } from "solid-js";
import { ProjectAccounts } from "../accounts/ProjectAccounts";
import { ProjectCatalogue } from "../catalogue/ProjectCatalogue";
import { useControlActions } from "../core/Approvals";
import { ProjectConsents, ProjectMode } from "../core/ProjectControl";
import type { CoreActions, Project } from "../data/projects-source";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { projectLayout, resetLayout, setBlockHidden } from "./layout";
import { TabPanel } from "./TabPanel";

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
  const deployId = createUniqueId();
  const hintId = createUniqueId();
  const resetId = createUniqueId();
  return (
    <TabPanel title={text.title}>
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
      <fieldset class="settings-group">
        <legend>{text.overview}</legend>
        <label class="check" for={deployId}>
          <input
            id={deployId}
            type="checkbox"
            role="switch"
            aria-describedby={hintId}
            checked={!projectLayout(props.project.id).hidden.includes("deploy")}
            onChange={(event) =>
              setBlockHidden(
                props.project.id,
                "deploy",
                !event.currentTarget.checked,
              )
            }
          />
          {text.showDeploy}
        </label>
        <p id={hintId} class="muted settings-hint">
          {text.showDeployHint}
        </p>
        <div class="settings-row">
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
          <p id={resetId} class="muted settings-hint">
            {text.resetLayoutHint}
          </p>
        </div>
      </fieldset>
      <Show when={!props.project.sandbox && props.core && control()}>
        {(actions) => (
          <ProjectMode project={props.project} actions={actions()} />
        )}
      </Show>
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
      {/* ADE-167: its own group, so it does not read as part of the one above. */}
      <fieldset class="settings-group">
        <legend>{text.removeTitle}</legend>
        <Show when={!props.project.sandbox}>
          <p class="muted control-hint">{text.removeHint}</p>
        </Show>
        <div class="tab-actions">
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
      </fieldset>
    </TabPanel>
  );
}
