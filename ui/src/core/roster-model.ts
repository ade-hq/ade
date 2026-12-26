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

const ownServerPrefix = "ade-local/";

export const isOwnServerModel = (model: string | null | undefined) =>
  model?.startsWith(ownServerPrefix) ?? false;

/** A person's own server's model goes by its own name; the provider before it is ade's. */
export const plainModel = (model: string | null | undefined) =>
  model?.startsWith(ownServerPrefix)
    ? model.slice(ownServerPrefix.length)
    : (model ?? undefined);

/** A role that waits for its first start on such a server has its model there alone. */
export const roleModel = (
  role:
    | {
        model?: string | null;
        local?: Common_AdapterRole["local"];
      }
    | null
    | undefined,
) => role?.local?.model ?? plainModel(role?.model);

export function rosterModel(
  roleInfo: Pick<Common_AdapterRole, "client" | "model" | "local">,
) {
  const own = roleModel(roleInfo);
  // The team's table has no OpenCode.
  if (roleInfo.client === "open_code2") {
    const client = strings.accounts.clients.open_code2;
    // ADE-817: it has no default to speak of, so without a model the client stands alone.
    return own ? strings.team.clientModel(client, own) : client;
  }
  return clientModel({
    client: teamClient[roleInfo.client],
    model: roleInfo.model ?? role.default,
  });
}
