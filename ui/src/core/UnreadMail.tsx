import { Show, useContext } from "solid-js";
import { ProjectsSourceContext } from "../data/projects-source";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.terminal.role;

/** The unread-wait mark, or the queued-mail mark where there is no idle-wait rule. */
export function UnreadMail(props: {
  shown?: boolean;
  count?: number;
  roleId?: string;
  terminalState?: Common_Terminal["state"];
}) {
  const source = useContext(ProjectsSourceContext);
  const usesWait = () =>
    source?.core?.unreadMailUsesWait(props.roleId, props.terminalState);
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
