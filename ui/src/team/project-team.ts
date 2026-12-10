// One project's team for its page. The «ПМ» and «Команда» cards and the
// «Работа команды» region read the same session, so what a control changes in
// the region shows in the cards too.
//
// The session outlives the page. The page is keyed by project and «Новый
// проект» takes its place, so a project switch or a cancelled wizard mounts
// it again; it finds the session it left for as long as the source returns
// the same team. The demo source does for the app's lifetime.
import {
  createMemo,
  createRoot,
  refresh,
  runWithOwner,
  useContext,
  type Accessor,
} from "solid-js";
import { ProjectsSourceContext } from "../data/projects-source";
import { createTeamSession, type TeamSession } from "./session";
import { TeamSourceContext, type Team, type TeamSource } from "./team-source";

export interface ProjectTeam {
  /** The team on screen, null when the project has none; pending while it loads. */
  session: Accessor<TeamSession | null>;
  /** Ask the source again after a failed load. */
  retry: () => void;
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
      session: createTeamSession(team),
      dispose,
    })),
  );
  byProject.set(projectId, next);
  return next.session;
}

export function createProjectTeam(projectId: Accessor<string>): ProjectTeam {
  const source = useContext(TeamSourceContext);
  // With a core there is no team source yet (S3): the demo's teams never show,
  // and nothing waits on them. «Агенты» lists the core's roles instead.
  if (useContext(ProjectsSourceContext).core)
    return { session: () => null, retry: () => undefined };
  const loaded = createMemo(() => source.getTeam(projectId()));
  const session = createMemo(() => {
    const team = loaded();
    if (!team || (team.agents.length === 0 && team.tasks.length === 0))
      return null;
    return keptSession(source, projectId(), team);
  });
  return {
    session,
    retry: () => {
      refresh(loaded).catch(() => undefined);
    },
  };
}
