// ADE-539: in the agent's «⋯», the folder, the branch and the task it works on,
// with the way to each: the folder's row in «Worktree», where its whole path
// stands (a phone has no tooltip), the task, «Код» at the folder, the editor.
import { Match, Show, Switch } from "solid-js";
import type { Worktree } from "../data/projects-source";
import { folderName } from "../format";
import type { Common_Terminal } from "../ipc/wire.generated";
import { CodeIcon } from "../shell/icons";
import { strings } from "../strings";
import type { RoleTask } from "./CoreRoster";
import { OpenInIde, editorSupported } from "./Editor";

const text = strings.team.task;
const people = strings.core.worktrees.people;

export interface RolePlace {
  folder: Worktree | "deleted";
  /** Null without one; the tasks can be refused, or not read yet. */
  task: Pick<RoleTask, "key" | "title" | "more"> | "failed" | "unread" | null;
}

export interface RolePlaces {
  /** Null while the project's folders are not known. */
  of(terminal: Common_Terminal): RolePlace | null;
  task(key: string): void;
  /** Opens the folder's row in «Worktree». */
  folder(folder: Worktree): void;
  /** Opens «Код» at the folder. */
  changes(folder: Worktree): void;
}

export function RolePlaceGroup(props: {
  place: RolePlace;
  places: RolePlaces;
  /** Closes the menu, whose button is on a tab hidden by then. */
  close: () => void;
}) {
  const folder = () =>
    props.place.folder === "deleted" ? undefined : props.place.folder;
  const ready = () => {
    const found = folder();
    return found?.state === "ready" ? found : undefined;
  };
  const task = () => {
    const found = props.place.task;
    return typeof found === "string" ? null : found;
  };
  const go = (run: (places: RolePlaces) => void) => {
    const { places } = props;
    props.close();
    run(places);
  };
  /** The project's own folder is for no task, so its absence says nothing. */
  const withoutTask = () =>
    props.place.task === null && folder() && folder()?.location !== "main";
  return (
    <div class="role-menu-group role-place">
      <dl>
        <div>
          <dt>{text.folder}</dt>
          <dd>
            <Show when={folder()} fallback={text.folderDeleted}>
              {(found) => (
                <>
                  <button
                    type="button"
                    class="team-link"
                    title={found().path}
                    onClick={() => {
                      const chosen = found();
                      go((places) => places.folder(chosen));
                    }}
                  >
                    <Show
                      when={found().location !== "main"}
                      fallback={strings.editor.projectFolder}
                    >
                      <span translate="no">{folderName(found())}</span>
                    </Show>
                  </button>
                  <Show when={found().state !== "ready"}>
                    <span class="muted">
                      {strings.page.worktrees.state[found().state]}
                    </span>
                  </Show>
                </>
              )}
            </Show>
          </dd>
        </div>
        <Show when={folder()}>
          {(found) => (
            <div>
              <dt>{text.branch}</dt>
              <dd>
                <Show
                  when={found().branch}
                  fallback={strings.page.worktrees.noBranch}
                >
                  {(branch) => (
                    <span
                      class="role-place-cut"
                      title={branch()}
                      translate="no"
                    >
                      {branch()}
                    </span>
                  )}
                </Show>
              </dd>
            </div>
          )}
        </Show>
        <Show when={task()}>
          {(found) => (
            <div>
              <dt>{people.task}</dt>
              <dd>
                <button
                  type="button"
                  class="team-link"
                  onClick={() => {
                    const { key } = found();
                    go((places) => places.task(key));
                  }}
                >
                  <span
                    class="role-place-cut"
                    title={`${found().key} ${found().title}`}
                  >
                    <span class="task-id" translate="no">
                      {found().key}
                    </span>{" "}
                    {found().title}
                  </span>
                </button>
                <Show when={found().more > 0}>
                  <span class="muted">
                    {strings.team.roster.moreTasks(found().more)}
                  </span>
                </Show>
              </dd>
            </div>
          )}
        </Show>
      </dl>
      <Switch>
        <Match when={props.place.task === "failed"}>
          <p class="muted">{people.tasksFailed}</p>
        </Match>
        <Match when={withoutTask()}>
          <p class="muted">{people.noTask}</p>
        </Match>
      </Switch>
      <Show when={ready()}>
        {(found) => (
          <>
            <div class="role-tab-action">
              <button
                type="button"
                class="quiet"
                onClick={() => {
                  const chosen = found();
                  go((places) => places.changes(chosen));
                }}
              >
                <CodeIcon />
                <span class="role-action-label">
                  {strings.terminal.role.viewChanges}
                </span>
              </button>
            </div>
            <Show when={editorSupported()}>
              <div class="role-tab-action">
                <OpenInIde class="quiet" folder={found().path} />
              </div>
            </Show>
          </>
        )}
      </Show>
    </div>
  );
}
