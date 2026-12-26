// One project's team for its page. The «ПМ» and «Команда» cards and the
// «Работа команды» region read the same session, so what a control changes in
// the region shows in the cards too. With a core the session follows the
// project's task journal through the source's link.
//
// The session outlives the page. The page is keyed by project and «Новый
// проект» takes its place, so a project switch or a cancelled wizard mounts
// it again; it finds the session it left for as long as the source returns
// the same team. The demo source does for the app's lifetime.
//
// ADE-182: the global «Агенты» reads the team of every project. A live
// session it starts for a project no page has opened ends when that page
// goes, so the project's task feed stops; a session made before stays.
import {
  createEffect,
  createMemo,
  createRoot,
  createSignal,
  onCleanup,
  refresh,
  runWithOwner,
  useContext,
  type Accessor,
} from "solid-js";
import { ProjectsSourceContext } from "../data/projects-source";
import { createTeamSession, type TeamSession } from "./session";
import { stoppedOf } from "./stop";
import type { RoleTask } from "../core/CoreRoster";
import {
  TeamSourceContext,
  holds,
  type Team,
  type TeamSource,
} from "./team-source";

export interface ProjectTeam {
  /** The team on screen, null when the project has none; pending while it loads. */
  session: Accessor<TeamSession | null>;
  /** Ask the source again after a failed load. */
  retry: () => void;
  /**
   * The session once loaded, null before: for a view outside the team's
   * loading boundary, such as the core's roster.
   */
  settled: Accessor<TeamSession | null>;
  /** The last load was refused, for the same views. */
  failed: Accessor<boolean>;
}

interface Kept {
  team: Team;
  session: TeamSession;
  dispose: () => void;
}

/** Per source and project: the last team loaded and its session. */
const kept = new WeakMap<TeamSource, Map<string, Kept>>();

function keptSession(
  source: TeamSource,
  projectId: string,
  team: Team,
  /** Told of a session made here rather than found. */
  made?: (entry: Kept) => void,
): TeamSession {
  let byProject = kept.get(source);
  if (!byProject) {
    byProject = new Map();
    kept.set(source, byProject);
  }
  const last = byProject.get(projectId);
  if (last?.team === team) return last.session;
  // A new team replaces the session and ends its pending restarts.
  last?.dispose();
  // In a root of its own: the page's unmount does not end it.
  const next = runWithOwner(null, () =>
    createRoot((dispose) => ({
      team,
      session: createTeamSession(
        team,
        team.live ? (source.link?.(projectId) ?? null) : null,
      ),
      dispose,
    })),
  );
  byProject.set(projectId, next);
  made?.(next);
  return next.session;
}

/** Ends a kept session, unless another has taken its place. */
function release(source: TeamSource, projectId: string, entry: Kept) {
  const byProject = kept.get(source);
  if (byProject?.get(projectId) !== entry) return;
  byProject.delete(projectId);
  entry.dispose();
}

export function createProjectTeam(
  projectId: Accessor<string>,
  /**
   * End with the caller the live sessions this call started (the global
   * «Агенты»); the project's page keeps its session.
   */
  transient = false,
): ProjectTeam {
  const source = useContext(TeamSourceContext);
  // With a core only its task journal is a team (S3-T6): the demo's teams
  // never show, and a source without a link has none. «Агенты» lists the
  // core's roles either way.
  if (useContext(ProjectsSourceContext).core && !source.link)
    return {
      session: () => null,
      retry: () => undefined,
      settled: () => null,
      failed: () => false,
    };
  const loaded = createMemo(() => source.getTeam(projectId()));
  const started: { projectId: string; entry: Kept }[] = [];
  if (transient)
    onCleanup(() => {
      for (const item of started.splice(0))
        release(source, item.projectId, item.entry);
    });
  const session = createMemo(() => {
    const team = loaded();
    // A live team with no tasks yet still has its board and its empty text.
    if (
      !team ||
      (!team.live && team.agents.length === 0 && team.tasks.length === 0)
    )
      return null;
    const id = projectId();
    return keptSession(
      source,
      id,
      team,
      transient && team.live
        ? (entry) => started.push({ projectId: id, entry })
        : undefined,
    );
  });
  const [settled, setSettled] = createSignal<TeamSession | null>(null);
  const [failed, setFailed] = createSignal(false);
  createEffect(session, {
    effect: (value) => {
      setSettled(() => value);
      setFailed(false);
    },
    error: () => {
      setFailed(true);
    },
  });
  return {
    session,
    retry: () => {
      refresh(loaded).catch(() => undefined);
    },
    settled,
    failed,
  };
}

/**
 * The open task a role holds, for its line in the core's «Агенты»: the one
 * it works on, or the newest of those it leads, with the count of the rest.
 */
export function roleTask(
  session: TeamSession | null,
  roleId: string,
): RoleTask | null | undefined {
  if (!session) return undefined;
  if (!roleId) return null;
  const held = session.team.tasks.filter((task) => holds(roleId, task));
  const first =
    held.find((task) => task.holderEnded) ??
    held.find((task) => task.holderWarning) ??
    held[0];
  if (!first) return null;
  return {
    key: first.id,
    title: first.title,
    ended: stoppedOf(first),
    warning: first.holderWarning ?? null,
    more: held.length - 1,
    // The step is the purpose of whoever holds the task (tasks.md 2.5).
    reviews: held.some((task) => task.step === "review"),
  };
}
