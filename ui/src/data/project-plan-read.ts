import type { Args, Result } from "../ipc/wire";

type Plan = Result<"account.plan.get">;
interface Reader {
  request(
    op: "account.plan.get",
    args: Args<"account.plan.get">,
  ): Promise<Plan>;
}

// The waiting list and the open editor both follow account events. Share only
// an outstanding request on their own connection, never a completed answer.
const pending = new WeakMap<Reader, Map<string, Promise<Plan>>>();

export function readProjectPlan(
  client: Reader,
  projectId: string,
  joined: () => void,
) {
  const projects = pending.get(client) ?? new Map<string, Promise<Plan>>();
  const current = projects.get(projectId);
  if (current) {
    // This read may predate the event that brought us here. Both callers
    // queue one more pass while busy and can show this answer meanwhile.
    joined();
    return current;
  }
  pending.set(client, projects);
  const request = client
    .request("account.plan.get", { project_id: projectId })
    .finally(() => projects.delete(projectId));
  projects.set(projectId, request);
  return request;
}

// Saving the template can affect every inherited plan on this connection.
export function planSaved(client: Reader) {
  pending.delete(client);
}
