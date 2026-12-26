import { rosterTitle } from "../core/RoleControl";
import { runsByHand } from "../data/projects-source";
import type {
  Common_AdapterRole,
  Common_ControlRole,
  Common_Terminal,
} from "../ipc/wire.generated";

export interface WorkingAgent {
  id: string;
  accountId: string;
  name: string;
  /** Absent in a session that the person started by hand. */
  roleId?: string;
}

/** Who works on which account now, the oldest agent first. */
export function workingAgents(input: {
  terminals: readonly Common_Terminal[];
  roles: readonly Common_AdapterRole[];
  control: (roleId: string) => Common_ControlRole | null | undefined;
  /** The accounts that the core counts as in use, where the page reads them. */
  running?: ReadonlySet<string>;
}): WorkingAgent[] {
  const roles = new Map(input.roles.map((role) => [role.id, role]));
  const rows = input.terminals.flatMap(
    (terminal): (WorkingAgent & { created?: string | undefined })[] => {
      const agent = terminal.agent;
      const roleId = agent?.role_id;
      const binding =
        agent &&
        terminal.accounts?.find(({ client }) => client === agent.client);
      if (
        roleId &&
        binding &&
        (input.running?.has(binding.account_id) ?? true) &&
        (terminal.state === "starting" || terminal.state === "running")
      ) {
        const role = roles.get(roleId);
        return [
          {
            id: roleId,
            roleId,
            accountId: binding.account_id,
            created: role?.created_at,
            name: rosterTitle(
              terminal.title,
              input.control(roleId) ?? role?.control,
            ),
          },
        ];
      }
      const hand = terminal.hand_session?.account_id;
      return hand && runsByHand(terminal)
        ? [
            {
              id: terminal.id,
              accountId: hand,
              created: terminal.created_at,
              name: terminal.title,
            },
          ]
        : [];
    },
  );
  return rows
    .sort(
      (left, right) =>
        (left.created ?? "\uffff").localeCompare(right.created ?? "\uffff") ||
        left.id.localeCompare(right.id),
    )
    .map(({ created: _created, ...row }) => row);
}

/** The names of those agents by their account. */
export function namesByAccount(agents: readonly WorkingAgent[]) {
  const names = new Map<string, string[]>();
  for (const { accountId, name } of agents) {
    const list = names.get(accountId);
    if (list) list.push(name);
    else names.set(accountId, [name]);
  }
  return names;
}
