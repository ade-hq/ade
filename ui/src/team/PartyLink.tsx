// ADE-486: a role's name in a task as the way to that role. On the demo's
// team it opens the agent's view; on the core's team, whose `agents` stay
// empty, it opens the role's terminal. A role that was put away has no
// terminal, and its name stays plain text.
import { Show, createContext, useContext } from "solid-js";
import type { TeamSession } from "./session";
import type { Party } from "./team-source";

/** Opens the terminal of a role; undefined for a role without one. */
export type RoleTerminal = (roleId: Party) => (() => void) | undefined;

export const RoleTerminalContext = createContext<RoleTerminal>(() => undefined);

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
  const terminal = useContext(RoleTerminalContext);
  const name = () => props.session.partyName(props.id);
  const opener = () => `${props.place}:${props.id}`;
  const open = (): (() => void) | undefined => {
    const view = props.onOpen;
    if (view && props.session.agent(props.id))
      return () => view(props.id, opener());
    return terminal(props.id);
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
