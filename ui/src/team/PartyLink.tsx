// ADE-486: from a task to its roles and its folder.
//
// A role's name in a task is the way to that role. On the demo's
// team it opens the agent's view; on the core's team, whose `agents` stay
// empty, it opens the role's terminal. A role that was put away has no
// terminal, and its name stays plain text.
import { Show, createContext, createMemo, useContext } from "solid-js";
import { strings } from "../strings";
import type { TeamSession } from "./session";
import type { Party, Task } from "./team-source";

const text = strings.team.task;

/** Where a task's roles and its folder are on the project's other tabs. */
export interface TaskPlaces {
  /** Opens the terminal of a role; undefined for a role without one. */
  terminal(roleId: Party): (() => void) | undefined;
  /** The task's folder; null while it is not known, as on the demo. */
  folder(
    task: Task,
  ): { name: string; open: () => void } | "deleted" | "none" | null;
}

export const TaskPlacesContext = createContext<TaskPlaces>({
  terminal: () => undefined,
  folder: () => null,
});

/**
 * A party's name, a control when there is somewhere to go. `place` tells it
 * apart from another control for the same party in this view.
 */
export function PartyLink(props: {
  session: TeamSession;
  id: Party;
  place: string;
  /** Opens the demo agent's own view; without it only a terminal opens. */
  onOpen?: (agentId: string, opener: string) => void;
}) {
  const places = useContext(TaskPlacesContext);
  const name = () => props.session.partyName(props.id);
  const opener = () => `${props.place}:${props.id}`;
  const open = (): (() => void) | undefined => {
    const view = props.onOpen;
    if (view && props.session.agent(props.id))
      return () => view(props.id, opener());
    return places.terminal(props.id);
  };
  return (
    <Show when={open()} fallback={<span>{name()}</span>}>
      <button
        type="button"
        class="team-link"
        data-opener={opener()}
        title={name()}
        onClick={() => open()?.()}
      >
        {name()}
      </button>
    </Show>
  );
}

/** «Папка» among a task's facts: the way to its row in «Worktree». */
export function TaskFolder(props: { task: Task }) {
  const places = useContext(TaskPlacesContext);
  const folder = createMemo(() => places.folder(props.task));
  const link = () => {
    const found = folder();
    return typeof found === "object" ? found : null;
  };
  return (
    <Show when={folder()}>
      <div>
        <dt>{text.folder}</dt>
        <dd>
          <Show
            when={link()}
            fallback={
              folder() === "deleted" ? text.folderDeleted : text.noFolder
            }
          >
            {(found) => (
              <button
                type="button"
                class="team-link mono"
                translate="no"
                onClick={() => found().open()}
              >
                {found().name}
              </button>
            )}
          </Show>
        </dd>
      </div>
    </Show>
  );
}
