// One project's team for its page. The «ПМ» and «Команда» cards and the
// «Работа команды» region read the same session, so what a control changes in
// the region shows in the cards too. With a core the session follows the
// project's task journal through the source's link.
//
// The session outlives the page. The page is keyed by project and «Новый
// проект» takes its place, so a project switch or a cancelled wizard mounts
// it again; it finds the session it left for as long as the source returns
// the same team. The demo source does for the app's lifetime.
import {
  createEffect,
  createMemo,
  createRoot,
  createSignal,
  refresh,
  runWithOwner,
  useContext,
  type Accessor,
} from "solid-js";
import { ProjectsSourceContext } from "../data/projects-source";
import { createTeamSession, type TeamSession } from "./session";
import type { RoleTask } from "../core/CoreRoster";
import {
  TeamSourceContext,
  isClosed,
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
  return next.session;
}

export function createProjectTeam(projectId: Accessor<string>): ProjectTeam {
  const source = useContext(TeamSourceContext);
  // With a core only its task journal is a team (S3-T6): the demo's teams
  // never show, and a source without a link has none. «Агенты» lists the
  // core's roles either way.
  if (useContext(ProjectsSourceContext).core && !source.link)
    return {
      session: () => null,
      retry: () => undefined,
      settled: () => null,
    };
  const loaded = createMemo(() => source.getTeam(projectId()));
  const session = createMemo(() => {
    const team = loaded();
    // A live team with no tasks yet still has its board and its empty text.
    if (
      !team ||
      (!team.live && team.agents.length === 0 && team.tasks.length === 0)
    )
      return null;
    return keptSession(source, projectId(), team);
  });
  const [settled, setSettled] = createSignal<TeamSession | null>(null);
  createEffect(session, (value) => {
    setSettled(() => value);
  });
  return {
    session,
    retry: () => {
      refresh(loaded).catch(() => undefined);
    },
    settled,
  };
}

/**
 * The open task a role holds, for its line in the core's «Агенты»: the one
 * it works on, or the newest of those it leads, with the count of the rest.
 */
export function roleTask(
  session: TeamSession | null,
  roleId: string,
): RoleTask | null {
  if (!session || !roleId) return null;
  const held = session.team.tasks.filter(
    (task) => task.holder === roleId && !isClosed(task),
  );
  const first = held.find((task) => task.holderEnded) ?? held[0];
  if (!first) return null;
  return {
    key: first.id,
    title: first.title,
    ended: first.holderEnded ?? null,
    more: held.length - 1,
  };
}
