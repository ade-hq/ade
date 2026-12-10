import { createEffect, createSignal, onCleanup, untrack } from "solid-js";
import { createCoreStore } from "../ipc/store";
import type {
  Projects_ci_run,
  Projects_ci_status,
} from "../ipc/wire.generated";
import type {
  CiRun,
  OverviewSource,
  ProjectCi,
  ProjectOverview,
} from "../overview/overview-source";
import { strings } from "../strings";
import type { CoreSource } from "./core-source";

const empty: ProjectOverview = {
  runs: [],
  live: [],
  worktreeStatus: {},
  load: null,
  models: null,
  spend: null,
  deploy: null,
};

function toRun(run: Projects_ci_run): CiRun {
  return {
    workflow: run.workflow,
    run: `#${run.number}`,
    head: run.head_sha.slice(0, 7),
    branch: run.branch,
    status: run.status,
    startedAt: run.started_at,
    get duration() {
      return run.duration_seconds === null
        ? null
        : strings.overview.ci.duration(run.duration_seconds);
    },
    stages: [],
  };
}

export function createCoreOverviewSource(core: CoreSource): OverviewSource {
  const [ci, setCi] = createSignal<ReadonlyMap<string, ProjectCi>>(new Map());
  let applied: ReadonlyMap<string, Projects_ci_status> = new Map();
  function remember(id: string, status: Projects_ci_status) {
    setCi((current) =>
      new Map(current).set(id, {
        state: status.state,
        runs: status.state === "ready" ? status.runs.map(toRun) : [],
      }),
    );
  }
  createEffect(core.projectCiUpdates, (updates) => {
    for (const [id, status] of updates) {
      if (applied.get(id) !== status) remember(id, status);
    }
    applied = updates;
  });
  // Older cores can still serve the project list without the machine topic.
  const machine = createCoreStore({ topics: ["machine"] });
  const [watchers, setWatchers] = createSignal(0);
  createEffect(
    () => (watchers() > 0 ? core.currentClient() : undefined),
    (client) => {
      // The sampler can reset without publishing while no client watches it.
      if (client) void machine.connect(client, { snapshot: true });
      else machine.disconnect();
    },
  );
  onCleanup(machine.disconnect);
  return {
    getOverview: () => Promise.resolve(empty),
    watchMachine(active) {
      let watching = false;
      const update = (next: boolean) => {
        if (next === watching) return;
        watching = next;
        setWatchers((count) => count + (next ? 1 : -1));
      };
      createEffect(active, update);
      onCleanup(() => update(false));
      return () =>
        machine.status() === "live" ? machine.machineLoad() : undefined;
    },
    watchCi(projectId) {
      const [failed, setFailed] = createSignal(false);
      let stop: (() => void) | undefined;
      onCleanup(() => stop?.());
      createEffect(
        () => ({ id: projectId(), connection: core.core.connection().state }),
        ({ id, connection }) => {
          stop?.();
          setFailed(false);
          if (id === null || connection !== "live") return;
          let active = true;
          let timer: ReturnType<typeof setTimeout> | undefined;
          stop = () => {
            active = false;
            clearTimeout(timer);
          };
          async function refresh(project: string) {
            const before = untrack(() => core.projectCiUpdates().get(project));
            try {
              const result = await core.projectCi(project);
              if (
                active &&
                result.state !== "loading" &&
                before === core.projectCiUpdates().get(project)
              ) {
                remember(project, result);
              }
            } catch {
              if (active) setFailed(true);
            }
            if (active) timer = setTimeout(() => void refresh(project), 60_000);
          }
          void refresh(id);
        },
      );
      return () => {
        const id = projectId();
        return (
          (id === null ? undefined : ci().get(id)) ?? {
            state:
              failed() || core.core.connection().state === "failed"
                ? "unavailable"
                : "loading",
            runs: [],
          }
        );
      };
    },
  };
}
