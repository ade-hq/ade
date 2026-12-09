import { createEffect, createSignal, onCleanup, type Accessor } from "solid-js";
import { createCoreStore } from "../ipc/store";
import type { Projects_ci_run } from "../ipc/wire.generated";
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

function watchCi(core: CoreSource, projectId: Accessor<string | null>) {
  const [ci, setCi] = createSignal<ProjectCi>({ state: "loading", runs: [] });
  let stop: (() => void) | undefined;
  onCleanup(() => stop?.());
  createEffect(
    () => ({ id: projectId(), connection: core.core.connection().state }),
    ({ id, connection }) => {
      stop?.();
      if (id === null) return;
      const projectId = id;
      setCi({
        state: connection === "failed" ? "unavailable" : "loading",
        runs: [],
      });
      if (connection !== "live") return;
      let active = true;
      let timer: ReturnType<typeof setTimeout>;
      stop = () => {
        active = false;
        clearTimeout(timer);
      };
      async function poll() {
        const result = await core
          .projectCi(projectId)
          .catch(() => ({ state: "unavailable" }) as const);
        if (!active) return;
        setCi({
          state: result.state,
          runs: result.state === "ready" ? result.runs.map(toRun) : [],
        });
        timer = setTimeout(
          () => void poll(),
          result.state === "loading" ? 5_000 : 60_000,
        );
      }
      void poll();
    },
  );
  return ci;
}

export function createCoreOverviewSource(core: CoreSource): OverviewSource {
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
    watchCi: (projectId) => watchCi(core, projectId),
  };
}
