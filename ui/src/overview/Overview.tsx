// The project's «Обзор» tab: every block on one screen of a desktop window,
// none growing with the number of tasks, agents, accounts or worktrees. On a
// phone the blocks stack in reading order: PM, «Ждёт вас», CI first.
import {
  Errored,
  For,
  Loading,
  Show,
  createMemo,
  createSignal,
  onSettled,
  refresh,
  useContext,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import type { Project } from "../data/projects-source";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import type { ProjectTeam } from "../team/project-team";
import type { TeamSession } from "../team/session";
import { CiCard, headlineRun } from "./CiCard";
import { DeployRow } from "./DeployRow";
import type { BlockId } from "./blocks";
import { placeBlocks, projectLayout, setBlockHidden } from "./layout";
import { LimitsCard } from "./LimitsCard";
import type { OverviewLinks } from "./links";
import { LoadCard } from "./LoadCard";
import { ModelsCard } from "./ModelsCard";
import {
  OverviewSourceContext,
  type DeployTarget,
  type ProjectCi,
  type ProjectOverview,
} from "./overview-source";
import { Card } from "./parts";
import { PmCard } from "./PmCard";
import { SpendCard } from "./SpendCard";
import { limitAccounts } from "./team-view";
import { WaitingCard } from "./WaitingCard";
import { WorktreeCard } from "./WorktreeCard";
import "./overview.css";

const text = strings.overview;

/**
 * A block that reads the team: while the team loads or after it failed the
 * block keeps its place and title and says so; then `children` draws it, with
 * null for a project without a team.
 */
function TeamBlock(props: {
  team: ProjectTeam;
  area: string;
  title: string;
  qualifier?: string;
  children: (session: TeamSession | null) => JSX.Element;
}) {
  const shell = (body: JSX.Element) => (
    <Card area={props.area} title={props.title} qualifier={props.qualifier}>
      {body}
    </Card>
  );
  return (
    <Errored
      fallback={(_error, reset) =>
        shell(
          <p class="ov-empty" role="alert">
            {strings.team.cards.failed}{" "}
            <button
              type="button"
              class="ov-button quiet"
              onClick={() => {
                props.team.retry();
                reset();
              }}
            >
              {text.retry}
            </button>
          </p>,
        )
      }
    >
      <Loading
        fallback={shell(
          <p class="muted" role="status">
            {strings.team.cards.loading}
          </p>,
        )}
      >
        {props.children(props.team.session())}
      </Loading>
    </Errored>
  );
}

function Deploy(props: {
  projectId: string;
  target: DeployTarget;
  links: OverviewLinks;
}) {
  const notice = useNotice();
  const [expanded, setExpanded] = createSignal(false);
  const hide = () => {
    setBlockHidden(props.projectId, "deploy", true);
    setExpanded(false);
    notice.say(text.deploy.hidden);
    // The block and its button go away; focus returns to the «Обзор» tab.
    onSettled(() => props.links.focusTab("overview"));
  };
  return (
    <DeployRow
      target={props.target}
      expanded={expanded()}
      onToggle={() => setExpanded((open) => !open)}
      onHide={hide}
    />
  );
}

/**
 * The blocks that read a team; single-agent mode has none (adapters.md 9).
 * As v3-single (ADE-73), its agent's card and «Ждёт вас» stand above the
 * grid, «Лимиты агента» takes the limits' place, and there is no «Модели».
 */
const teamBlocks: readonly BlockId[] = ["pm", "waiting", "limits", "models"];

function Blocks(props: {
  project: Project;
  overview: ProjectOverview;
  team: ProjectTeam;
  links: OverviewLinks;
  ci?: ProjectCi;
  open: boolean;
  teamless?: boolean;
  /** Single-agent mode: «Лимиты агента», drawn where a team's limits are. */
  agentLimits?: JSX.Element;
}) {
  const latest = () =>
    headlineRun(
      props.ci?.runs ?? props.overview.runs,
      props.project.default_branch,
    );
  const branchRuns = () =>
    props.ci?.runs.filter((run) => run.branch !== latest()?.branch);

  /** Each block's content, by its id in the registry (blocks.ts). */
  const render: Record<BlockId, () => JSX.Element> = {
    pm: () => (
      <TeamBlock
        team={props.team}
        area="pm"
        title={text.pm.title}
        qualifier={text.pm.qualifier}
      >
        {(session) => (
          <PmCard
            session={session}
            teamHref={props.links.tabHref("agents")}
            onTeam={() => props.links.onTab("agents")}
            onDialog={(loaded) => props.links.onDialog(loaded.team)}
          />
        )}
      </TeamBlock>
    ),
    waiting: () => (
      <TeamBlock team={props.team} area="waiting" title={text.waiting.title}>
        {(session) => (
          <WaitingCard
            session={session}
            allHref={props.links.tabHref("tasks")}
            onAll={() => props.links.onTab("tasks")}
            onOpen={props.links.onTask}
          />
        )}
      </TeamBlock>
    ),
    ci: () => (
      <CiCard
        run={latest()}
        live={props.overview.live}
        branchRuns={branchRuns()}
        state={props.ci?.state}
        ciHref={props.links.tabHref("ci")}
        onOpen={() => props.links.onTab("ci")}
      />
    ),
    limits: () => (
      <Show
        when={props.teamless}
        fallback={
          <TeamBlock team={props.team} area="limits" title={text.limits.title}>
            {(session) => (
              <LimitsCard
                accounts={session ? limitAccounts(session.team) : []}
              />
            )}
          </TeamBlock>
        }
      >
        {props.agentLimits}
      </Show>
    ),
    worktree: () => (
      <WorktreeCard
        project={props.project}
        statuses={props.overview.worktreeStatus}
        worktreeHref={props.links.tabHref("worktree")}
        onOpen={() => props.links.onTab("worktree")}
      />
    ),
    load: () => (
      <LoadCard
        projectId={props.project.id}
        load={props.overview.load}
        open={props.open}
      />
    ),
    deploy: () => (
      <Show when={props.overview.deploy} keyed>
        {(target) => (
          <Deploy
            projectId={props.project.id}
            target={target}
            links={props.links}
          />
        )}
      </Show>
    ),
    models: () => <ModelsCard models={props.overview.models} />,
    spend: () => <SpendCard spend={props.overview.spend} />,
  };

  // A block with nothing to show (no deploy set up, no team) takes no place.
  const shown = (id: BlockId) =>
    (id !== "deploy" || props.overview.deploy !== null) &&
    !(
      props.teamless &&
      teamBlocks.includes(id) &&
      !(id === "limits" && props.agentLimits)
    );
  const placed = createMemo(() =>
    placeBlocks(projectLayout(props.project.id), shown),
  );
  const area = (id: BlockId, axis: "column" | "row") => {
    const block = placed().blocks.find((item) => item.id === id);
    if (!block) return "auto";
    const [start, span] =
      axis === "column"
        ? [block.column, block.columns]
        : [block.row, block.rows];
    return `${String(start + 1)} / span ${String(span)}`;
  };

  return (
    <div class="ov-grid" style={{ "--ov-rows": placed().rows.join(" ") }}>
      {/* Keyed by id, so a block keeps its state when the layout moves it. */}
      <For each={placed().blocks.map((block) => block.id)}>
        {(id) => (
          <div
            class="ov-cell"
            data-block={props.teamless && id === "limits" ? "agent-limits" : id}
            style={{
              "--ov-column": area(id, "column"),
              "--ov-row": area(id, "row"),
            }}
          >
            {render[id]()}
          </div>
        )}
      </For>
    </div>
  );
}

export function Overview(props: {
  project: Project;
  team: ProjectTeam;
  links: OverviewLinks;
  ci?: ProjectCi;
  open: boolean;
  /**
   * Single-agent mode: no team blocks; `agent` draws the agent's part and
   * places the blocks it is given in it, under the agent's card.
   */
  single?: boolean;
  agent?: (blocks: JSX.Element) => JSX.Element;
  agentLimits?: JSX.Element;
}) {
  const source = useContext(OverviewSourceContext);
  const overview = createMemo(() => source.getOverview(props.project.id));
  const blocks = () => (
    <Errored
      fallback={(_error, reset) => (
        <div class="ov-error" role="alert">
          <p>{text.loadFailed}</p>
          <button
            type="button"
            onClick={() => {
              refresh(overview).catch(() => undefined);
              reset();
            }}
          >
            {text.retry}
          </button>
        </div>
      )}
    >
      <Loading
        fallback={
          <p class="muted" role="status">
            {text.loading}
          </p>
        }
      >
        <Blocks
          project={props.project}
          overview={overview()}
          ci={props.ci}
          team={props.team}
          links={props.links}
          open={props.open}
          teamless={props.single}
          agentLimits={props.agentLimits}
        />
      </Loading>
    </Errored>
  );
  return (
    <section class="ov" aria-label={text.label}>
      <Show when={props.agent} fallback={blocks()}>
        {(agent) => agent()(blocks())}
      </Show>
    </section>
  );
}
