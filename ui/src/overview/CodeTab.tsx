// «Код»: where the project's code is and what is beside it.
import { Show } from "solid-js";
import { linkedWorktreeCount, type Project } from "../data/projects-source";
import { OpenIcon } from "../shell/icons";
import { useNotice } from "../shell/notice";
import { showPlaceholderControls } from "../shell/placeholder-controls";
import { strings } from "../strings";
import { TabPanel } from "./TabPanel";

const text = strings.overview.code;

export function CodeTab(props: { project: Project }) {
  const notice = useNotice();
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
      <p class="muted">{text.later}</p>
      <Show when={showPlaceholderControls}>
        <div class="tab-actions">
          <button
            type="button"
            class="ov-button"
            onClick={() => notice.say(strings.shell.later.ide)}
          >
            <OpenIcon />
            {strings.shell.header.openIde}
          </button>
        </div>
      </Show>
    </TabPanel>
  );
}
