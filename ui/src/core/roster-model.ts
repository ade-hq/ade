// A role's client and model in one name, the same in every list and line that says them.
import type { Common_AdapterRole } from "../ipc/wire.generated";
import { strings } from "../strings";
import { clientModel } from "../team/session";

const role = strings.terminal.role;

/** The roster's short client names, as the team's table has them. */
const teamClient = {
  claude_code: "claude",
  codex: "codex",
  qwen_code: "qwen",
  antigravity: "antigravity",
} as const;

export function rosterModel(
  roleInfo: Pick<Common_AdapterRole, "client" | "model">,
) {
  // The team's table has no OpenCode.
  if (roleInfo.client === "open_code2") {
    const client = strings.accounts.clients.open_code2;
    // ADE-817: it has no default to speak of, so without a model the client stands alone.
    return roleInfo.model
      ? strings.team.clientModel(client, roleInfo.model)
      : client;
  }
  return clientModel({
    client: teamClient[roleInfo.client],
    model: roleInfo.model ?? role.default,
  });
}
