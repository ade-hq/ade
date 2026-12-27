// What the core binds to «Запустить» of the projects whose header is not on screen, for the
// palette's rows (review B22).
import { createEffect, createSignal, untrack } from "solid-js";
import type { ProjectRunItem } from "../../actions/context";
import type { CoreClient } from "../../ipc/client";

type Shown = ProjectRunItem | "reading" | "unknown";

/**
 * Read once per opening of the palette, and again when the core told of a change or the connection
 * is another one: what was read stays on the row until the new answer.
 */
export function createRunReads(client: () => CoreClient | undefined) {
  const [runs, setRuns] = createSignal<ReadonlyMap<string, Shown>>(new Map());
  const reading = new Set<string>();
  /** Projects whose row is older than what the core told since. */
  const outdated = new Set<string>();
  // The rows look at the map again, and the one on screen asks.
  const lookAgain = () => setRuns((all) => new Map(all));

  const read = (projectId: string) => {
    const asked = client();
    if (!asked || reading.has(projectId)) return;
    const row = untrack(runs).has(projectId);
    if (row && !outdated.has(projectId)) return;
    outdated.delete(projectId);
    reading.add(projectId);
    const known = (value: ProjectRunItem | "unknown") => {
      reading.delete(projectId);
      setRuns((all) => new Map(all).set(projectId, value));
    };
    if (!row) setRuns((all) => new Map(all).set(projectId, "reading"));
    asked.request("project.run.show", { project_id: projectId }).then(
      (shown) =>
        known({
          label: shown.binding?.label ?? null,
          revision: shown.binding?.revision ?? null,
          live: shown.run?.state === "active",
          runId: shown.run?.state === "active" ? shown.run.id : null,
          confirmed: shown.binding?.confirmed === true,
          busy: false,
        }),
      () => known("unknown"),
    );
  };

  createEffect(client, (connected) => {
    if (!connected) return;
    const changed = (projectId: string | null | undefined) => {
      if (!projectId) return;
      if (!reading.has(projectId) && !untrack(runs).has(projectId)) return;
      outdated.add(projectId);
      lookAgain();
    };
    for (const projectId of untrack(runs).keys()) outdated.add(projectId);
    if (outdated.size) lookAgain();
    return connected.onEvent((event) => {
      if (!("ev" in event)) return;
      if (event.name === "project.updated") changed(event.data?.project.id);
      else if (
        event.name === "terminal.updated" ||
        event.name === "terminal.added"
      )
        changed(event.data?.terminal.project_id);
    });
  });

  return {
    of(projectId: string): Shown {
      const known = runs().get(projectId);
      if (known === undefined || outdated.has(projectId))
        queueMicrotask(() => read(projectId));
      return known ?? "reading";
    },
    /** A new opening of the palette reads anew. */
    forget() {
      outdated.clear();
      for (const projectId of reading) outdated.add(projectId);
      setRuns(new Map());
    },
  };
}
