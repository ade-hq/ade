// The overview's «ПМ» and «Команда» cards and its one row for the team's
// work. A project with a team shows its PM and its agents from the session
// the «Задачи» and «Агенты» tabs use, so a stopped agent reads the same in
// every place; a project without one keeps the shell's text.
import { Errored, For, Loading, Show, createUniqueId } from "solid-js";
import type { JSX } from "@solidjs/web";
import { ClientName } from "../clients/ClientMark";
import { modelIdAttributes } from "../clients/model-name";
import { teamClientIcon } from "../clients/marks";
import { strings } from "../strings";
import { TasksIcon } from "./icons";
import { AgentState, agentTone } from "./parts";
import type { ProjectTeam } from "./project-team";
import { clientModel, type TeamSession } from "./session";
import type { AgentState as State, Team } from "./team-source";
import "./team.css";

const page = strings.page;
const text = strings.team;

/** States in the order the «Команда» card counts them. */
const stateOrder: readonly State[] = [
  "working",
  "reviewing",
  "waiting",
  "idle",
  "restarting",
  "stuck",
  "stopped",
  "limit",
  "no_account",
];

function SummaryCard(props: {
  title: string;
  qualifier?: string;
  children: JSX.Element;
}) {
  const titleId = createUniqueId();
  return (
    <section class="card team-summary" aria-labelledby={titleId}>
      <h3 id={titleId}>
        {props.title}
        <Show when={props.qualifier}>
          {(qualifier) => (
            <>
              {" "}
              <span class="qualifier">{qualifier()}</span>
            </>
          )}
        </Show>
      </h3>
      {props.children}
    </section>
  );
}

function Empty(props: { title: string; text: string }) {
  return (
    <>
      <p class="empty-title">{props.title}</p>
      <p class="muted">{props.text}</p>
    </>
  );
}

/** Both cards around the same body: loading, failed, or without a team. */
function BothCards(props: { pm: JSX.Element; team: JSX.Element }) {
  return (
    <>
      <SummaryCard title={page.pm.title} qualifier={page.pm.qualifier}>
        {props.pm}
      </SummaryCard>
      <SummaryCard title={page.team.title}>{props.team}</SummaryCard>
    </>
  );
}

function accountText(account: string | null): string {
  return account === null ? text.noAccount : text.cards.account(account);
}

function PmCard(props: { session: TeamSession }) {
  const pm = () =>
    props.session.team.agents.find((agent) => agent.role === "pm");
  return (
    <SummaryCard title={page.pm.title} qualifier={page.pm.qualifier}>
      <Show
        when={pm()}
        fallback={<Empty title={page.pm.empty} text={page.pm.text} />}
      >
        {(agent) => (
          <>
            <p class="team-summary-value" {...modelIdAttributes(agent().model)}>
              <ClientName client={teamClientIcon[agent().client]}>
                {clientModel(agent())}
              </ClientName>
            </p>
            <p class="team-summary-state">
              <AgentState agent={agent()} />
              <span class="muted">{agent().activity}</span>
            </p>
            <p class="muted" translate="no">
              {accountText(agent().account)}
            </p>
          </>
        )}
      </Show>
    </SummaryCard>
  );
}

function CrewCard(props: { session: TeamSession }) {
  const agents = () => props.session.team.agents;
  const counts = () =>
    stateOrder
      .map((state) => ({
        state,
        count: agents().filter((agent) => agent.state === state).length,
      }))
      .filter((entry) => entry.count > 0);
  return (
    <SummaryCard title={page.team.title}>
      <p class="team-summary-value">{text.roster.count(agents().length)}</p>
      <ul class="team-summary-states" aria-label={text.cards.states}>
        <For each={counts()}>
          {(entry) => (
            <li class="agent-state" data-tone={agentTone[entry.state]}>
              <span class="state-dot" aria-hidden="true" />
              <span>
                {text.cards.stateCount(
                  text.agentState[entry.state],
                  entry.count,
                )}
              </span>
            </li>
          )}
        </For>
      </ul>
    </SummaryCard>
  );
}

export function TeamCards(props: { team: ProjectTeam }) {
  return (
    <Errored
      fallback={
        <BothCards
          pm={<p class="muted">{text.cards.failed}</p>}
          team={<p class="muted">{text.cards.failed}</p>}
        />
      }
    >
      <Loading
        fallback={
          <BothCards
            pm={<p class="muted">{text.cards.loading}</p>}
            team={<p class="muted">{text.cards.loading}</p>}
          />
        }
      >
        <Show
          when={props.team.session()}
          keyed
          fallback={
            <BothCards
              pm={<Empty title={page.pm.empty} text={page.pm.text} />}
              team={<Empty title={page.team.empty} text={page.team.text} />}
            />
          }
        >
          {(session) => (
            <>
              <PmCard session={session} />
              <CrewCard session={session} />
            </>
          )}
        </Show>
      </Loading>
    </Errored>
  );
}

function Row(props: { summary: string; action?: JSX.Element }) {
  const titleId = createUniqueId();
  return (
    <section class="row team-row" aria-labelledby={titleId}>
      <TasksIcon />
      <h3 id={titleId} class="row-title">
        {page.teamWork.title}
      </h3>
      <p class="row-summary">{props.summary}</p>
      {props.action}
    </section>
  );
}

/** What the team row counts: agents, open tasks, tasks waiting for the owner. */
export function teamCounts(team: Team) {
  const open = team.tasks.filter(
    (task) => task.status !== "merged" && task.status !== "closed",
  );
  return {
    // A team from the core has its roles, not `agents` (tasks.md 9.2).
    agents: team.live ? (team.roles ?? 0) : team.agents.length,
    tasks: open.length,
    owner: open.filter((task) => task.status === "owner").length,
  };
}

/**
 * One row on the overview for the team's work: how many agents and open
 * tasks, how many wait for the owner, and a way into «Задачи», whose board
 * shows eight open tasks at most. No task list here, so the overview keeps
 * its height however many tasks there are.
 */
export function TeamRow(props: {
  team: ProjectTeam;
  agents?: number;
  onOpen: () => void;
}) {
  return (
    <Errored fallback={<Row summary={text.cards.failed} />}>
      <Loading fallback={<Row summary={text.cards.loading} />}>
        <Show
          when={props.team.session()}
          keyed
          fallback={<Row summary={page.teamWork.empty} />}
        >
          {(session) => (
            <Row
              summary={(() => {
                const counts = teamCounts(session.team);
                return text.summary.line(
                  text.roster.count(props.agents ?? counts.agents),
                  text.tasks.count(counts.tasks),
                  counts.owner,
                );
              })()}
              action={
                <button
                  type="button"
                  class="quiet"
                  onClick={() => props.onOpen()}
                >
                  {text.summary.open}
                </button>
              }
            />
          )}
        </Show>
      </Loading>
    </Errored>
  );
}
