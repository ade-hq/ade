// «Сейчас в проектах» on «Обзор», under what waits for the owner: one row per
// project with agents, and the others in one line that opens in place. The
// rules are in project-summary.ts. A row leads to the agent that stands, to
// the task in hand, to the project or to its limits.
import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createUniqueId,
  useContext,
} from "solid-js";
import { useCore } from "../core/parts";
import {
  connectionProblem,
  singleAgentMode,
  type CoreActions,
  type Project,
} from "../data/projects-source";
import { quotaRemaining } from "../i18n/quota";
import type { CoreClient } from "../ipc/client";
import type { Common_Terminal } from "../ipc/wire.generated";
import { shownAccounts } from "../overview/limit-rings";
import { ChevronDown } from "../shell/icons";
import { keepRow } from "../shell/list-place";
import { followInApp, sectionUrl } from "../shell/section-list";
import { opensInPlace } from "../shell/Sections";
import { strings } from "../strings";
import { projectHref } from "../team/roster-target";
import { usageHref } from "../usage/address";
import { limitRenewalLine } from "../usage/renewal-copy";
import { readsOnOpen } from "../usage/refresh";
import { windowName, windowView } from "../usage/texts";
import {
  UsageSourceContext,
  type LimitsAccount,
  type LimitsWatch,
} from "../usage/usage-source";
import {
  inOrder,
  limitNow,
  projectAccounts,
  projectNow,
  type ProjectNow,
  type RestState,
  type StandReason,
} from "./project-summary";
import type { WaitingOpeners } from "./WaitingRows";
import { answeredInDialogue, type Waiting } from "./waiting";
import "./project-summary.css";

const text = strings.waiting.now;
const card = strings.shell.card;

/** Whether the line of projects without agents is open; it stays so on Back. */
const withoutAgentsRow = "projects-without-agents";

function standText(why: StandReason): string {
  if (why === "lost") return text.lost;
  if (why === "stopped") return text.stopped;
  return why === "at_limit" ? card.agentState.at_limit : card.waits[why];
}

function restText(state: RestState): string {
  if (state === "first_message") return card.firstMessage;
  if (state === "background_command") return card.background.command;
  if (state === "background_unknown") return card.background.unknown;
  return state === "standalone"
    ? strings.team.global.handStarted.toLocaleLowerCase(strings.locale)
    : card.agentState[state];
}

interface LineText {
  id: "stands" | "works" | "rests";
  terminal: Common_Terminal;
  /** «3 работают»; null for the project's one agent. */
  count: string | null;
  /** Whom the line names; without a name the count is the whole line. */
  agent: string | null;
  said: string | null;
  task: { key: string; title: string } | null;
}

/** The lines of one project, in words. */
function linesOf(now: ProjectNow, single: boolean): LineText[] {
  const { alone, stands, works, rests } = now;
  /** One agent's project names the client, as its card does. */
  const nameOf = ({ agent, hand_session, title }: Common_Terminal) => {
    const client = agent
      ? single && agent.client
      : (hand_session?.client ?? null);
    return client ? strings.accounts.clients[client] : title;
  };
  const line = (
    id: LineText["id"],
    terminal: Common_Terminal,
    count: string,
    rest: Partial<LineText>,
  ): LineText => ({
    id,
    terminal,
    count: alone ? null : count,
    agent: nameOf(terminal),
    said: null,
    task: null,
    ...rest,
  });
  const lines: LineText[] = [];
  if (stands)
    lines.push(
      line("stands", stands.agent.terminal, text.stands(stands.count), {
        said: standText(stands.agent.why),
      }),
    );
  if (works) {
    const { agent, task, count } = works;
    const state = card.agentState[agent.state];
    const unread =
      task?.state === "loading"
        ? text.tasksLoading
        : task?.state === "failed"
          ? text.tasksFailed
          : null;
    lines.push(
      line(
        "works",
        agent.terminal,
        text.works(count),
        task?.state === "held"
          ? { task: task.task }
          : alone
            ? { said: [state, unread].filter(Boolean).join(" · ") }
            : task?.state === "none"
              ? { said: text.noTask }
              : { agent: null, said: unread },
      ),
    );
  }
  if (rests)
    lines.push(
      line(
        "rests",
        rests.agent.terminal,
        text.idle(rests.idle),
        !alone && rests.idle > 0
          ? { agent: null }
          : { count: null, said: restText(rests.agent.state) },
      ),
    );
  return lines;
}

/** Whether the line says more than its count. */
const saysMore = (line: LineText) => line.agent !== null || line.said !== null;

function Line(props: {
  line: LineText;
  projectId: string;
  open: WaitingOpeners;
}) {
  const line = () => props.line;
  const whole = () => {
    const { count, agent, said, task } = line();
    const what = task ? `${task.key} ${task.title}` : said;
    return [count, [agent, what].filter(Boolean).join(": ")]
      .filter(Boolean)
      .join(" · ");
  };
  const action = () =>
    line().task
      ? strings.waiting.openTask
      : answeredInDialogue(line().terminal)
        ? strings.waiting.openDialogue
        : strings.overview.waiting.openTerminal;
  return (
    <button
      type="button"
      class="project-now-line"
      data-line={line().id}
      title={`${whole()}. ${action()}`}
      onClick={(event) => {
        keepRow(event.currentTarget);
        const { task, terminal } = line();
        if (task) props.open.task(props.projectId, task.key);
        else
          props.open.terminal(
            props.projectId,
            terminal.id,
            action() === strings.overview.waiting.openTerminal,
          );
      }}
    >
      <span class="state-dot" aria-hidden="true" />
      <span class="project-now-said" data-task={line().task ? "" : undefined}>
        <span class="project-now-lead">
          <Show when={line().count}>
            {(count) => (
              <span
                class="project-now-count"
                data-beside={saysMore(line()) ? "" : undefined}
              >
                {saysMore(line()) ? `${count()} · ` : count()}
              </span>
            )}
          </Show>
          <Show when={line().agent}>
            {(agent) => (
              <span class="project-now-who">
                <span class="project-now-agent" translate="no">
                  {agent()}
                </span>
                {": "}
              </span>
            )}
          </Show>
        </span>
        <Show
          when={line().task}
          fallback={
            <Show when={line().said}>
              {(said) => <span class="project-now-why">{said()}</span>}
            </Show>
          }
        >
          {(task) => (
            <>
              <span class="project-now-key" translate="no">
                {`${task().key} `}
              </span>
              <span class="project-now-title">{task().title}</span>
            </>
          )}
        </Show>
      </span>
    </button>
  );
}

interface BasisPart {
  kind: "window" | "account" | "others";
  said: string;
}

/**
 * What is left and whether that reading is old, and on a wide card by which
 * window of which account.
 */
function LimitCell(props: {
  project: Project;
  accounts: readonly LimitsAccount[];
  terminals: readonly Common_Terminal[];
  watch: LimitsWatch;
}) {
  const now = createMemo(() =>
    limitNow(props.accounts, {
      projectId: props.project.id,
      terminals: props.terminals,
    }),
  );
  const known = () => {
    const limit = now();
    return limit.state === "known" ? limit : null;
  };
  const account = () => {
    const limit = now();
    return limit.state === "none" || props.watch.problem()
      ? null
      : limit.account;
  };
  const head = () => {
    const limit = now();
    if (props.watch.problem()) return text.unknown;
    if (!props.watch.result()) return text.limitLoading;
    if (limit.state === "none") return text.noAccounts;
    if (limit.state === "unknown")
      return props.watch.reading(limit.account.account_id)
        ? text.limitLoading
        : text.unknown;
    const { reached, used_percent } = limit.window;
    if (reached || used_percent === null) return text.reached;
    const amount = strings.quota.amount(quotaRemaining(used_percent), "short");
    return amount === null ? text.reached : text.left(amount);
  };
  /** Beside the value: a phone shows no more than that of the reading. */
  const stale = () =>
    props.watch.result()?.visible_refresh
      ? limitRenewalLine(account() ?? undefined)
      : account() && known()?.stale
        ? strings.usage.limits.stale
        : null;
  const isSpent = (window: { reached: boolean; used_percent: number | null }) =>
    window.reached || (window.used_percent ?? 0) >= 100;
  /** «5 ч», and of a spent window when it resets. */
  const window = () => {
    const limit = known();
    if (!limit || !account()) return null;
    const name = windowName(limit.window);
    const { end } = windowView(limit.window);
    return isSpent(limit.window) && end
      ? strings.usage.list([name, end])
      : name;
  };
  const others = () => {
    const limit = now();
    if (limit.state === "none" || limit.others === 0) return null;
    const count = text.others(limit.others);
    return limit.state === "known" && limit.unknown > 0
      ? strings.usage.list([count, text.othersUnknown(limit.unknown)])
      : count;
  };
  /**
   * The parts by line. Only the account's name may be cut, so what leaves it
   * no room has a line of its own: when a spent window resets, and how many of
   * the others are unknown.
   */
  const basis = (): BasisPart[][] => {
    const named = account();
    if (!named) return [];
    const limit = known();
    const [first, last] = [window(), others()];
    const label: BasisPart = { kind: "account", said: named.label };
    const before: BasisPart[] = first ? [{ kind: "window", said: first }] : [];
    const after: BasisPart[] = last ? [{ kind: "others", said: last }] : [];
    const rows =
      limit && isSpent(limit.window) ? [before, [label]] : [[...before, label]];
    if (limit?.unknown) rows.push(after);
    else rows.at(-1)?.push(...after);
    return rows;
  };
  const href = () => usageHref("limits", { scope: props.project.id });
  const whole = () =>
    [head(), stale(), ...basis().flatMap((row) => row.map(({ said }) => said))]
      .filter(Boolean)
      .join(" · ");
  return (
    <a
      class="project-now-limit"
      data-line="limit"
      href={href()}
      title={`${whole()}. ${text.openLimits}`}
      onClick={(event) => followInApp(event, href())}
    >
      {/* The links of two projects may say the same: read out, each names its own. */}
      <span class="visually-hidden" translate="no">
        {`${props.project.name}: `}
      </span>
      <span class="project-now-left">
        {head()}
        <Show when={stale()}>
          {(word) => <span class="project-now-stale">{` · ${word()}`}</span>}
        </Show>
      </span>
      <For each={basis()} keyed={false}>
        {(row) => (
          <span class="project-now-basis">
            <For each={row()} keyed={false}>
              {(part, index) => (
                <span
                  class={`project-now-${part().kind}`}
                  translate={part().kind === "account" ? "no" : undefined}
                >
                  {`${index > 0 ? "· " : ""}${part().said} `}
                </span>
              )}
            </For>
          </span>
        )}
      </For>
    </a>
  );
}

function ProjectLink(props: {
  project: Project;
  counts?: string;
  open: WaitingOpeners;
}) {
  return (
    <a
      class="project-now-name"
      data-line="project"
      href={projectHref(props.project.id)}
      title={`${props.project.name}. ${text.openProject}`}
      onClick={(event) => {
        if (!opensInPlace(event)) return;
        event.preventDefault();
        keepRow(event.currentTarget);
        props.open.project(props.project.id);
      }}
    >
      <span class="project-now-project" translate="no">
        {props.project.name}
      </span>
      <Show when={props.counts}>
        {(counts) => <span class="project-now-counts">{counts()}</span>}
      </Show>
    </a>
  );
}

function ProjectRow(props: {
  now: ProjectNow;
  accounts: readonly LimitsAccount[];
  terminals: readonly Common_Terminal[];
  watch: LimitsWatch;
  open: WaitingOpeners;
}) {
  const project = () => props.now.project;
  const lines = createMemo(() =>
    linesOf(props.now, singleAgentMode(project(), true)),
  );
  return (
    <li class="project-now" data-project={project().key}>
      <ProjectLink
        project={project()}
        counts={lines()
          .filter(saysMore)
          .flatMap(({ count }) => count ?? [])
          .join(" · ")}
        open={props.open}
      />
      <div class="project-now-lines">
        <For each={lines()} keyed={(line) => line.id}>
          {(line) => (
            <Line line={line()} projectId={project().id} open={props.open} />
          )}
        </For>
      </div>
      <LimitCell
        project={project()}
        accounts={props.accounts}
        terminals={props.terminals}
        watch={props.watch}
      />
    </li>
  );
}

/** The projects without agents: one line, their names behind it. */
function WithoutAgents(props: {
  projects: readonly Project[];
  waiting: Waiting;
  open: WaitingOpeners;
}) {
  const listId = createUniqueId();
  const open = () => props.waiting.isOpen(withoutAgentsRow);
  return (
    <div class="project-now-without">
      <button
        type="button"
        class="project-now-fold"
        aria-expanded={open() ? "true" : "false"}
        aria-controls={listId}
        onClick={() => props.waiting.setOpen(withoutAgentsRow, !open())}
      >
        {text.withoutAgents(props.projects.length)}
        <span class="chevron" aria-hidden="true">
          <ChevronDown />
        </span>
      </button>
      <ul id={listId} class="project-now-names" hidden={!open()}>
        <For each={props.projects} keyed={(project) => project.id}>
          {(project) => (
            <li data-project={project().key}>
              <ProjectLink project={project()} open={props.open} />
            </li>
          )}
        </For>
      </ul>
    </div>
  );
}

/** A project's accounts in an answer about all of them. */
const accountsOf = (
  all: readonly LimitsAccount[],
  projectId: string,
  terminals: readonly Common_Terminal[],
) => shownAccounts(all, projectAccounts(all, projectId), terminals);

/**
 * The limits of every project from one watch. An answer for one project names
 * all accounts with all their projects, and opening it reads that project's
 * accounts (usage.md 2.4, 2.6); the accounts of the other projects with a row
 * are read here, each once, as is one that only a session started by hand
 * brings to a row. Accounts no row speaks of are left alone.
 */
function createLimits(
  shown: () => readonly string[],
  terminals: (projectId: string) => readonly Common_Terminal[],
  client: () => CoreClient | undefined,
): LimitsWatch {
  const source = useContext(UsageSourceContext);
  // The same project while it has a row, so an order that changes asks nothing.
  const through = createMemo<string | undefined>((before) => {
    const ids = shown();
    return before && ids.includes(before) ? before : ids[0];
  });
  const watch = source.watchLimits(() => {
    const projectId = through();
    return projectId ? { projectId, reads: "project" } : null;
  });
  watch.showAccounts?.(() => {
    const all = watch.result()?.accounts ?? [];
    return shown().flatMap((projectId) => {
      const tabs = terminals(projectId);
      const limit = limitNow(accountsOf(all, projectId, tabs), {
        projectId,
        terminals: tabs,
      });
      return limit.state === "none" ? [] : [limit.account.account_id];
    });
  });
  let reader: CoreClient | undefined;
  const seen = new Set<string>();
  createEffect(
    () => {
      const all = watch.result()?.accounts ?? [];
      const spoken = new Set(
        shown().flatMap((id) => accountsOf(all, id, terminals(id))),
      );
      return {
        client: client(),
        accounts: all.filter((account) => spoken.has(account)),
      };
    },
    ({ client, accounts }) => {
      if (client !== reader) seen.clear();
      reader = client;
      for (const account of accounts) {
        if (seen.has(account.account_id)) continue;
        seen.add(account.account_id);
        if (account.place === "other" && readsOnOpen(account))
          watch.read(account.account_id);
      }
    },
  );
  return watch;
}

function Projects(props: {
  core: CoreActions;
  projects: readonly Project[];
  waiting: Waiting;
  open: WaitingOpeners;
}) {
  const known = createMemo(() =>
    props.projects.map((project) => ({
      project,
      now: projectNow(
        project,
        props.core.terminals(project.id),
        props.waiting.tasks(project.id),
      ),
    })),
  );
  const rows = createMemo(() =>
    inOrder(known().flatMap(({ now }) => now ?? [])),
  );
  const without = () =>
    known().flatMap(({ project, now }) => (now ? [] : project));
  const watch = createLimits(
    () => rows().map(({ project }) => project.id),
    (id) => props.core.terminals(id),
    () => props.core.terminalClient(),
  );
  return (
    <>
      <Show when={watch.problem()}>
        {(problem) => (
          <p class="project-now-note" role="status">
            {problem() === "failed"
              ? text.limitsFailed
              : strings.usage.problems[problem()]}
          </p>
        )}
      </Show>
      <Show when={rows().length > 0}>
        <ul class="project-now-rows">
          <For each={rows()} keyed={({ project }) => project.id}>
            {(now) => (
              <ProjectRow
                now={now()}
                accounts={accountsOf(
                  watch.result()?.accounts ?? [],
                  now().project.id,
                  props.core.terminals(now().project.id),
                )}
                terminals={props.core.terminals(now().project.id)}
                watch={watch}
                open={props.open}
              />
            )}
          </For>
        </ul>
      </Show>
      <Show when={without().length > 0}>
        <WithoutAgents
          projects={without()}
          waiting={props.waiting}
          open={props.open}
        />
      </Show>
    </>
  );
}

/** Drawn with a core only: the demo has no live agents to speak of. */
export function ProjectSummary(props: {
  waiting: Waiting;
  open: WaitingOpeners;
}) {
  const core = useCore();
  const heading = createUniqueId();
  const projectsHref = () => {
    const url = sectionUrl("projects");
    return url.pathname + url.search;
  };
  return (
    <Show when={core}>
      {(actions) => (
        <section class="project-summary" aria-labelledby={heading}>
          <h3 id={heading}>{text.title}</h3>
          <Switch>
            {/* The tabs the window keeps may be old by now. */}
            <Match when={connectionProblem(actions().connection())}>
              <p class="project-now-note" role="status">
                {text.away}
              </p>
            </Match>
            <Match
              when={!actions().terminalClient() || !actions().cachedProjects()}
            >
              <p class="project-now-note" role="status">
                {text.loading}
              </p>
            </Match>
            <Match when={actions().cachedProjects()?.length === 0}>
              <p class="project-now-note">
                {`${text.noProjects} ${text.createIn.before}`}
                <a
                  href={projectsHref()}
                  onClick={(event) => followInApp(event, projectsHref())}
                >
                  {strings.shell.sections.projects}
                </a>
                {text.createIn.after}
              </p>
            </Match>
            <Match when={actions().cachedProjects()}>
              {(projects) => (
                <Projects
                  core={actions()}
                  projects={projects()}
                  waiting={props.waiting}
                  open={props.open}
                />
              )}
            </Match>
          </Switch>
        </section>
      )}
    </Show>
  );
}
