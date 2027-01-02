// Everything that waits for the owner, over all projects (docs/contracts/
// tasks.md 9.2, control.md section 10): open proposals, questions, roles that
// do not read what happened to their tasks, permission requests of running
// agents, in the dialogue or in the terminal, pending approvals, account moves
// that are blocked, projects whose tasks no model can review any more, what a
// return left out, changes ready to merge, and CI that no agent is there to
// look at.
// «Обзор» lists it, the left panel counts it, and a single-agent project
// shows its own proposals from it.
//
// Nothing is kept here but what the core last answered. Approvals and
// terminals are the lists the window holds already; the rest is read per
// project (project-reads.ts). An answer goes out through the operation its
// own screen uses, and the row leaves when the source says so.
import {
  createContext,
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  useContext,
} from "solid-js";
import { CoreNotReady } from "../data/core-source";
import { singleAgentMode, type ProjectsSource } from "../data/projects-source";
import { prepareOperation, type CoreClient } from "../ipc/client";
import type {
  Common_ControlApproval,
  Common_RefusedStart,
  Common_TaskActor,
  Common_TaskMail,
  Common_TaskSummary,
  Common_Terminal,
  Common_Waits,
  Owner_pages_proposal,
} from "../ipc/wire.generated";
import { pendingApprovals } from "../core/approvals";
import { createProjectNames } from "../core/CliSessions";
import { shownRoleTitle } from "../team/role-titles";
import { createPress } from "../shell/press";
import { strings } from "../strings";
import type { Draft, VerdictOperation } from "../team/ProposalCard";
import { offersTasks } from "../team/core-team-source";
import { answerKept } from "../team/task-wire";
import type { AnswerKept } from "../team/team-source";
import {
  awaitsMerge,
  ciAwaitsOwner,
  type ClaudeCopyApproval,
  inUse,
  openProjectReads,
  type ProjectReads,
} from "./project-reads";
import { isBranchGone } from "../overview/strictness";
import {
  accountOf,
  agentWait,
  silentPayerWait,
  undatedLimitWait,
} from "./agent-wait";
import { createAnswerDrafts } from "./answer-drafts";
import { readCodexStarts } from "./codex-starts";
import {
  noAnswer,
  raisedToOwner,
  unreadCases,
  waitsForOwnerSince,
  type UnreadCase,
} from "./raised";
import { createQueue, type Read } from "./reader";

export const waitingKinds = [
  "proposals",
  "questions",
  "unread",
  "permissions",
  "refused",
  "approvals",
  "codexStarts",
  "moves",
  "copyApproval",
  "strictness",
  "notDone",
  "merges",
  "ci",
] as const;
export type WaitingKind = (typeof waitingKinds)[number];

/** What one kind has, oldest first, and which projects did not answer. */
export interface WaitingRows<T> {
  rows: readonly T[];
  loading: boolean;
  /** Projects whose read failed; null stands for a read over all projects. */
  failed: readonly (string | null)[];
}

type AgentWaitRow = { id: string; terminal: Common_Terminal } & (
  | { wait: Common_Waits; accountWaits?: number; account?: never }
  | { account: string; wait?: never; accountWaits?: never }
);

/** The row a notice names in its address, a query as here (core-ipc.md 4.9). */
export function rowOf(query: string): string | undefined {
  return noticeOf(query)?.id;
}

/** The row, and for an agent's tab the one wait the notice was about. */
interface Notice {
  id: string;
  wait?: string;
}

export function noticeOf(query: string): Notice | undefined {
  const params = new URLSearchParams(query);
  const id = params.get("waiting");
  const wait = params.get("wait");
  return id ? { id, ...(wait ? { wait } : {}) } : undefined;
}

/** The tab a notice of a finished turn names (docs/contracts/waiting.md, 4). */
export function tabOf(
  query: string,
): { projectId: string; terminalId: string } | undefined {
  const params = new URLSearchParams(query);
  const projectId = params.get("project");
  const terminalId = params.get("terminal");
  return projectId && terminalId ? { projectId, terminalId } : undefined;
}

/**
 * The row in the page's own address. It is taken out at once: a reload or a
 * later link must not open the row again.
 */
function takeNamedRow(): Notice | undefined {
  const url = new URL(location.href);
  if (!url.searchParams.has("waiting")) return undefined;
  const notice = noticeOf(url.search);
  url.searchParams.delete("waiting");
  url.searchParams.delete("wait");
  history.replaceState(history.state, "", url);
  return notice;
}

/** Oldest first; ids settle the order of equal times. */
export function oldestFirst<T extends { id: string }>(
  rows: readonly T[],
  at: (row: T) => string,
): T[] {
  return [...rows].sort((a, b) => {
    const [first, second] = [at(a), at(b)];
    if (first !== second) return first < second ? -1 : 1;
    return a.id < b.id ? -1 : 1;
  });
}

/**
 * Whether the request is answered in place, as in the role's dialogue
 * (adapters.md 13.6). A raw terminal asks there, and only it can answer.
 */
export const answeredInDialogue = (terminal: Common_Terminal) =>
  terminal.agent?.notes.includes("managed_dialogue") ?? false;

/** Since when a row waits. */
export const waitsSince = {
  proposals: (row: Owner_pages_proposal) => row.current_round.submitted_at,
  questions: waitsForOwnerSince,
  unread: (row: UnreadCase) => row.since,
  permissions: (row: Common_Terminal) => row.waits?.since ?? row.created_at,
  approvals: (row: Common_ControlApproval) => row.created_at,
  moves: (row: Common_Terminal) =>
    row.account_move_blocked?.created_at ?? row.created_at,
  notDone: (row: Common_TaskSummary) => row.not_done?.at ?? row.updated_at,
  // The core keeps no time of its own for the passing check.
  merges: (row: Common_TaskSummary) => row.updated_at,
  ci: (row: Common_TaskSummary) => row.ci_standing?.since ?? row.updated_at,
};

/** Agents waiting for the same thing on one account share its oldest row. */
export function groupAccountWaits(rows: readonly Common_Terminal[]) {
  const grouped = new Map<
    string,
    Common_Terminal & { accountWaits?: number }
  >();
  for (const tab of rows) {
    const awaited = undatedLimitWait(tab.waits)
      ? "limit"
      : silentPayerWait(tab, tab.waits)
        ? "silence"
        : undefined;
    const account = awaited && accountOf(tab);
    const key = account ? `${awaited}:${account}` : tab.id;
    const earlier = grouped.get(key);
    if (earlier?.accountWaits !== undefined) {
      earlier.accountWaits += 1;
    } else {
      grouped.set(key, awaited ? { ...tab, accountWaits: 1 } : tab);
    }
  }
  return [...grouped.values()];
}

export interface RefusedWaitingRow {
  id: string;
  projectId: string;
  terminalId?: string;
  title: string;
  line: Common_RefusedStart;
}

export function createWaiting(source: ProjectsSource) {
  const { core } = source;
  const codexStarts = readCodexStarts(() => core?.terminalClient());
  const codexPress = createPress();
  const codexRead = codexPress.hold(codexStarts.read);
  const [feeds, setFeeds] = createSignal<ReadonlyMap<string, ProjectReads>>(
    new Map(),
  );
  const [declinedCopies, setDeclinedCopies] = createSignal<
    ReadonlyMap<string, string>
  >(new Map());
  const copyScope = (row: ClaudeCopyApproval) => JSON.stringify(row.accounts);
  const accounts = () => core?.accounts();
  const copyLabels = (row: ClaudeCopyApproval) => {
    const listed = accounts()?.list() ?? [];
    return row.accounts.flatMap((id) => {
      const account = listed.find((item) => item.id === id);
      return account ? [account.label] : [];
    });
  };

  if (core) {
    const queues = { lists: createQueue(), checks: createQueue() };
    let open = new Map<
      string,
      { single: boolean; copyApproval: boolean; reads: ProjectReads }
    >();
    let connection: CoreClient | undefined;
    const closeAll = () => {
      for (const { reads } of open.values()) reads.close();
      open = new Map();
    };
    // A project's own changes (its CI, its name) leave its reads alone.
    const known = createMemo(
      () =>
        (core.cachedProjects() ?? []).map((project) => ({
          id: project.id,
          single: singleAgentMode(project, true),
        })),
      {
        equals: (a, b) =>
          a.length === b.length &&
          a.every(
            (row, index) =>
              row.id === b[index]?.id && row.single === b[index].single,
          ),
      },
    );
    createEffect(
      () => ({
        client: core.terminalClient(),
        projects: known(),
        claudeAccounts:
          (accounts()?.list() ?? []).filter(
            ({ client, kind }) =>
              client === "claude_code" && kind === "subscription",
          ).length >= 2,
      }),
      ({ client, projects, claudeAccounts }) => {
        // The next connection reads anew, and the rows stand until it has.
        const before = client === connection ? undefined : open;
        if (before) closeAll();
        connection = client;
        const next: typeof open = new Map();
        const copyApproval =
          claudeAccounts &&
          (client?.welcome.features.includes("claude_copy_approval") ?? false);
        for (const { id, single } of client ? projects : []) {
          const kept = open.get(id);
          if (kept?.single === single && kept.copyApproval === copyApproval) {
            next.set(id, kept);
            open.delete(id);
            continue;
          }
          if (!client) continue;
          const offers = {
            proposals: client.welcome.features.includes("owner_pages"),
            // One agent has no role mail and no merge approval (tasks.md 1).
            tasks: offersTasks(client) && !single,
            notDone: client.welcome.features.includes("not_done"),
            strictness: client.welcome.features.includes("strictness"),
            copyApproval,
          };
          const known = before?.get(id);
          if (offers.proposals || offers.tasks || copyApproval)
            next.set(id, {
              single,
              copyApproval,
              reads: openProjectReads(
                client,
                id,
                offers,
                queues,
                known?.single === single && known.copyApproval === copyApproval
                  ? known.reads
                  : undefined,
              ),
            });
        }
        closeAll();
        open = next;
        setFeeds(
          new Map([...next].map(([id, { reads }]) => [id, reads] as const)),
        );
      },
    );
    onCleanup(closeAll);
  }

  const control = () => {
    const state = source.control?.();
    return state?.offered ? state.actions : null;
  };
  const projects = () => core?.cachedProjects() ?? [];
  // The demo has no core to name its projects at once.
  const listedName = core ? undefined : createProjectNames();

  /** Tabs of every project; the window holds them, so nothing is read. */
  const tabs = (
    waits: (terminal: Common_Terminal) => boolean,
    at: (terminal: Common_Terminal) => string,
  ): WaitingRows<Common_Terminal> => ({
    rows: oldestFirst(
      projects().flatMap((project) =>
        (core?.terminals(project.id) ?? []).filter(waits),
      ),
      at,
    ),
    loading: false,
    failed: [],
  });

  const mailWork = createMemo(() =>
    projects().flatMap((project) =>
      (core?.terminals(project.id) ?? []).flatMap((terminal) =>
        terminal.agent && terminal.mail_work_after && !agentWait(terminal)
          ? [
              {
                projectId: project.id,
                roleId: terminal.agent.role_id,
                terminal,
                due: Date.parse(terminal.mail_work_after),
              },
            ]
          : [],
      ),
    ),
  );
  const [mailNow, setMailNow] = createSignal(Date.now());
  createEffect(mailWork, (items) => {
    const deadlines = items.map(({ due }) => due);
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = () => {
      const now = Date.now();
      setMailNow(now);
      const next = Math.min(...deadlines.filter((deadline) => deadline > now));
      if (Number.isFinite(next)) timer = setTimeout(tick, next - now);
    };
    tick();
    return () => clearTimeout(timer);
  });
  const stoppedMail = createMemo(() => {
    const tasks = new Map(
      (core?.heldWork?.() ?? []).map(({ role_id, task }) => [role_id, task]),
    );
    return mailWork()
      .filter(({ due }) => due <= mailNow())
      .map((work) => ({ ...work, task: tasks.get(work.roleId) }));
  });

  const permissions = createMemo((): WaitingRows<AgentWaitRow> => {
    const offersKeyWait = core
      ?.terminalClient()
      ?.welcome.features.includes("key_sign_in_wait");
    const linkedAccounts = new Set(
      core
        ?.accounts()
        ?.list()
        .filter(({ key }) => key !== undefined)
        .map(({ id }) => id),
    );
    const list = tabs(
      (tab) =>
        Boolean(agentWait(tab) || (offersKeyWait && tab.key_sign_in_refusal)),
      waitsSince.permissions,
    );
    const rows: AgentWaitRow[] = [];
    for (const terminal of groupAccountWaits(list.rows)) {
      const wait = agentWait(terminal);
      if (wait && wait.reason !== "key_sign_in")
        rows.push({
          id: terminal.id,
          terminal,
          wait,
          accountWaits: terminal.accountWaits,
        });
    }
    const accounts = new Map<string, AgentWaitRow>();
    for (const terminal of list.rows) {
      const wait = agentWait(terminal);
      const account = terminal.key_sign_in_refusal?.account_id;
      if (
        terminal.state === "running" &&
        account &&
        linkedAccounts.has(account) &&
        (offersKeyWait || wait?.reason === "key_sign_in") &&
        !accounts.has(account)
      ) {
        accounts.set(account, { id: account, terminal, account });
      }
    }
    return { ...list, rows: [...rows, ...accounts.values()] };
  });

  /** Its tab has a row already that says so and what to do (waiting.md 5). */
  const saidByItsTab = ({ projectId, reader }: UnreadCase) =>
    reader.kind === "role" &&
    (core?.terminals(projectId) ?? []).some(
      ({ agent, waits, mail_work_after }) =>
        agent?.role_id === reader.role_id &&
        (waits?.reason === "unread" ||
          waits?.reason === "payer_changed" ||
          mail_work_after !== undefined),
    );
  const runs = (projectId: string, roleId: string) =>
    (core?.terminals(projectId) ?? []).some(
      ({ agent, state }) =>
        agent?.role_id === roleId &&
        (state === "running" || state === "starting"),
    );
  /** One kind over all projects, each project's list as it was last read. */
  function gather<T extends { id: string }>(
    pick: (reads: ProjectReads) => Read<T> | undefined,
    at: (row: T) => string,
  ): WaitingRows<T> {
    const reads = [...feeds().values()].map(
      (feed) => [feed.projectId, pick(feed)] as const,
    );
    return {
      rows: oldestFirst(
        reads.flatMap(([, read]) => read?.rows ?? []),
        at,
      ),
      loading: reads.some(([, read]) => read?.state === "loading"),
      failed: reads
        .filter(([, read]) => read?.state === "failed")
        .map(([projectId]) => projectId),
    };
  }

  const kinds = {
    proposals: createMemo(() =>
      gather((feed) => feed.proposals?.read(), waitsSince.proposals),
    ),
    questions: createMemo(() =>
      gather((feed) => feed.questions?.read(), waitsSince.questions),
    ),
    unread: createMemo(() =>
      gather((feed) => {
        const read = feed.unread?.read();
        return (
          read && {
            ...read,
            rows: unreadCases(read.rows).filter((row) => !saidByItsTab(row)),
          }
        );
      }, waitsSince.unread),
    ),
    refused: createMemo((): WaitingRows<RefusedWaitingRow> => {
      const rows: RefusedWaitingRow[] = [];
      for (const project of projects()) {
        for (const terminal of core?.terminals(project.id) ?? []) {
          for (const line of terminal.refused_starts ?? []) {
            if (line.needs_person)
              rows.push({
                id: line.refusal_id,
                projectId: project.id,
                terminalId: terminal.id,
                title: terminal.title,
                line,
              });
          }
        }
        for (const role of core?.liveRoles?.(project.id) ?? []) {
          for (const line of role.refused_starts ?? []) {
            if (line.needs_person)
              rows.push({
                id: line.refusal_id,
                projectId: project.id,
                title: shownRoleTitle(role),
                line,
              });
          }
        }
      }
      return {
        rows: oldestFirst(rows, ({ line }) => line.at),
        loading: false,
        failed: [],
      };
    }),
    permissions,
    approvals: createMemo((): WaitingRows<Common_ControlApproval> => {
      const actions = control();
      const read = actions?.approvalsRead?.();
      return {
        rows: oldestFirst(
          pendingApprovals(actions?.approvals() ?? []),
          waitsSince.approvals,
        ),
        loading: read === "loading",
        failed: read === "failed" ? [null] : [],
      };
    }),
    moves: createMemo(() =>
      tabs(
        (terminal) => Boolean(terminal.account_move_blocked),
        waitsSince.moves,
      ),
    ),
    copyApproval: createMemo(() =>
      gather(
        ({ copyApproval }) => {
          const read = copyApproval?.read();
          return (
            read && {
              ...read,
              rows: read.rows.filter(
                (row) =>
                  declinedCopies().get(row.projectId) !== copyScope(row) &&
                  copyLabels(row).length === row.accounts.length,
              ),
            }
          );
        },
        () => "",
      ),
    ),
    // The core keeps no time for it: the oldest project comes first.
    strictness: createMemo(() =>
      gather(
        ({ projectId, tasks, lostProvider }) =>
          inUse(tasks?.read().rows ?? [], core?.terminals(projectId) ?? [])
            ? lostProvider?.read()
            : undefined,
        () => "",
      ),
    ),
    notDone: createMemo(() =>
      gather((feed) => feed.notDone?.read(), waitsSince.notDone),
    ),
    merges: createMemo(() =>
      gather((feed) => {
        const read = feed.tasks?.read();
        if (!read) return undefined;
        const checks = feed.checks();
        const verdicts = [...checks.values()].map(({ verdict }) => verdict);
        return {
          rows: read.rows.filter(
            (task) =>
              awaitsMerge(task) && checks.get(task.id)?.verdict === "ready",
          ),
          state:
            read.state === "failed" || verdicts.includes("failed")
              ? "failed"
              : read.state === "loading" || verdicts.includes("checking")
                ? "loading"
                : "ready",
        };
      }, waitsSince.merges),
    ),
    // An agent that runs was told of it and is asked first.
    ci: createMemo(() =>
      gather((feed) => {
        const read = feed.tasks?.read();
        return (
          read && {
            // The list itself says under «Готово к слиянию» that it failed.
            state: read.state === "failed" ? "ready" : read.state,
            rows: read.rows.filter((task) =>
              ciAwaitsOwner(task, (roleId) => runs(feed.projectId, roleId)),
            ),
          }
        );
      }, waitsSince.ci),
    ),
    codexStarts: createMemo(() => {
      const read = codexRead();
      return {
        rows: read?.rows ?? [],
        loading: read?.state === "loading",
        failed: read?.state === "failed" ? [null] : [],
      };
    }),
  } satisfies Record<WaitingKind, () => WaitingRows<{ id: string }>>;

  /** The name of a role or a session that sent a message or is to read it. */
  const partyName = (
    projectId: string,
    who: Common_TaskActor | Common_TaskMail["to"],
  ): string => {
    if (who.kind === "cli") return who.session;
    const role =
      who.kind === "role"
        ? (core
            ?.liveRoles?.(projectId)
            ?.find((role) => role.id === who.role_id) ??
          core
            ?.terminals(projectId)
            .find((terminal) => terminal.agent?.role_id === who.role_id))
        : undefined;
    return role ? shownRoleTitle(role) : strings.team.unknownAgent;
  };

  // Answers being written outlive the row's page: the owner may look at a
  // project before deciding, and a verdict whose reply was lost is retried.
  const drafts = new Map<string, Draft>();
  const answers = createAnswerDrafts();
  /** Somebody else answered it, or its work ended, while the person was typing. */
  const closedQuestion = (id: string): boolean => {
    if (answers.answering(id)) return false;
    const mail = answers.mail(id);
    const read = mail && feeds().get(mail.project_id)?.questions?.read();
    // Only a list that was read says so, never one still on its way.
    return read?.state === "ready" && !read.rows.some((row) => row.id === id);
  };
  /** The open questions, and those that left the list with a draft. */
  const questionRows = createMemo((): readonly Common_TaskMail[] => {
    const open = kinds.questions().rows;
    const left = answers
      .mails()
      .filter(
        (mail) =>
          !open.some(({ id }) => id === mail.id) &&
          projects().some(({ id }) => id === mail.project_id),
      );
    return left.length > 0
      ? oldestFirst([...open, ...left], waitsSince.questions)
      : open;
  });
  function roleTab(
    projectId: string,
    roleId: string,
  ): Common_Terminal | undefined {
    const tabs = (core?.terminals(projectId) ?? []).filter(
      ({ agent }) => agent?.role_id === roleId,
    );
    return tabs.find(({ state }) => state === "running") ?? tabs[0];
  }
  async function answer(
    mail: Common_TaskMail,
    text: string,
    heldShown?: string,
  ): Promise<AnswerKept> {
    const client = core?.terminalClient();
    const { from } = mail;
    if (!client || (from.kind !== "role" && from.kind !== "cli"))
      throw new CoreNotReady("disconnected");
    const kept = await prepareOperation("mail.send", {
      project_id: mail.project_id,
      to:
        from.kind === "role"
          ? { kind: "role", role_id: from.role_id }
          : { kind: "cli", session: from.session },
      kind: "answer",
      text,
      reply_to: mail.id,
      ...(mail.task_id ? { task_id: mail.task_id } : {}),
      ...(heldShown ? { held_shown: heldShown } : {}),
    }).attempt(client);
    feeds().get(mail.project_id)?.questions?.refresh();
    return answerKept(kept);
  }
  /** The person has seen what a task's returns left out. */
  async function seenNotDone(task: Common_TaskSummary): Promise<void> {
    const client = core?.terminalClient();
    if (!client) throw new CoreNotReady("disconnected");
    if (!task.not_done) return;
    // A list that a return has changed meanwhile stays, and the row shows it.
    await prepareOperation("task.not_done.seen", {
      task_id: task.id,
      at: task.not_done.at,
    }).attempt(client);
    feeds().get(task.project_id)?.notDone?.refresh();
  }
  /**
   * «Обычно» for the project or a branch whose second provider is gone. It ends
   * with a new reading, which takes the line away, so that nobody presses twice
   * and the refusal of a deleted branch stands only where its line stays.
   */
  async function setUsual(
    projectId: string,
    branch: string | null,
  ): Promise<void> {
    const client = core?.terminalClient();
    if (!client) throw new CoreNotReady("disconnected");
    const readAgain = () => feeds().get(projectId)?.lostProvider?.refresh();
    try {
      await prepareOperation("strictness.set", {
        project_id: projectId,
        step: "usual",
        ...(branch === null ? {} : { branch }),
      }).attempt(client);
    } catch (cause) {
      if (isBranchGone(cause)) await readAgain();
      throw cause;
    }
    await readAgain();
  }
  const first = takeNamedRow();
  const [named, setNamed] = createSignal(first?.id);
  // What the last notice was about, told from the other open rows. The next
  // request of the same agent is another wait, so it never has the mark.
  const [marked, setMarked] = createSignal(first);
  /**
   * The owner's next press or key lets the row go: it comes late, or never
   * when it is answered, and a later request can carry the same id.
   */
  const untilInput = (id: string) => {
    const forget = () => {
      window.removeEventListener("pointerdown", forget, true);
      window.removeEventListener("keydown", forget, true);
      setNamed((now) => (now === id ? undefined : now));
    };
    window.addEventListener("pointerdown", forget, true);
    window.addEventListener("keydown", forget, true);
  };
  let unmark: (() => void) | undefined;
  /**
   * The mark stays while the owner reads or answers in the row itself. It
   * goes on the click and not on the press before it: the row can get
   * shorter, and what the owner presses must not move from under them.
   */
  const untilElsewhere = (id: string) => {
    unmark?.();
    const onInput = ({ target }: Event) => {
      const row =
        target instanceof Element
          ? target.closest<HTMLElement>("[data-waiting]")
          : null;
      if (row?.dataset.waiting !== id) unmark?.();
    };
    window.addEventListener("click", onInput, true);
    // After Tab the key comes up on the element it led to.
    window.addEventListener("keyup", onInput, true);
    unmark = () => {
      unmark = undefined;
      window.removeEventListener("click", onInput, true);
      window.removeEventListener("keyup", onInput, true);
      setMarked(undefined);
    };
  };
  if (first) {
    untilInput(first.id);
    untilElsewhere(first.id);
  }
  const [opened, setOpened] = createSignal<ReadonlySet<string>>(
    new Set(first ? [first.id] : []),
  );
  const setOpen = (id: string, open: boolean) =>
    setOpened((known) => {
      const next = new Set(known);
      if (open) next.add(id);
      else next.delete(id);
      return next;
    });
  const [verdicts, setVerdicts] = createSignal<
    ReadonlyMap<string, VerdictOperation>
  >(new Map());

  const stoppedProjects = createMemo(() => {
    const byProject = new Map<string, string[]>();
    for (const work of core?.heldWork?.() ?? []) {
      if (mailWork().some(({ roleId }) => roleId === work.role_id)) continue;
      const roles = byProject.get(work.project_id) ?? [];
      roles.push(
        partyName(work.project_id, { kind: "role", role_id: work.role_id }),
      );
      byProject.set(work.project_id, roles);
    }
    return [...byProject].map(([id, roles]) => ({ id, roles }));
  });
  return {
    ...kinds,
    copyLabels,
    async answerCopyApproval(row: ClaudeCopyApproval, allowed: boolean) {
      const actions = accounts();
      if (!actions) throw new CoreNotReady("disconnected");
      const reader = feeds().get(row.projectId)?.copyApproval;
      try {
        await actions.savePlan({
          project_id: row.projectId,
          revision: row.revision,
          plan: null,
          claude_copy_accounts: allowed ? [...row.accounts] : [],
        });
        if (!allowed)
          setDeclinedCopies((previous) =>
            new Map(previous).set(row.projectId, copyScope(row)),
          );
      } finally {
        reader?.refresh();
      }
    },
    stoppedProjects,
    stoppedMail,
    projectAgents: core?.projectAgents,
    beginCodexStartPress: codexPress.begin,
    refreshCodexStarts: codexStarts.refresh,
    codexRoleName: (projectId: string, roleId: string) =>
      partyName(projectId, { kind: "role", role_id: roleId }),
    codexAccountName: (accountId: string) =>
      core
        ?.accounts()
        ?.list()
        .find(({ id }) => id === accountId)?.label,
    codexTaskName: (projectId: string, taskId: string) =>
      feeds()
        .get(projectId)
        ?.tasks?.read()
        .rows.find(({ id }) => id === taskId)?.title,
    /** The rows of every kind together: what the left panel says. */
    total: createMemo(() =>
      waitingKinds.reduce(
        (sum, kind) => sum + kinds[kind]().rows.length,
        stoppedProjects().length + stoppedMail().length,
      ),
    ),
    /** Whether any list is still on its way, also beside one that failed. */
    loading: createMemo(() =>
      waitingKinds.some((kind) => kinds[kind]().loading),
    ),
    /** `away` without a connection; `failed` while any list did not answer. */
    state: createMemo((): "away" | "loading" | "failed" | "ready" => {
      if (core && !core.terminalClient()) return "away";
      const all = waitingKinds.map((kind) => kinds[kind]());
      if (all.some(({ failed }) => failed.length > 0)) return "failed";
      return all.some(({ loading }) => loading) ? "loading" : "ready";
    }),
    /** Asks again for what did not answer; null for the reads of all projects. */
    retry(projectId: string | null) {
      if (projectId === null) void control()?.rereadApprovals?.();
      else feeds().get(projectId)?.retry();
    },
    control,
    client: () => core?.terminalClient(),
    partyName,
    projectName: (projectId: string) =>
      listedName
        ? listedName(projectId)
        : projects().find((project) => project.id === projectId)?.name,
    /** The key of an open task, where its project's list names it. */
    taskKey: (projectId: string, taskId: string | null) =>
      feeds()
        .get(projectId)
        ?.tasks?.read()
        .rows.find((task) => task.id === taskId)?.key,
    /** The project's open tasks as last read; undefined where it has no list. */
    tasks: (projectId: string) => feeds().get(projectId)?.tasks?.read(),
    asker: (mail: Common_TaskMail) => partyName(mail.project_id, mail.from),
    /** Who left a question unanswered until it went up to the owner. */
    noAnswer(mail: Common_TaskMail): string | undefined {
      if (!raisedToOwner(mail)) return undefined;
      const pm = mail.raised?.pm;
      const name = (who: Common_TaskMail["to"]) =>
        partyName(mail.project_id, who);
      return noAnswer(
        name(mail.to),
        pm && name({ kind: "role", role_id: pm }),
        mail.sent_at,
      );
    },
    reader: (row: UnreadCase) => partyName(row.projectId, row.reader),
    /** The tab of the role that does not read; a session has none. */
    readerTab({ projectId, reader }: UnreadCase): Common_Terminal | undefined {
      if (reader.kind !== "role") return undefined;
      return roleTab(projectId, reader.role_id);
    },
    roleTab,
    seenNotDone,
    setUsual,
    questionRows,
    closedQuestion,
    /** The owner's answer, as the task's own thread sends it (tasks.md 4.2). */
    answer,
    /** The draft of a question that its team no longer holds; null without one. */
    async answerDraft(
      id: string,
      text: string,
      heldShown?: string,
    ): Promise<AnswerKept | null> {
      const mail = answers.mail(id);
      return mail ? answer(mail, text, heldShown) : null;
    },
    /** Whether the row's own panel is open; it stays so over a reconnect. */
    isOpen: (id: string) => opened().has(id),
    setOpen,
    /** The row a notice opened, while its list has it and until `arrived`. */
    arrival(ids: readonly string[]): string | undefined {
      const id = named();
      return id && ids.includes(id) ? id : undefined;
    },
    arrived: () => setNamed(undefined),
    /** The row the last notice opened, until the owner goes on from it. */
    isMarked: (id: string, wait?: string) => {
      const notice = marked();
      return notice?.id === id && notice.wait === wait;
    },
    /** The owner has left the list. */
    unmark: () => unmark?.(),
    /** A notice pressed while the window is open (core-ipc.md 4.9). */
    openRow(address: string) {
      const notice = noticeOf(address);
      if (!notice) return;
      const { id } = notice;
      setOpen(id, true);
      setNamed(id);
      untilInput(id);
      untilElsewhere(id);
      setMarked(notice);
      void codexStarts.refresh();
    },
    drafts,
    answers,
    verdict: (proposalId: string) => verdicts().get(proposalId),
    setVerdict(proposalId: string, operation: VerdictOperation | undefined) {
      setVerdicts((known) => {
        const next = new Map(known);
        if (operation) next.set(proposalId, operation);
        else next.delete(proposalId);
        return next;
      });
    },
    proposalsChanged: (projectId: string) =>
      feeds().get(projectId)?.proposals?.refresh(),
  };
}

export type Waiting = ReturnType<typeof createWaiting>;

export const WaitingContext = createContext<Waiting | null>(null);

export const useWaiting = () => useContext(WaitingContext);
