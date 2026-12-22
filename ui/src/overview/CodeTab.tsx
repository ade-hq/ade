// «Код»: where the project's code is and what is beside it.
import { Show } from "solid-js";
import { linkedWorktreeCount, type Project } from "../data/projects-source";
import { OpenInIde } from "../core/Editor";
import { Dropdown, type DropdownOption } from "../shell/Dropdown";
import { strings } from "../strings";
import { TabPanel } from "./TabPanel";
import { TaskChanges } from "./TaskChanges";

const text = strings.overview.code;

export function CodeTab(props: {
  project: Project;
  editorFolder?: string;
  folders: DropdownOption<string>[];
  checkout: string;
  selectCheckout: (id: string) => void;
}) {
  const checkoutName = () =>
    props.folders.find((folder) => folder.value === props.checkout)?.label ??
    strings.editor.projectFolder;

  return (
    <TabPanel title={text.title}>
      <dl class="facts">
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
        <div>
          <dt>{text.worktrees}</dt>
          <dd>{strings.number(linkedWorktreeCount(props.project))}</dd>
        </div>
      </dl>
      <Show when={props.editorFolder}>
        {(folder) => (
          <div class="tab-actions">
            <Show when={props.folders.length > 1}>
              <Dropdown
                label={strings.editor.folder}
                value={props.checkout}
                options={props.folders}
                onChange={props.selectCheckout}
              />
            </Show>
            <OpenInIde folder={folder()} targetName={checkoutName()} />
          </div>
        )}
      </Show>
      <Show when={props.project.id} keyed>
        {(project) => <TaskChanges project={project} />}
      </Show>
    </TabPanel>
  );
}
