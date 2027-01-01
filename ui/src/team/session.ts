// The team on screen and what the concept's controls do to it. On demo data
// nothing runs: each action changes the demo copy, adds the line a real
// agent's terminal would show, and leaves a notice for the agent's view. A
// team from the core (S3-T6) sends the owner's task actions to the core
// through its link, and the core's changes come back into the same store.
import { createStore, onCleanup, snapshot } from "solid-js";
import { modelName } from "../clients/model-name";
import type { Common_TaskMail } from "../ipc/wire.generated";
import { appName } from "../i18n/app-name";
import { strings } from "../strings";
import type { RoleChoice } from "./roles";
import { createSprints, type ProjectSprints } from "./sprints";
import type {
  AnswerKept,
  Account,
  Agent,
  AgentState,
  ClientId,
  CloseRecord,
  Party,
  RemovedRole,
  Task,
  TaskMessage,
  TaskOutcome,
  Team,
  TeamChange,
  TeamLink,
  TaskLookupRead,
  TerminalLine,
} from "./team-source";

const text = strings.team;

/** How long a restart or a replacement takes in the concept. */
import type { Common_StrictnessStep } from "../ipc/wire.generated";
export const restartMs = 1600;

/** States in which an agent does not move its task forward. */
export const blockedStates: readonly AgentState[] = [
  "stopped",
  "stuck",
  "no_account",
  "limit",
  "paused",
];

/**
 * Roles the owner may pause from their row: the development lead and the
 * standing roles added by hand. The PM is the owner's channel and never
 * pauses (`PM_ROLE`); task workers come and go with their tasks.
 */
export function canPause(agent: Pick<Agent, "role">): boolean {
  return agent.role === "lead" || agent.role === "standing";
}

/** The lead stays: without it no task reaches a worker. */
export function canRemove(agent: Pick<Agent, "role">): boolean {
  return agent.role === "standing";
}

export function clientModel(agent: Pick<Agent, "client" | "model">): string {
  const name = modelName(agent.model);
  const client = text.clients[agent.client];
  return name !== agent.model && name.startsWith(client)
    ? name
    : text.clientModel(client, name);
}

/** An account whose five-hour or weekly window is used up. */
export function isExhausted(account: Pick<Account, "fiveHour" | "week">) {
  return account.fiveHour >= 100 || account.week >= 100;
}

export interface TeamSession {
  team: Team;
  board?: TeamLink["board"];
  sprints?: ProjectSprints;
  /** Terminal lines already played per agent; reopening does not replay. */
  seen: Map<string, number>;
  agent(id: Party | null): Agent | undefined;
  task(id: string | null): Task | undefined;
  /** A party's display name: an agent's name, or "Вы" for the owner. */
  partyName(id: Party | null): string;
  /** The last thing a control did to the agent, for its status line. */
  notice(agentId: string): string | null;
  toggleRun(agentId: string): void;
  restart(agentId: string): void;
  replace(
    agentId: string,
    client: ClientId,
    model: string,
    effort?: string,
  ): void;
  setModel(agentId: string, model: string, effort?: string): void;
  setAccount(agentId: string, account: string): void;
  send(agentId: string, message: string): void;
  /** Roles taken out of the team, the latest last; their history stays. */
  removed(): readonly RemovedRole[];
  /** The last thing a role control did, for the roster's status line. */
  rosterNotice(): string;
  /**
   * Add a standing role: it starts, then works. A role removed earlier under
   * the same name comes back with its history. Returns the role's agent id.
   */
  addRole(role: RoleChoice): string;
  pauseRole(agentId: string): void;
  /** Off pause on `account`, then starting and working again. */
  resumeRole(agentId: string, account: string | null): void;
  removeRole(agentId: string): void;
  /** The team comes from the core (`Team.live`). */
  live: boolean;
  /**
   * Read a task's whole record when it opens; the demo has it already. With
   * `message`, the thread reaches back to that message.
   */
  openTask(
    taskId: string,
    message?: string,
    didRead?: (found: boolean) => void,
  ): void;
  /**
   * The open page shows the task now; the returned function says that it no
   * longer does (`TeamLink.show`). The demo has nothing to read again.
   */
  showTask(taskId: string): () => void;
  /**
   * A task the team does not hold yet, read by key: true once it does,
   * false when the core has no such task; rejects when the read was
   * refused on a live connection. The demo holds every task it has.
   */
  findTask(taskId: string, read?: TaskLookupRead): Promise<boolean>;
  /** A report's text, to read on tap; null when it is not kept. */
  report(reportId: string): Promise<string | null>;
  /**
   * The owner's answer to a question an agent put to them; null when the team
   * no longer holds the question and nothing was sent.
   */
  answer(
    questionId: string,
    text: string,
    heldShown?: string,
  ): Promise<AnswerKept | null>;
  /** The question as the core gave it; the demo has none. */
  questionMail(questionId: string): Common_TaskMail | undefined;
  retryQuestions?: TeamLink["retryQuestions"];
  /** A note from the owner to the task's holder. */
  write(taskId: string, text: string): Promise<void>;
  closeTask(
    taskId: string,
    outcome: TaskOutcome,
    note: string,
    supersededBy: string | null,
  ): Promise<void>;
  reopenTask(taskId: string, why: string, regression: boolean): Promise<void>;
  /** Absent where the session's source sets no step of a task. */
  setTaskStrictness?(
    taskId: string,
    step: Exclude<Common_StrictnessStep, "own"> | null,
  ): Promise<void>;
  recallTask(
    taskId: string,
    why: string,
    review?: { assignmentId: string; splitRound: boolean },
  ): Promise<void>;
}

type SessionState = Team & { removed: RemovedRole[]; rosterNotice: string };

function sameName(a: string, b: string): boolean {
  const key = (value: string) => value.trim().toLocaleLowerCase(strings.locale);
  return key(a) === key(b);
}

/**
 * One project's team on screen. A restart still pending ends with the owner
 * it is created under; `project-team.ts` gives each project's session a root
 * of its own, so it lasts while the source returns the same team.
 */
export function createTeamSession(
  initial: Team,
  link: TeamLink | null = null,
): TeamSession {
  const [team, setTeam] = createStore<SessionState>({
    ...initial,
    removed: [],
    rosterNotice: "",
  });
  const sprints = link?.sprints && createSprints(link.sprints);
  // The core's changes, for as long as the session lives.
  if (link) {
    const stop = link.watch((change) => {
      if (change.kind === "sprintsChanged") sprints?.invalidate();
      else setTeam((draft) => apply(draft, change));
    });
    onCleanup(stop);
  }
  const [notices, setNotices] = createStore<Record<string, string>>({});
  /** What a stopped or restarting agent goes back to. */
  const resumeTo = new Map<string, AgentState>();
  const timers = new Set<ReturnType<typeof setTimeout>>();

  onCleanup(() => {
    for (const timer of timers) clearTimeout(timer);
    timers.clear();
  });

  const later = (run: () => void) => {
    const timer = setTimeout(() => {
      timers.delete(timer);
      run();
    }, restartMs);
    timers.add(timer);
  };

  const find = (id: Party | null) =>
    id ? team.agents.find((agent) => agent.id === id) : undefined;

  /** An agent on the team or a removed role, so its history still opens. */
  const findAny = (id: Party | null) =>
    find(id) ??
    (id
      ? team.removed.find((entry) => entry.agent.id === id)?.agent
      : undefined);

  const findAccount = (name: string | null) =>
    name === null
      ? undefined
      : team.accounts.find((account) => account.name === name);

  const update = (agentId: string, change: (agent: Agent) => void) =>
    setTeam((draft) => {
      const agent = draft.agents.find((item) => item.id === agentId);
      if (agent) change(agent);
    });

  const print = (agentId: string, ...lines: TerminalLine[]) =>
    update(agentId, (agent) => {
      agent.terminal.push(...lines);
    });

  const tell = (agentId: string, notice: string) =>
    setNotices((draft) => {
      draft[agentId] = notice;
    });

  /** The state an agent works in once it runs again. */
  const runningState = (agent: Agent): AgentState => {
    if (agent.account === null) return "no_account";
    // A restart does not bring back a spent limit; another account does.
    const account = findAccount(agent.account);
    if (account && isExhausted(account)) return "limit";
    const saved = resumeTo.get(agent.id);
    if (saved && !blockedStates.includes(saved)) return saved;
    // A standing role works its area all the time, with or without a task.
    if (agent.role === "standing") return "working";
    if (!agent.taskId) return "idle";
    return agent.role === "reviewer" ? "reviewing" : "working";
  };

  /**
   * Restarting, then running again after `restartMs`: the terminal shows
   * `done`, and `notice`, if given, replaces the one that said it restarts.
   * An agent whose account is spent stops at its limit instead.
   */
  const relaunch = (
    agentId: string,
    done: string,
    notice: ((name: string) => string) | null,
  ) => {
    update(agentId, (agent) => {
      agent.state = "restarting";
      agent.stateMinutes = null;
    });
    later(() => {
      const agent = find(agentId);
      if (!agent || agent.state !== "restarting") return;
      const next = runningState(agent);
      const account = findAccount(agent.account);
      const reset = account?.reset ?? null;
      update(agentId, (draft) => {
        draft.state = next;
        draft.limitReset = next === "limit" ? reset : null;
      });
      resumeTo.delete(agentId);
      if (next === "limit" && agent.account) {
        print(agentId, {
          kind: "err",
          text: text.events.limit(agent.account, reset),
        });
        tell(agentId, text.done.limit(agent.name, agent.account));
      } else if (next === "no_account") {
        print(agentId, { kind: "err", text: text.events.noAccount });
        tell(agentId, text.done.noAccount(agent.name));
      } else {
        print(agentId, { kind: "ok", text: done });
        if (notice) tell(agentId, notice(agent.name));
      }
    });
  };

  const announce = (notice: string) =>
    setTeam((draft) => {
      draft.rosterNotice = notice;
    });

  /** A role starting: after `restartMs` it works, unless a control moved it on. */
  const start = (agentId: string) => {
    update(agentId, (agent) => {
      agent.state = "starting";
      agent.stateMinutes = null;
      agent.limitReset = null;
    });
    later(() => {
      const agent = find(agentId);
      if (!agent || agent.state !== "starting") return;
      const next = runningState(agent);
      const reset = findAccount(agent.account)?.reset ?? null;
      update(agentId, (draft) => {
        draft.state = next;
        draft.limitReset = next === "limit" ? reset : null;
      });
      if (next === "limit" && agent.account) {
        print(agentId, {
          kind: "err",
          text: text.events.limit(agent.account, reset),
        });
        tell(agentId, text.done.limit(agent.name, agent.account));
        return;
      }
      print(agentId, { kind: "ok", text: text.events.started });
      tell(agentId, text.done.roleStarted(agent.name));
      announce(text.done.roleStarted(agent.name));
    });
  };

  let nextRole = 1;
  const newRoleId = () => {
    let id = `role-${String(nextRole++)}`;
    while (findAny(id)) id = `role-${String(nextRole++)}`;
    return id;
  };

  const changeTask = (taskId: string, change: (task: Task) => void) =>
    setTeam((draft) => {
      const task = draft.tasks.find((item) => item.id === taskId);
      if (task) change(task);
    });

  return {
    team,
    board: link?.board,
    sprints,
    seen: new Map(),
    agent: findAny,
    task: (id) => (id ? team.tasks.find((task) => task.id === id) : undefined),
    partyName: (id) =>
      id === "owner"
        ? text.owner
        : id === "core"
          ? appName
          : (findAny(id)?.name ??
            (id ? team.names?.[id] : undefined) ??
            text.unknownAgent),
    notice: (agentId) => notices[agentId] ?? null,
    live: Boolean(initial.live),

    openTask(taskId, message, didRead) {
      link?.open(taskId, message, didRead);
    },

    showTask: (taskId) => link?.show?.(taskId) ?? (() => undefined),

    findTask(taskId, read) {
      return link ? link.find(taskId, read) : Promise.resolve(false);
    },

    report(reportId) {
      return link ? link.report(reportId) : Promise.resolve(demoReport);
    },

    questionMail: (questionId) => link?.question(questionId),
    retryQuestions: link?.retryQuestions,

    async answer(questionId, message, heldShown) {
      const body = message.trim();
      const question = team.questions?.find((item) => item.id === questionId);
      if (!body || !question) return null;
      if (link) {
        const kept = await link.answer(question, body, heldShown);
        setTeam((draft) => {
          draft.questions = (draft.questions ?? []).filter(
            (item) => item.id !== questionId,
          );
        });
        return kept;
      }
      setTeam((draft) => {
        draft.questions = (draft.questions ?? []).filter(
          (item) => item.id !== questionId,
        );
        const task = draft.tasks.find((item) => item.id === question.taskId);
        if (!task) return;
        const asked = task.messages.find((item) => item.id === questionId);
        if (asked) {
          asked.answered = true;
          if (asked.delivery) asked.delivery.state = "acked";
        }
        task.messages.push({
          id: `${questionId}-answer`,
          at: text.now(),
          from: "owner",
          to: question.from,
          kind: "answer",
          text: body,
          delivery: { state: "delivered", reach: "on_read" },
        });
        const open = (draft.questions ?? []).some(
          (item) => item.taskId === task.id,
        );
        if (task.status === "owner" && !open) task.status = "waiting";
        task.updatedMinutes = 0;
      });
      return "sent";
    },

    async write(taskId, message) {
      const body = message.trim();
      const task = team.tasks.find((item) => item.id === taskId);
      if (!body || !task?.holder) return;
      if (link) {
        await link.write(taskId, body);
        return;
      }
      const holder = find(task.holder);
      const reach: NonNullable<TaskMessage["delivery"]>["reach"] =
        holder && blockedStates.includes(holder.state) ? "stopped" : "on_read";
      changeTask(taskId, (draft) => {
        draft.messages.push({
          id: `owner-${String(draft.messages.length + 1)}`,
          at: text.now(),
          from: "owner",
          to: task.holder ?? "",
          kind: "note",
          text: body,
          delivery: { state: "queued", reach },
        });
      });
    },

    async closeTask(taskId, outcome, note, supersededBy) {
      if (link) {
        await link.close(taskId, outcome, note, supersededBy);
        return;
      }
      changeTask(taskId, (draft) => {
        draft.handoffs.push({
          at: text.now(),
          from: "owner",
          to: null,
          step: draft.step,
          kind: "close",
          note: note.trim() || text.task.outcome[outcome],
        });
        draft.status = outcome === "merged" ? "merged" : "closed";
        draft.outcome = outcome;
        draft.holder = null;
        draft.close = demoClose(outcome, note, supersededBy);
        draft.updatedMinutes = 0;
      });
    },

    setTaskStrictness: link?.setStrictness
      ? (taskId, step) =>
          link.setStrictness?.(taskId, step) ?? Promise.resolve()
      : undefined,

    async reopenTask(taskId, why, regression) {
      if (link) {
        await link.reopen(taskId, why, regression);
        return;
      }
      changeTask(taskId, (draft) => {
        const lead = [...draft.handoffs]
          .reverse()
          .find((handoff) => handoff.step === "lead" && handoff.to);
        draft.holder = lead?.to ?? null;
        draft.step = lead ? "lead" : "pm";
        draft.status = "waiting";
        draft.close = null;
        draft.outcome = null;
        draft.handoffs.push({
          at: text.now(),
          from: "owner",
          to: draft.holder,
          step: draft.step,
          kind: "reopen",
          note: why.trim(),
        });
        draft.updatedMinutes = 0;
        if (regression && draft.rounds) draft.rounds.used = 0;
      });
    },

    async recallTask(taskId, why, review) {
      if (link) {
        await link.recall(taskId, why, review);
        return;
      }
      if (review) return;
      changeTask(taskId, (draft) => {
        const given = [...draft.handoffs]
          .reverse()
          .find(
            (handoff) =>
              handoff.to === draft.holder && handoff.kind === "assign",
          );
        const back = given?.from ?? null;
        draft.handoffs.push({
          at: text.now(),
          from: draft.holder ?? "owner",
          to: back,
          step: given ? previousStep(given.step) : draft.step,
          kind: "recall",
          note: why.trim(),
        });
        draft.holder = back;
        draft.step = given ? previousStep(given.step) : draft.step;
        draft.status = "waiting";
        draft.holderEnded = null;
        draft.holderStop = null;
        draft.holderWarning = null;
        draft.updatedMinutes = 0;
      });
    },

    toggleRun(agentId) {
      const agent = find(agentId);
      if (!agent) return;
      if (agent.state === "stopped") {
        print(agentId, { kind: "dim", text: text.events.start });
        relaunch(agentId, text.events.resumed, text.done.started);
        tell(agentId, text.done.start(agent.name));
        return;
      }
      if (agent.state !== "restarting") resumeTo.set(agentId, agent.state);
      update(agentId, (draft) => {
        draft.state = "stopped";
        draft.stateMinutes = null;
      });
      print(
        agentId,
        { kind: "dim", text: "^C" },
        { kind: "warn", text: text.events.stop },
      );
      tell(agentId, text.done.stop(agent.name));
    },

    restart(agentId) {
      const agent = find(agentId);
      if (!agent) return;
      if (agent.state !== "restarting" && agent.state !== "stopped")
        resumeTo.set(agentId, agent.state);
      print(agentId, { kind: "dim", text: text.events.restart });
      relaunch(agentId, text.events.resumed, text.done.restarted);
      tell(agentId, text.done.restart(agent.name));
    },

    replace(agentId, client, model, effort) {
      const agent = find(agentId);
      if (!agent) return;
      const before = clientModel(agent);
      const after = clientModel({ client, model });
      const ofClient = team.accounts.filter((item) => item.client === client);
      const account =
        agent.client === client
          ? agent.account
          : ((ofClient.find((item) => !isExhausted(item)) ?? ofClient[0])
              ?.name ?? null);
      resumeTo.delete(agentId);
      update(agentId, (draft) => {
        draft.client = client;
        draft.model = model;
        draft.effort = effort || undefined;
        draft.account = account;
      });
      const taskId = agent.taskId;
      if (taskId)
        setTeam((draft) => {
          const task = draft.tasks.find((item) => item.id === taskId);
          if (task && task.holder === agentId)
            task.handoffs.push({
              at: text.now(),
              from: agentId,
              to: agentId,
              step: task.step,
              kind: "replace",
              note: text.task.replaced(before, after),
            });
        });
      print(agentId, {
        kind: "warn",
        text: text.events.replace(before, after),
      });
      relaunch(agentId, text.events.replaced, null);
      tell(agentId, text.done.replace(agent.name, before, after));
    },

    setModel(agentId, model, effort) {
      const agent = find(agentId);
      if (!agent) return;
      const effortChanged =
        effort !== undefined && (agent.effort ?? "") !== effort;
      if (agent.model === model && !effortChanged) return;
      print(agentId, {
        kind: "dim",
        text: text.events.model(modelName(agent.model), modelName(model)),
      });
      update(agentId, (draft) => {
        draft.model = model;
        if (effortChanged) draft.effort = effort || undefined;
      });
      tell(agentId, text.done.model(agent.name, modelName(model)));
    },

    setAccount(agentId, account) {
      const agent = find(agentId);
      if (!agent || agent.account === account) return;
      print(agentId, {
        kind: "dim",
        text: text.events.account(agent.account ?? text.noAccount, account),
      });
      update(agentId, (draft) => {
        draft.account = account;
      });
      tell(agentId, text.done.account(agent.name, account));
      if (agent.state !== "stopped")
        relaunch(agentId, text.events.resumed, null);
    },

    send(agentId, message) {
      const agent = find(agentId);
      const body = message.trim();
      if (!agent || !body) return;
      update(agentId, (draft) => {
        draft.dialogue.push({
          at: text.now(),
          from: "owner",
          to: agentId,
          text: body,
        });
      });
      print(agentId, { kind: "dim", text: text.events.message(body) });
      tell(
        agentId,
        blockedStates.includes(agent.state) ||
          agent.state === "restarting" ||
          agent.state === "starting"
          ? text.done.queued(agent.name)
          : text.done.sent(agent.name),
      );
    },

    removed: () => team.removed,
    rosterNotice: () => team.rosterNotice,

    addRole(role) {
      const at = text.now();
      const instruction = role.instruction.trim();
      const first: TerminalLine[] = [
        { kind: "dim", text: text.events.roleStart(clientModel(role)) },
      ];
      const asked = instruction
        ? [{ at, from: "owner", to: "", text: instruction }]
        : [];
      const back = team.removed.find((entry) =>
        sameName(entry.agent.name, role.name),
      );
      const id = back ? back.agent.id : newRoleId();
      const agent: Agent = back
        ? {
            ...snapshot(back.agent),
            terminal: [
              ...snapshot(back.agent).terminal,
              { kind: "dim", text: text.events.roleBack },
              ...first,
            ],
          }
        : {
            id,
            name: role.name,
            role: "standing",
            client: role.client,
            model: role.model,
            account: role.account,
            state: "starting",
            stateMinutes: null,
            limitReset: null,
            taskId: null,
            activity: "",
            cwd: team.agents[0]?.cwd ?? "",
            terminal: first,
            dialogue: [],
          };
      agent.client = role.client;
      agent.model = role.model;
      agent.effort = role.effort;
      agent.account = role.account;
      agent.state = "starting";
      // The roster shows what the role keeps doing; the first task is a message.
      agent.activity = text.roleForm.areaHints[role.area];
      if (role.area === "other") agent.activity = text.roles.standing;
      agent.standing = {
        source: "agent",
        area: role.area,
        reason: role.reason,
      };
      agent.pausedAt = undefined;
      agent.dialogue = [
        ...agent.dialogue,
        ...asked.map((entry) => ({ ...entry, to: id })),
      ];
      setTeam((draft) => {
        draft.removed = draft.removed.filter((entry) => entry.agent.id !== id);
        draft.agents.push(agent);
      });
      tell(id, text.done.roleAdded(role.name));
      announce(text.done.roleAdded(role.name));
      start(id);
      return id;
    },

    pauseRole(agentId) {
      const agent = find(agentId);
      if (!agent || !canPause(agent) || agent.state === "paused") return;
      resumeTo.delete(agentId);
      update(agentId, (draft) => {
        draft.state = "paused";
        draft.stateMinutes = null;
        draft.limitReset = null;
        draft.pausedAt = text.now();
      });
      print(agentId, { kind: "warn", text: text.events.rolePause });
      tell(agentId, text.done.rolePaused(agent.name));
      announce(text.done.rolePaused(agent.name));
    },

    resumeRole(agentId, account) {
      const agent = find(agentId);
      if (!agent || agent.state !== "paused") return;
      update(agentId, (draft) => {
        if (account !== null) draft.account = account;
        draft.pausedAt = undefined;
      });
      print(agentId, { kind: "dim", text: text.events.roleResume });
      tell(agentId, text.done.roleResumed(agent.name));
      announce(text.done.roleResumed(agent.name));
      start(agentId);
    },

    removeRole(agentId) {
      const agent = find(agentId);
      if (!agent || !canRemove(agent)) return;
      resumeTo.delete(agentId);
      print(agentId, { kind: "warn", text: text.events.roleRemove });
      const kept = snapshot(agent);
      const removedAt = text.now();
      setTeam((draft) => {
        draft.agents = draft.agents.filter((item) => item.id !== agentId);
        draft.removed.push({
          agent: { ...kept, state: "stopped", stateMinutes: null },
          removedAt,
        });
      });
      announce(text.done.roleRemoved(agent.name));
    },
  };
}

/** The report a demo review links to. */
const demoReport =
  "Отчёт ревью хранится в журнале задачи. На демо-данных его текста нет.";

/** The step a recalled task goes back to: the one that handed it on. */
function previousStep(step: Task["step"]): Task["step"] {
  switch (step) {
    case "worker":
    case "review":
      return "lead";
    case "merge":
      return "lead";
    default:
      return "pm";
  }
}

/** A demo close: the concept has no receipts, so nearly all is missing. */
function demoClose(
  outcome: TaskOutcome,
  note: string,
  supersededBy: string | null,
): CloseRecord {
  return {
    outcome,
    at: text.now(),
    by: "owner",
    supersededBy,
    note: note.trim() || null,
    gate: null,
    firstGate: null,
    reviews: null,
    verdict: null,
    accepted: null,
    serious: null,
    findings: null,
    rollback: null,
    commits: null,
    size: null,
    typed: [],
    missing: [
      "gate",
      "first_gate",
      "reviews",
      "verdict",
      "accepted",
      "serious",
      "findings",
      "rollback",
      "commits",
      "size",
    ],
  };
}

/** What a board row says of a task, without the parts of its record. */
function rowFields(task: Task): Partial<Task> {
  return {
    title: task.title,
    recordId: task.recordId,
    parentId: task.parentId,
    board: task.board,
    commentCount: task.commentCount,
    step: task.step,
    status: task.status,
    holder: task.holder,
    branch: task.branch,
    updatedMinutes: task.updatedMinutes,
    rounds: task.rounds,
    stackedOn: task.stackedOn,
    outcome: task.outcome,
    offers: task.offers,
    ci: task.ci,
    ciReason: task.ciReason,
    ciStanding: task.ciStanding,
    notDone: task.notDone,
    // Known only from a journal row or a read; a row without it keeps it.
    ...(task.holderEnded === undefined
      ? {}
      : { holderEnded: task.holderEnded, holderStop: task.holderStop }),
    ...(task.holderWarning === undefined
      ? {}
      : { holderWarning: task.holderWarning }),
  };
}

/** A change from the core, applied to the team in the store. */
function apply(
  draft: SessionState,
  change: Exclude<TeamChange, { kind: "sprintsChanged" }>,
) {
  switch (change.kind) {
    case "task": {
      const index = draft.tasks.findIndex((task) => task.id === change.task.id);
      const known = draft.tasks[index];
      if (!known) draft.tasks.unshift(change.task);
      // A row's change keeps the parts read for an open task until they are
      // read again.
      else if (change.task.partial && !known.partial)
        Object.assign(known, rowFields(change.task));
      else draft.tasks[index] = change.task;
      return;
    }
    case "questions":
      draft.questions = change.questions;
      draft.questionsFailed = false;
      return;
    case "questionsFailed":
      draft.questionsFailed = true;
      return;
    case "names":
      draft.names = change.names;
      if (change.roles !== undefined) draft.roles = change.roles;
      if (change.boardRoles) draft.boardRoles = change.boardRoles;
      return;
    case "ready":
      draft.ready = change.ready;
      return;
  }
}
