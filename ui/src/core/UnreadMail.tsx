import { Show, useContext } from "solid-js";
import { ProjectsSourceContext } from "../data/projects-source";
import { strings } from "../strings";
import { usesUnreadWait } from "../waiting/unread";

const text = strings.terminal.role;

/** The agent's unread-wait mark, or an older core's queued-mail mark. */
export function UnreadMail(props: {
  shown?: boolean;
  count?: number;
  roleId?: string;
}) {
  const source = useContext(ProjectsSourceContext);
  const usesWait = () => {
    const control = source?.control?.();
    const set =
      props.roleId && control?.offered
        ? control.actions.role(props.roleId)?.set
        : undefined;
    return usesUnreadWait(
      source?.core?.terminalClient()?.welcome.features ?? [],
      set,
    );
  };
  const mark = () => {
    if (!props.count) return text.unreadMail;
    return usesWait()
      ? text.unreadWaitMark(props.count)
      : text.unreadMailCount(props.count);
  };
  const label = () =>
    props.count && !usesWait() ? text.unreadMailLabel(props.count) : mark();
  return (
    <Show when={props.shown}>
      <span
        class="unread-mail-mark"
        title={label()}
        role="img"
        aria-label={label()}
      >
        {mark()}
      </span>
    </Show>
  );
}
