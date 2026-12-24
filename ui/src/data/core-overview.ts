import {
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  untrack,
} from "solid-js";
import { createCoreStore } from "../ipc/store";
import type {
  Events_machine_load,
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
import { connectionProblem } from "./projects-source";
import { notConnected } from "./start-reason";

const empty: ProjectOverview = {
  runs: [],
  live: [],
  worktreeStatus: {},
  load: null,
  deploy: null,
};

const CI_REFRESH_MS = 60_000;

function toRun(run: Projects_ci_run): CiRun {
  return {
    workflow: run.workflow,
    manual: run.manual,
    old: run.old,
    headline: run.headline,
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
    stages:
      run.jobs?.map((job) => ({
        name: job.name,
        status: job.status,
        get detail() {
          return job.duration_seconds === null
            ? null
            : strings.overview.ci.duration(job.duration_seconds);
        },
      })) ?? null,
  };
}

export function createCoreOverviewSource(core: CoreSource): OverviewSource {
  const [ci, setCi] = createSignal<ReadonlyMap<string, ProjectCi>>(new Map());
  const nextCiRefresh = new Map<string, number>();
  let ciClient: ReturnType<CoreSource["currentClient"]>;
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
      // The last reading stands while the next connection asks for its first.
      return createMemo<Events_machine_load | undefined>((last) => {
        if (machine.status() === "live") return machine.machineLoad();
        return watchers() > 0 && core.currentClient() ? last : undefined;
      });
    },
    watchCi(projectId) {
      const [failed, setFailed] = createSignal(false);
      let stop: (() => void) | undefined;
      onCleanup(() => stop?.());
      createEffect(
        () => ({ id: projectId(), client: core.currentClient() }),
        ({ id, client }) => {
          stop?.();
          setFailed(false);
          if (ciClient !== client) {
            nextCiRefresh.clear();
            ciClient = client;
          }
          if (id === null || !client) return;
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
              if (!active) return;
              nextCiRefresh.set(project, performance.now() + CI_REFRESH_MS);
              setFailed(false);
              if (
                result.state !== "loading" &&
                before === core.projectCiUpdates().get(project)
              ) {
                remember(project, result);
              }
            } catch (error) {
              if (!active || notConnected(error)) return;
              nextCiRefresh.delete(project);
              setFailed(true);
            }
            timer = setTimeout(() => void refresh(project), CI_REFRESH_MS);
          }
          const delay = (nextCiRefresh.get(id) ?? 0) - performance.now();
          if (delay > 0 && untrack(ci).has(id)) {
            timer = setTimeout(() => void refresh(id), delay);
          } else {
            void refresh(id);
          }
        },
      );
      return () => {
        const id = projectId();
        return (
          (id === null ? undefined : ci().get(id)) ?? {
            state:
              failed() || connectionProblem(core.core.connection())
                ? "unavailable"
                : "loading",
            runs: [],
          }
        );
      };
    },
  };
}
