// The palette's tasks, mail and agents from the core (ADE-281 card B):
// `search.query` across projects, docs/contracts/search.md. The query goes 120 ms after the
// last keystroke; only the latest query's answer is kept, so a slow answer to
// an older query never replaces a newer one.
import { createSignal } from "solid-js";
import type { Found, FoundItem, FoundStatus } from "../../actions/context";
import { CoreNotReady } from "../../data/core-source";
import type { CoreActions } from "../../data/projects-source";
import { CoreError } from "../../ipc/client";
import type { Search_hit } from "../../ipc/wire.generated";
import { fold } from "./results";

export const searchDelay = 120;
/** A query must have this many characters before the core is asked. */
export const searchFrom = 2;
/** Hits per kind: a group shows five and «Ещё» opens the rest. */
export const searchLimit = 20;

function itemOf(hit: Search_hit): FoundItem | null {
  if (hit.kind === "project") return null;
  return {
    kind: hit.kind,
    projectId: hit.project_id,
    id: hit.id,
    title: hit.title,
    detail: hit.detail,
    state: hit.state,
    taskId: hit.task_id,
    taskKey: hit.kind === "task" ? hit.detail : hit.task_key,
    roleId: hit.role_id,
  };
}

/** Why the core gave no answer; a core older than the read does not know it. */
function failure(error: unknown): FoundStatus {
  if (error instanceof CoreError)
    return error.code === "unknown_op" ? "unsupported" : "failed";
  return error instanceof CoreNotReady ? "offline" : "failed";
}

export function createRemoteSearch(
  core: () => Pick<CoreActions, "search"> | undefined,
  timers: {
    set: (run: () => void, ms: number) => number;
    clear: (id: number) => void;
  } = {
    set: (run, ms) => window.setTimeout(run, ms),
    clear: (id) => window.clearTimeout(id),
  },
) {
  const [found, setFound] = createSignal<Found>({
    query: "",
    status: core() ? "idle" : "off",
    items: [],
  });
  let timer: number | undefined;
  let asked = 0;

  const ask = (typed: string) => {
    const query = typed.trim();
    if (timer !== undefined) timers.clear(timer);
    timer = undefined;
    const turn = ++asked;
    const actions = core();
    if (!actions) {
      setFound({ query, status: "off", items: [] });
      return;
    }
    if ([...fold(query)].length < searchFrom) {
      setFound({ query, status: "idle", items: [] });
      return;
    }
    setFound({ query, status: "waiting", items: [] });
    timer = timers.set(() => {
      timer = undefined;
      // `search` throws at once without a connection; the promise carries it.
      Promise.resolve()
        .then(() =>
          actions.search({
            text: query,
            kinds: ["role", "task", "mail"],
            limit: searchLimit,
          }),
        )
        .then(
          (result) => {
            if (turn !== asked) return;
            // A core without the tasks feature skips both kinds.
            const skipped = result.skipped.filter(
              (each) => each.kind === "task" || each.kind === "mail",
            );
            const more = result.truncated.some(
              (kind) => kind === "task" || kind === "mail",
            );
            setFound({
              query,
              status: skipped.length === 2 ? "unsupported" : "ready",
              items: result.hits.flatMap((hit) => itemOf(hit) ?? []),
              ...(more ? { more: true as const } : {}),
            });
          },
          (error: unknown) => {
            if (turn !== asked) return;
            setFound({ query, status: failure(error), items: [] });
          },
        );
    }, searchDelay);
  };

  return { found, ask };
}
