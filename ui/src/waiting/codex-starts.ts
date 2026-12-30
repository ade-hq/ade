import { createEffect, createSignal, type Accessor } from "solid-js";
import type { CoreClient } from "../ipc/client";
import type { Result } from "../ipc/wire";
import { createQueue, createReader, type Reader } from "./reader";

const feature = "codex_task_starts";
const refreshInterval = 5_000;

type HeldStart = Result<"agent.codex_task_starts">["starts"][number];
export type CodexStart = HeldStart & { id: string };

/** One owner list supplies the counter, its rows, and the setup tab. */
export function readCodexStarts(connection: Accessor<CoreClient | undefined>) {
  const [reader, setReader] = createSignal<Reader<CodexStart>>();
  const queue = createQueue();
  createEffect(connection, (client) => {
    if (!client?.welcome.features.includes(feature)) {
      setReader(undefined);
      return;
    }
    const list = createReader(queue, async () => {
      const { starts } = await client.request(
        "agent.codex_task_starts",
        {},
        undefined,
        { background: true },
      );
      return starts.map((start) => ({ ...start, id: start.start_id }));
    });
    setReader(list);
    const refreshWhileVisible = () => {
      if (!document.hidden) void list.refresh();
    };
    // This list can change without admitting an operation or creating a role.
    void list.refresh();
    const timer = setInterval(refreshWhileVisible, refreshInterval);
    document.addEventListener("visibilitychange", refreshWhileVisible);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", refreshWhileVisible);
      list.close();
    };
  });
  return {
    read: () => reader()?.read(),
    refresh: () => reader()?.refresh(),
  };
}
