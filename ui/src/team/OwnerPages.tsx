import { shownRoleTitle } from "./role-titles";
import {
  For,
  Match,
  Show,
  Switch,
  createEffect,
  createMemo,
  createSignal,
  createUniqueId,
  onCleanup,
  untrack,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import type { CoreActions } from "../data/projects-source";
import { type CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type {
  Common_AdapterRole as Role,
  Owner_pages_decision as Decision,
  Owner_pages_proposal as Proposal,
} from "../ipc/wire.generated";
import { ownerSections, type AgentSection } from "../navigation";
import { recoveryStatus } from "../core/RoleRecovery";
import { roleStateLabel } from "../core/RoleTabHeader";
import { headlineNotes, headlineRun } from "../overview/CiCard";
import { QuestionRows, createQuestionRows } from "../overview/QuestionRows";
import { en } from "../i18n/en";
import { strings } from "../strings";
import { createReadPacer } from "../usage/refresh";
import { OwnerPagesImport } from "./OwnerPagesImport";
import { offersTasks } from "./core-team-source";
import type { ProjectTeam } from "./project-team";
import {
  ProposalCard,
  OwnerLinks,
  ownerPageDate,
  ownerTopicName,
  type Draft,
  type VerdictOperation,
} from "./ProposalCard";
import "./owner-pages.css";

const text = strings.ownerPages;
const teamSections = ["roles", ...ownerSections] as const;

export function OwnerPages(props: {
  core: CoreActions;
  project: string;
  projectName: string;
  active: boolean;
  canImport: boolean;
  section: AgentSection;
  team: ProjectTeam;
  roles(): JSX.Element;
  href(section: AgentSection): string;
  select(section: AgentSection): void;
  openTerminal(id: string): void;
  openTask(id: string): void;
}) {
  const showingRecords = () => props.active && props.section !== "roles";
  const showingProposals = () => props.active && props.section === "proposals";
  const client = createMemo(() => {
    if (!showingRecords()) return;
    const live = props.core.terminalClient();
    return live?.welcome.features.includes("owner_pages") ? live : undefined;
  });
  const draft = new Map<string, Draft>();
  const [pending, setPending] = createSignal(
    new Map<string, VerdictOperation>(),
  );
  function setPendingFor(id: string, operation: VerdictOperation | undefined) {
    setPending((previous) => {
      const next = new Map(previous);
      if (operation) next.set(id, operation);
      else next.delete(id);
      return next;
    });
  }
  const [feed, setFeed] = createSignal<CoreClient>();
  const [problem, setProblem] = createSignal(false);
  const [reconnect, setReconnect] = createSignal(0);
  const [proposalVersion, proposalsChanged] = createSignal(0);
  const [decisionVersion, decisionsChanged] = createSignal(0);
  const [statusVersion, statusChanged] = createSignal(0);
  const session = () => props.team.settled();
  const questions = () => session()?.team.questions ?? [];
  const questionRows = createQuestionRows(() => props.project, questions);
  const questionsAvailable = () => {
    const live = client();
    return live ? offersTasks(live) : false;
  };
  const questionsFailed = () =>
    props.team.failed() || session()?.team.questionsFailed === true;
  const [retryingQuestions, setRetryingQuestions] = createSignal(false);
  const questionsPending = () =>
    retryingQuestions() || (!questionsFailed() && !session()?.team.ready);
  const showQuestionStatus = () =>
    Boolean(feed()) &&
    questionsAvailable() &&
    (questionsPending() || questionsFailed());
  const questionsTitle = createUniqueId();
  async function retryQuestions() {
    const retry = session()?.retryQuestions;
    if (!retry) {
      props.team.retry();
      return;
    }
    setRetryingQuestions(true);
    await retry().finally(() => setRetryingQuestions(false));
  }
  let nav: HTMLElement | undefined;
  function revealSection() {
    const link = nav?.querySelector('[aria-current="page"]');
    if (!nav?.clientWidth || !link) return;
    const viewport = nav.getBoundingClientRect();
    const target = link.getBoundingClientRect();
    if (target.left < viewport.left)
      nav.scrollLeft += target.left - viewport.left;
    else if (target.right > viewport.right)
      nav.scrollLeft += target.right - viewport.right;
  }
  const navSize = new ResizeObserver(revealSection);
  onCleanup(() => navSize.disconnect());
  createEffect(() => [props.active, props.section], revealSection);
  createEffect(
    () => [client(), reconnect()] as const,
    ([live]) => {
      setFeed(undefined);
      setProblem(false);
      if (!live) return;
      let closed = false;
      let sub: number | undefined;
      const listen = live.onEvent((event) => {
        if (!("sub" in event) || event.sub !== sub) return;
        if (event.name === "events.lagged") {
          setReconnect((n) => n + 1);
        } else if (event.name === "owner_pages.changed") {
          if (event.data.project_id !== props.project) return;
          if (event.data.section !== "decisions")
            proposalsChanged((n) => n + 1);
          if (event.data.section !== "proposals")
            decisionsChanged((n) => n + 1);
        } else {
          statusChanged((n) => n + 1);
        }
      });
      function unsubscribe(id: number) {
        void live
          ?.request("events.unsubscribe", { sub: id })
          .catch(() => undefined);
      }
      void live
        .request(
          "events.subscribe",
          {
            topics: ["owner_pages", "projects", "roles", "terminals"],
            project_id: props.project,
            snapshot: true,
          },
          (reply) => {
            if (closed) unsubscribe(reply.sub);
            else {
              sub = reply.sub;
              setFeed(() => live);
            }
          },
        )
        .catch(() => {
          if (!closed) setProblem(true);
        });
      onCleanup(() => {
        closed = true;
        listen();
        if (sub !== undefined) unsubscribe(sub);
      });
    },
  );
  return (
    <>
      <div
        class={
          props.section === "roles"
            ? "owner-pages owner-pages-roles"
            : "owner-pages"
        }
      >
        <div class="owner-pages-header">
          <nav
            aria-label={text.sections}
            class="owner-pages-nav"
            ref={(element) => {
              nav = element;
              navSize.observe(element);
            }}
          >
            <For each={teamSections}>
              {(value) => (
                <a
                  href={props.href(value)}
                  aria-current={props.section === value ? "page" : undefined}
                  onClick={(event) => {
                    if (
                      event.metaKey ||
                      event.ctrlKey ||
                      event.shiftKey ||
                      event.altKey
                    )
                      return;
                    event.preventDefault();
                    if (props.section !== value) props.select(value);
                  }}
                >
                  {text[value]}
                </a>
              )}
            </For>
          </nav>
          <Show
            when={
              props.canImport && showingRecords() && props.section !== "status"
            }
          >
            <OwnerPagesImport
              client={client}
              project={props.project}
              projectName={props.projectName}
            />
          </Show>
        </div>
        <Show when={showingProposals()}>
          <section
            class="owner-pages-stack owner-page-card owner-questions"
            aria-labelledby={questionsTitle}
            hidden={questionRows().length === 0 && !showQuestionStatus()}
          >
            <h2 id={questionsTitle}>{strings.overview.waiting.questions}</h2>
            <Show when={showQuestionStatus()}>
              <Show when={questionsPending() && questionRows().length === 0}>
                <p role="status" class="muted">
                  {text.loading}
                </p>
              </Show>
              <Show when={questionsFailed()}>
                <div class="owner-pages-row" role="alert">
                  {text.loadFailed}
                  <button
                    type="button"
                    class="owner-page-button"
                    disabled={retryingQuestions()}
                    onClick={() => void retryQuestions()}
                  >
                    {text.retry}
                  </button>
                </div>
              </Show>
            </Show>
            <QuestionRows
              session={session()}
              questions={questions}
              rows={questionRows()}
              onOpen={props.openTask}
              focusFallback={() =>
                nav?.querySelector<HTMLElement>('[aria-current="page"]')
              }
            />
          </section>
        </Show>
        <Show when={showingRecords()}>
          <Show when={problem()}>
            <div class="owner-pages-row" role="alert">
              {text.loadFailed}
              <button
                type="button"
                class="owner-page-button"
                onClick={() => setReconnect((n) => n + 1)}
              >
                {text.retry}
              </button>
            </div>
          </Show>
          <Show
            when={feed()}
            fallback={<p role="status">{problem() ? "" : text.loading}</p>}
          >
            {(connection) => (
              <Switch>
                <Match when={props.section === "proposals"}>
                  <ProposalList
                    project={props.project}
                    client={connection}
                    version={proposalVersion}
                    canImport={props.canImport}
                    showEmpty={
                      questionRows().length === 0 &&
                      (!questionsAvailable() ||
                        (!questionsPending() && !questionsFailed()))
                    }
                    draft={draft}
                    pending={pending}
                    setPending={setPendingFor}
                  />
                </Match>
                <Match when={props.section === "decisions"}>
                  <DecisionLog
                    project={props.project}
                    client={connection}
                    version={decisionVersion}
                    canImport={props.canImport}
                  />
                </Match>
                <Match when={props.section === "status"}>
                  <ProjectStatus
                    project={props.project}
                    client={connection}
                    version={statusVersion}
                    openTerminal={props.openTerminal}
                  />
                </Match>
              </Switch>
            )}
          </Show>
        </Show>
      </div>
      {/* A palette action that opens «Роли» leaves the focus in it, not on
          the section links above (arrival.ts, review B45). */}
      <div
        class="owner-pages-roster"
        data-panel-part
        hidden={props.section !== "roles"}
      >
        {props.roles()}
      </div>
    </>
  );
}

function createPage<T>(
  scope: () => readonly [CoreClient, ...unknown[]],
  version: () => number,
  load: (
    client: CoreClient,
    cursor: string | undefined,
    background: boolean,
    signal: AbortSignal,
  ) => Promise<{
    items: T[];
    next: string | null;
  }>,
) {
  const [items, setItems] = createSignal<T[]>([]);
  const [cursor, setCursor] = createSignal<string | null>(null);
  const [loading, setLoading] = createSignal(true);
  const [failed, setFailed] = createSignal(false);
  let page: ReturnType<typeof createReadPacer> | undefined;
  let nextPage = false;
  let seen = untrack(version);
  createEffect(scope, ([client]) => {
    nextPage = false;
    seen = untrack(version);
    const reads = createReadPacer(0, async (background, signal) => {
      const more = nextPage;
      nextPage = false;
      const previous = more ? (untrack(cursor) ?? undefined) : undefined;
      // Event refreshes leave Retry and pagination usable while room clears.
      if (!background) {
        setLoading(true);
        setFailed(false);
      }
      try {
        const reply = await load(client, previous, background, signal);
        if (signal.aborted) return;
        setItems((saved) => (more ? [...saved, ...reply.items] : reply.items));
        setCursor(reply.next);
        setFailed(false);
      } catch {
        if (!signal.aborted) setFailed(true);
      } finally {
        if (!signal.aborted) setLoading(false);
      }
    });
    page = reads;
    void reads.poke(false);
    return () => {
      page = undefined;
      reads.stop();
    };
  });
  createEffect(version, (value) => {
    if (seen === value) return;
    seen = value;
    void page?.poke(true);
  });
  async function refresh(more = false) {
    nextPage = more;
    await page?.press();
  }
  const empty = () => !loading() && !failed() && items().length === 0;
  return { items, cursor, loading, failed, empty, refresh };
}

function ProposalList(props: {
  project: string;
  client(): CoreClient;
  version(): number;
  canImport: boolean;
  showEmpty: boolean;
  draft: Map<string, Draft>;
  pending(): ReadonlyMap<string, VerdictOperation>;
  setPending(id: string, operation: VerdictOperation | undefined): void;
}) {
  const list = (state: "open" | "answered") =>
    createPage<Proposal>(
      () => [props.client(), props.project] as const,
      props.version,
      async (client, cursor, background, signal) => {
        const reply = await client.request(
          "proposal.list",
          {
            project_id: props.project,
            state,
            cursor,
          },
          undefined,
          { background, read: true, signal },
        );
        return { items: reply.proposals, next: reply.next_cursor };
      },
    );
  const open = list("open");
  const answered = list("answered");
  function cards(page: typeof open) {
    return (
      <>
        <For each={page.items().map((proposal) => proposal.id)}>
          {(id) => (
            <ProposalCard
              proposal={() => page.items().find((row) => row.id === id)}
              client={props.client}
              draft={props.draft}
              pending={() => props.pending().get(id)}
              setPending={(operation) => props.setPending(id, operation)}
              onChanged={() => {
                void open.refresh();
                void answered.refresh();
              }}
            />
          )}
        </For>
        <PageStatus page={page} empty={text.emptyProposals} />
      </>
    );
  }
  return (
    <div class="owner-pages-stack">
      <Show when={!open.empty() || !answered.empty()}>
        <section class="owner-pages-stack">
          <h2>{text.open}</h2>
          {cards(open)}
        </section>
        <section class="owner-pages-stack">
          <h2>{text.answered}</h2>
          {cards(answered)}
        </section>
      </Show>
      <Show when={open.empty() && answered.empty() && props.showEmpty}>
        <p class="muted">{text.emptyProposalsHelp}</p>
        <Show when={props.canImport}>
          <p class="muted">{text.importEmptyHint(text.importTitle)}</p>
        </Show>
      </Show>
    </div>
  );
}

function PageStatus(props: {
  page: {
    cursor(): string | null;
    loading(): boolean;
    failed(): boolean;
    empty(): boolean;
    refresh(more?: boolean): Promise<void>;
  };
  empty: string;
  emptyHint?: string;
}) {
  return (
    <>
      <Show when={props.page.loading()}>
        <p role="status" class="muted">
          {text.loading}
        </p>
      </Show>
      <Show when={props.page.failed()}>
        <div class="owner-pages-row" role="alert">
          {text.loadFailed}
          <button
            type="button"
            class="owner-page-button"
            onClick={() => void props.page.refresh()}
          >
            {text.retry}
          </button>
        </div>
      </Show>
      <Show when={props.page.empty()}>
        <p class="muted">{props.empty}</p>
        <Show when={props.emptyHint}>
          <p class="muted">{props.emptyHint}</p>
        </Show>
      </Show>
      <Show when={props.page.cursor()}>
        <button
          class="owner-page-button"
          type="button"
          disabled={props.page.loading()}
          onClick={() => void props.page.refresh(true)}
        >
          {text.more}
        </button>
      </Show>
    </>
  );
}

function DecisionLog(props: {
  project: string;
  client(): CoreClient;
  version(): number;
  canImport: boolean;
}) {
  const [withdrawn, setWithdrawn] = createSignal(false);
  const [history, setHistory] = createSignal<string>();
  const page = createPage<Decision>(
    () => [props.client(), props.project, withdrawn(), history()] as const,
    props.version,
    async (client, cursor, background, signal) => {
      const id = history();
      const args: Args<"decision.list"> = id
        ? { project_id: props.project, history_of: { decision_id: id }, cursor }
        : {
            project_id: props.project,
            view: withdrawn() ? "withdrawn" : "current",
            cursor,
          };
      const reply = await client.request("decision.list", args, undefined, {
        background,
        read: true,
        signal,
      });
      return { items: reply.decisions, next: reply.next_cursor };
    },
  );
  const topics = createMemo(() =>
    [...new Set(page.items().flatMap((row) => row.topics))].sort(),
  );
  function changeView(next: boolean) {
    setHistory(undefined);
    setWithdrawn(next);
  }
  return (
    <div class="owner-pages-stack">
      <div class="owner-pages-row">
        <Show
          when={history()}
          fallback={
            <>
              <button
                type="button"
                class="owner-page-button"
                aria-pressed={withdrawn() ? "false" : "true"}
                onClick={() => changeView(false)}
              >
                {text.current}
              </button>
              <button
                type="button"
                class="owner-page-button"
                aria-pressed={withdrawn() ? "true" : "false"}
                onClick={() => changeView(true)}
              >
                {text.withdrawn}
              </button>
            </>
          }
        >
          <button
            type="button"
            class="owner-page-button"
            onClick={() => changeView(withdrawn())}
          >
            {text.backToDecisions}
          </button>
        </Show>
      </div>
      <Show when={!page.loading()}>
        <Show
          when={history()}
          fallback={
            <For each={topics()}>
              {(topic) => (
                <section class="owner-pages-stack">
                  <h2>{ownerTopicName(topic)}</h2>
                  <For
                    each={page
                      .items()
                      .filter((row) => row.topics.includes(topic))}
                  >
                    {(row) => (
                      <DecisionCard
                        row={row}
                        history={() => setHistory(row.id)}
                      />
                    )}
                  </For>
                </section>
              )}
            </For>
          }
        >
          <h2>{text.decisionHistory}</h2>
          <Show when={!page.loading()}>
            <For each={page.items()}>{(row) => <DecisionCard row={row} />}</For>
          </Show>
        </Show>
      </Show>
      <PageStatus
        page={page}
        empty={
          history()
            ? text.emptyDecisions
            : withdrawn()
              ? text.emptyWithdrawnDecisions
              : text.emptyCurrentDecisions
        }
        emptyHint={
          props.canImport && !history() && !withdrawn()
            ? text.importEmptyHint(text.importTitle)
            : undefined
        }
      />
    </div>
  );
}

function DecisionCard(props: { row: Decision; history?: () => void }) {
  return (
    <article class="owner-page-card">
      <h3>{props.row.title}</h3>
      <div class="owner-pages-meta">
        <time datetime={props.row.date}>{ownerPageDate(props.row.date)}</time>
        <Show when={props.row.recorded_by?.label}>
          {(label) => (
            <span>
              {text.recordedBy} {label()}
            </span>
          )}
        </Show>
        <Show when={props.row.withdrawn}>
          <span>{text.withdrawn}</span>
        </Show>
      </div>
      <Show when={props.row.words}>
        <blockquote>{props.row.words}</blockquote>
      </Show>
      <Show when={props.row.source_reference}>
        <p class="muted">{props.row.source_reference}</p>
      </Show>
      <Show when={props.row.legacy_id}>
        <p class="muted">
          {text.legacyId} <code>{props.row.legacy_id}</code>
        </p>
      </Show>
      <OwnerLinks links={props.row.links} />
      <Show
        when={props.history && (props.row.replaces || props.row.replaced_by)}
      >
        <button type="button" class="owner-page-button" onClick={props.history}>
          {text.decisionHistory}
        </button>
      </Show>
    </article>
  );
}

function ProjectStatus(props: {
  project: string;
  client(): CoreClient;
  version(): number;
  openTerminal(id: string): void;
}) {
  type Status = {
    roles: Result<"role.list">;
    terminals: Result<"terminal.list">;
    run?: Result<"project.run.show">;
    ci: Result<"project.ci">;
  };
  const [state, setState] = createSignal<Status>();
  const [failed, setFailed] = createSignal(false);
  let current:
    | {
        client: CoreClient;
        project: string;
        reads: ReturnType<typeof createReadPacer>;
      }
    | undefined;
  onCleanup(() => {
    current?.reads.stop();
    current = undefined;
  });
  createEffect(
    () => [props.client(), props.project, props.version()] as const,
    ([client, project]) => {
      if (current?.client === client && current.project === project) {
        void current.reads.poke(true);
        return;
      }
      current?.reads.stop();
      const args = { project_id: project };
      const reads = createReadPacer(200, async (background, signal) => {
        // A failed read must not start the next batch while its siblings are
        // still answering.
        const reading = { background, read: true, signal };
        const [roles, terminals, run, ci] = await Promise.allSettled([
          client.request("role.list", args, undefined, reading),
          client.request("terminal.list", args, undefined, reading),
          client.welcome.features.includes("project_run")
            ? client.request("project.run.show", args, undefined, reading)
            : undefined,
          client.request("project.ci", args, undefined, reading),
        ]);
        if (signal.aborted) return;
        if (
          roles.status === "fulfilled" &&
          terminals.status === "fulfilled" &&
          run.status === "fulfilled" &&
          ci.status === "fulfilled"
        ) {
          setState({
            roles: roles.value,
            terminals: terminals.value,
            run: run.value,
            ci: ci.value,
          });
          setFailed(false);
        } else setFailed(true);
      });
      current = { client, project, reads };
      void reads.poke(true);
    },
  );
  const roles = () =>
    state()?.roles.roles.filter((row) => !row.removed_at) ?? [];
  const standing = (role: Role) =>
    !!role.standing ||
    role.control?.set === "pm" ||
    role.control?.set === "lead" ||
    role.control?.set === "duty";
  const worker = (role: Role) =>
    !standing(role) && ["worker", "reviewer"].includes(role.control?.set ?? "");
  const roleGroups = [
    { title: () => text.standing, matches: standing },
    { title: () => text.workers, matches: worker },
    {
      title: () => text.otherRoles,
      matches: (role: Role) => !standing(role) && !worker(role),
    },
  ];
  function roleCard(role: Role) {
    const terminal = () =>
      state()?.terminals.terminals.find(
        (current) => current.id === role.terminal_id,
      );
    return (
      <article class="owner-page-card owner-page-status-role">
        <div>
          <h3>{shownRoleTitle(role)}</h3>
          <p class="owner-pages-meta">
            <Show when={role.control}>
              {(control) => <span>{en.control.sets[control().set]}</span>}
            </Show>
            <span>
              <Show
                when={terminal()}
                fallback={
                  role.state === "waiting_input"
                    ? strings.terminal.role.state.waiting_input
                    : (text.states[role.state] ?? role.state)
                }
              >
                {(tab) => roleStateLabel(tab(), role.recovery)}
              </Show>
            </span>
          </p>
        </div>
        <Show when={terminal()}>
          {(tab) => (
            <button
              class="owner-page-button"
              type="button"
              onClick={() => props.openTerminal(tab().id)}
            >
              {text.openTerminal}
            </button>
          )}
        </Show>
      </article>
    );
  }
  return (
    <div class="owner-pages-stack">
      <Show when={failed()}>
        <div class="owner-pages-row" role="alert">
          {text.loadFailed}
          <button
            type="button"
            class="owner-page-button"
            onClick={() => void current?.reads.press()}
          >
            {text.retry}
          </button>
        </div>
      </Show>
      <Show
        when={state()}
        fallback={
          <Show when={!failed()}>
            <p role="status">{text.loading}</p>
          </Show>
        }
      >
        {(data) => {
          const ci = () => {
            const view = data().ci;
            return "runs" in view ? headlineRun(view.runs, null) : null;
          };
          const run = () => data().run?.run;
          return (
            <>
              <div class="owner-pages-status-grid">
                <section class="owner-page-card">
                  <h2>{text.run}</h2>
                  <p>{data().run?.binding?.label ?? text.noRunBinding}</p>
                  <p class="owner-pages-meta">
                    {text.states[run()?.state ?? ""] ?? text.noRun}
                  </p>
                </section>
                <section class="owner-page-card">
                  <h2>{text.ci}</h2>
                  <p>{ci()?.workflow ?? text.noCi}</p>
                  <Show when={ci()}>
                    {(latest) => (
                      <p class="owner-pages-meta">
                        {[
                          strings.overview.ci.status[latest().status],
                          ...headlineNotes(latest()),
                        ].join(" · ")}
                      </p>
                    )}
                  </Show>
                </section>
              </div>
              <For each={roleGroups}>
                {(group) => {
                  const rows = createMemo(() => roles().filter(group.matches));
                  return (
                    <Show when={rows().length > 0}>
                      <section class="owner-pages-stack">
                        <h2>{group.title()}</h2>
                        <For each={rows()}>{roleCard}</For>
                      </section>
                    </Show>
                  );
                }}
              </For>
              <section class="owner-pages-stack">
                <h2>{text.recovery}</h2>
                <For
                  each={roles().filter(
                    (role) => role.recovery && role.recovery.state !== "idle",
                  )}
                  fallback={<p class="muted">{text.noWatchers}</p>}
                >
                  {(role) => (
                    <article class="owner-page-card">
                      <h3>{shownRoleTitle(role)}</h3>
                      <p class="owner-pages-meta">
                        {recoveryStatus(role.recovery, role.client)}
                      </p>
                    </article>
                  )}
                </For>
                <p class="muted">{text.statusScope}</p>
              </section>
            </>
          );
        }}
      </Show>
    </div>
  );
}
