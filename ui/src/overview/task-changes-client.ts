// Integration point for generated task.diff and mail.send.expected_task.
import { prepareOperation, type CoreClient } from "../ipc/client";
import type { Common_task_updated_data } from "../ipc/wire.generated";
import type { ChangesClient, Operation } from "./task-changes";

/** Whether the person at this window or phone may do it in the project. */
export function allows(
  client: CoreClient,
  project: string,
  operation: Operation,
) {
  const { grants, principal } = client.welcome;
  return (
    (principal.kind === "owner" || principal.kind === "phone") &&
    grants.some(
      ({ scope, ops }) =>
        (scope.kind === "all" ||
          (scope.kind === "project" && scope.project_id === project)) &&
        (ops.includes("*") || ops.includes(operation)),
    )
  );
}

export function changesClient(
  client: CoreClient,
  background = false,
  signal?: AbortSignal,
): ChangesClient {
  const { features } = client.welcome;
  const reading = { background, read: true, signal };
  return {
    supported: features.includes("tasks") && features.includes("task_diff"),
    allowed: (project, operation) => allows(client, project, operation),
    list: (args) => client.request("task.list", args, undefined, reading),
    get: (id) =>
      client.request("task.get", { task: { task_id: id } }, undefined, reading),
    check: (project_id, id) =>
      client.request(
        "merge.check",
        { project_id, task_ids: [id] },
        undefined,
        reading,
      ),
    diff: (args) => client.request("task.diff", args, undefined, reading),
    send: ({ expected_task, ...args }) =>
      prepareOperation("mail.send", { ...args, expected_task }).attempt(client),
  };
}

// Listen on the existing project journal subscription. A gap invalidates
// a displayed proof even if the missing task event was never delivered.
export function watchChanges(
  client: CoreClient,
  project: string,
  task: () => string,
  invalidate: (
    reason: "stale" | "offline",
    /** What the core told about the task, when that is the reason. */
    update?: Common_task_updated_data,
  ) => void,
) {
  // Each subscription of the window to the project's tasks brings the same
  // event with the same number. The second must not undo what the first began.
  let last: number | undefined;
  const close = client.onClose(() => invalidate("offline"));
  const stop = client.onEvent((event) => {
    if (!task()) return;
    if (event.name === "events.lagged") invalidate("stale");
    else if (
      event.name === "task.updated" &&
      event.data.task.project_id === project &&
      event.data.task.id === task() &&
      event.ev !== last
    ) {
      last = event.ev;
      invalidate("stale", event.data);
    }
  });
  return () => {
    stop();
    close();
  };
}
