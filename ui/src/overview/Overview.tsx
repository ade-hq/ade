// The project's «Обзор» tab: a compact grid when closed, with room for
// opened cards to grow. On a phone the blocks stack in reading order.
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
import { pendingApprovals } from "../core/approvals";
import { keptNotes, useControlActions } from "../core/ApprovalRows";
import type { CoreProjectRoster } from "../core/CoreRoster";
import type { ProjectTerminalActions } from "../core/ProjectTerminals";
import { ProjectsSourceContext, type Project } from "../data/projects-source";
import { describeError } from "../core/errors";
import type { Common_Terminal } from "../ipc/wire.generated";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import type { ProjectTeam } from "../team/project-team";
import type { TeamSession } from "../team/session";
import { TeamRow } from "../team/TeamCards";
import { CiCard, headlineRun } from "./CiCard";
import { DeployRow } from "./DeployRow";
import { blockSpec, gridColumns, type BlockId } from "./blocks";
import { saveDeployPreference } from "./deploy-preference";
import {
  besideLimits,
  placeBlocks,
  projectLayout,
  type ModelsPlacement,
  type PlacedBlock,
} from "./layout";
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
import { CorePmCard, PmCard } from "./PmCard";
import { SpendCard } from "./SpendCard";
import { StrictnessCard, createStrictness } from "./StrictnessCard";
import { WaitingCard } from "./WaitingCard";
import { WorktreeCard } from "./WorktreeCard";
import "./overview.css";

const text = strings.overview;

interface CoreOverviewTeam {
  roster: CoreProjectRoster;
  addPm?: () => void;
  controls: ProjectTerminalActions;
  openTerminal(id: string, view: "terminal" | "dialogue"): void;
  openLetters(terminal: Common_Terminal): void;
}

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
  const core = useContext(ProjectsSourceContext).core;
  const hide = async () => {
    try {
      await saveDeployPreference(core, props.projectId, false);
    } catch (error) {
      notice.say(describeError(error).text);
      return;
    }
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
      onHide={() => void hide()}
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
  coreTeam?: CoreOverviewTeam;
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

  const strictness = createStrictness(
    () => props.project.id,
    () => props.open,
  );
  const [modelsPlacement, setModelsPlacement] = createSignal<{
    projectId: string;
    place: ModelsPlacement;
  }>();

  /** Each block's content, by its id in the registry (blocks.ts). */
  const render: Record<BlockId, () => JSX.Element> = {
    pm: () =>
      props.coreTeam ? (
        <>
          <CorePmCard
            roster={props.coreTeam.roster}
            controls={props.coreTeam.controls}
            onAddPm={props.coreTeam.addPm}
            sandbox={props.project.sandbox}
            onTerminal={props.coreTeam.openTerminal}
            teamHref={props.links.tabHref("agents")}
            onTeam={() => props.links.onTab("agents")}
          />
          <Show when={props.team.settled()?.team.live}>
            <TeamRow
              team={props.team}
              agents={props.coreTeam.roster.count()}
              onOpen={() => props.links.onTab("tasks")}
            />
          </Show>
        </>
      ) : (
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
    waiting: () =>
      props.coreTeam ? (
        <WaitingCard
          projectId={props.project.id}
          session={props.team.settled()}
          active={props.open}
          hasRoster={props.coreTeam.roster.count() > 0}
          terminals={props.coreTeam.roster.terminals()}
          onTerminal={(id) => props.coreTeam?.openTerminal(id, "terminal")}
          onLetters={props.coreTeam.openLetters}
          allHref={props.links.tabHref("tasks")}
          onAll={() => props.links.onTab("tasks")}
          onOpen={props.links.onTask}
        />
      ) : (
        <TeamBlock team={props.team} area="waiting" title={text.waiting.title}>
          {(session) => (
            <WaitingCard
              projectId={props.project.id}
              session={session}
              active={props.open}
              allHref={props.links.tabHref("tasks")}
              onAll={() => props.links.onTab("tasks")}
              onOpen={props.links.onTask}
            />
          )}
        </TeamBlock>
      ),
    strictness: () => (
      <StrictnessCard
        projectId={props.project.id}
        strictness={strictness}
        roles={props.coreTeam?.roster.roles() ?? []}
        terminals={props.coreTeam?.roster.terminals() ?? []}
        alone={Boolean(props.teamless)}
        hasGit={props.project.state !== "not_a_repository"}
        ci={props.ci?.state}
      />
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
          <LimitsCard
            projectId={props.project.id}
            open={props.open}
            terminals={props.coreTeam?.controls.terminals()}
            onModelsPlacement={(projectId, place) =>
              setModelsPlacement({ projectId, place })
            }
          />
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
    models: () => <ModelsCard projectId={props.project.id} open={props.open} />,
    spend: () => <SpendCard projectId={props.project.id} open={props.open} />,
  };

  // A block with nothing to show (no deploy set up, no team, a core without
  // the steps) takes no place.
  const shown = (id: BlockId) =>
    (id !== "deploy" || props.overview.deploy !== null) &&
    (id !== "strictness" || strictness.offered()) &&
    !(
      props.teamless &&
      teamBlocks.includes(id) &&
      !(id === "limits" && props.agentLimits)
    );
  // ADE-167: while approvals wait for the owner (control.md section 10),
  // «Ждёт вас» takes the larger part of its row, in its place; the rows and
  // the order stay the owner's, so the page still fits.
  const control = useControlActions();
  const asking = createMemo(() => {
    const actions = control();
    return (
      (actions !== null &&
        pendingApprovals(actions.approvals(), props.project.id).length > 0) ||
      keptNotes(props.project.id).length > 0
    );
  });
  const placed = createMemo(() => {
    const blocks = placeBlocks(projectLayout(props.project.id), shown);
    const models = modelsPlacement();
    return besideLimits(
      asking() ? favourWaiting(blocks) : blocks,
      models?.projectId === props.project.id ? models.place : "below",
    );
  });
  const placement = (id: BlockId) =>
    placed().blocks.find((item) => item.id === id);
  const area = (id: BlockId, axis: "column" | "row") => {
    const block = placement(id);
    if (!block) return "auto";
    const [start, span] =
      axis === "column"
        ? [block.column, block.columns]
        : [block.row, block.rows];
    return `${String(start + 1)} / span ${String(span)}`;
  };
  // A block that spans rows runs down to the last of them (overview.css).
  const tall = (id: BlockId) => (placement(id)?.rows ?? 1) > 1;
  const packedLimitRow = () => {
    const packed = placed().spendColumn;
    const limits = placement("limits");
    return packed && limits
      ? `${String(limits.row + 1)} / span ${String(packed.limitRows)}`
      : undefined;
  };

  return (
    <div
      class="ov-grid"
      data-limit-strip-tracks={placed().sharedLimitRows ? "" : undefined}
      data-pack-spend={placed().spendColumn ? "" : undefined}
      data-spend-default-split={
        placement("ci")?.columns === blockSpec("ci").span.columns
          ? ""
          : undefined
      }
      style={{
        "--ov-rows": placed().rows.join(" "),
        "--ov-shared-limit-rows": placed().sharedLimitRows?.join(" "),
        "--ov-packed-rows": placed().spendColumn?.rows.join(" "),
        "--ov-packed-limit-row": packedLimitRow(),
        "--ov-packed-spend-span": placed().spendColumn?.columns,
      }}
    >
      {/* Keyed by id, so a block keeps its state when the layout moves it. */}
      <For each={placed().blocks.map((block) => block.id)}>
        {(id) => (
          <div
            class="ov-cell"
            data-block={props.teamless && id === "limits" ? "agent-limits" : id}
            data-tall={tall(id) ? "" : undefined}
            data-fill-track={placement(id)?.fillTrack ? "" : undefined}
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

/**
 * «Ждёт вас» takes the larger part of the row it shares with one block, and
 * that block its smallest size.
 */
function favourWaiting(placed: { blocks: PlacedBlock[]; rows: string[] }) {
  const waiting = placed.blocks.find((block) => block.id === "waiting");
  if (!waiting || waiting.rows !== 1) return placed;
  const row = placed.blocks.filter(
    (block) => block.row <= waiting.row && block.row + block.rows > waiting.row,
  );
  const other = row.find((block) => block !== waiting);
  if (row.length !== 2 || !other || other.rows !== 1) return placed;
  const least = blockSpec(other.id).minSpan.columns;
  if (other.columns + waiting.columns !== gridColumns || least >= other.columns)
    return placed;
  const widened = gridColumns - least;
  const waitingFirst = waiting.column < other.column;
  return {
    ...placed,
    blocks: placed.blocks.map((block) =>
      block === waiting
        ? { ...block, columns: widened, column: waitingFirst ? 0 : least }
        : block === other
          ? { ...block, columns: least, column: waitingFirst ? widened : 0 }
          : block,
    ),
  };
}

export function Overview(props: {
  project: Project;
  team: ProjectTeam;
  links: OverviewLinks;
  coreTeam?: CoreOverviewTeam;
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
          coreTeam={props.coreTeam}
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
