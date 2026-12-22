// Integration point for generated task.diff and mail.send.expected_task.
import { prepareOperation, type CoreClient } from "../ipc/client";
import type { ChangesClient } from "./task-changes";

export function changesClient(client: CoreClient): ChangesClient {
  const { features, grants, principal } = client.welcome;
  return {
    supported: features.includes("tasks") && features.includes("task_diff"),
    allowed(project, operation) {
      return (
        (principal.kind === "owner" || principal.kind === "phone") &&
        grants.some(
          ({ scope, ops }) =>
            (scope.kind === "all" ||
              (scope.kind === "project" && scope.project_id === project)) &&
            (ops.includes("*") || ops.includes(operation)),
        )
      );
    },
    list: (args) => client.request("task.list", args),
    get: (id) => client.request("task.get", { task: { task_id: id } }),
    check: (project_id, id) =>
      client.request("merge.check", { project_id, task_ids: [id] }),
    diff: (args) => client.request("task.diff", args),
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
  invalidate: (reason: "stale" | "offline") => void,
) {
  const close = client.onClose(() => invalidate("offline"));
  const stop = client.onEvent((event) => {
    if (!task()) return;
    if (
      event.name === "events.lagged" ||
      (event.name === "task.updated" &&
        event.data.task.project_id === project &&
        event.data.task.id === task())
    )
      invalidate("stale");
  });
  return () => {
    stop();
    close();
  };
}
