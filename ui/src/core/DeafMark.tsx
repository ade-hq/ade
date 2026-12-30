import { Show, useContext } from "solid-js";
import { ProjectsSourceContext } from "../data/projects-source";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";
import { deafFor, type HeldTask } from "../waiting/unread";

const text = strings.terminal.role;

/** Whom it concerns that the agent of this tab does not listen for messages. */
export function useDeafFor(
  terminal: () => Common_Terminal | undefined,
  task: () => HeldTask | null | undefined,
) {
  const source = useContext(ProjectsSourceContext);
  return () => {
    const roleId = terminal()?.agent?.role_id;
    const control = source?.control?.();
    return deafFor(
      source?.core?.terminalClient()?.welcome.features ?? [],
      roleId && control?.offered
        ? control.actions.role(roleId)?.set
        : undefined,
      task(),
      terminal()?.waits,
    );
  };
}

/** «не слышит сообщения»: a team's role that stands without its open wait. */
export function DeafMark(props: {
  shown?: boolean;
  terminal?: Common_Terminal;
  /** Its open task; undefined until the tasks are read. */
  task: HeldTask | null | undefined;
}) {
  const concerns = useDeafFor(
    () => props.terminal,
    () => props.task,
  );
  const quiet = () =>
    concerns() !== "person" || props.terminal?.waits?.reason !== "unread";
  return (
    <Show when={props.shown}>
      <span
        class="deaf-mark"
        data-quiet={quiet() ? "" : undefined}
        title={quiet() ? text.deafIdle : undefined}
      >
        {text.deaf}
      </span>
    </Show>
  );
}
