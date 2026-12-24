// ADE-441: what waits for the owner in two team projects and one with a
// single agent, for the fake core of control-core.ts. Every row has its own
// time, so «oldest first» has one right answer.
import type {
  Common_ControlApproval,
  Common_TaskDetail,
  Common_TaskMail,
  Common_TaskMergeCheck,
  Common_Terminal,
  Owner_pages_proposal,
} from "../../src/ipc/wire.generated";
import {
  ago,
  agentTerminal,
  leadRole,
  mainAccount,
  project,
  singleId,
  singleProject,
  teamId,
  teamProject,
  tenPending,
  terminals,
  workerRole,
  workerTerminal,
  type WaitingFixture,
} from "./control-core";

const uuid = (n: number) =>
  `01a254bc-f780-7041-8041-${String(n).padStart(11, "0")}0`;

export const storeId = uuid(1);
export const oldProposal = uuid(10);
export const newProposal = uuid(11);
export const singleProposal = uuid(12);
export const oldQuestion = uuid(20);
export const newQuestion = uuid(21);
export const readyTask = uuid(30);
export const pendingTask = uuid(31);
export const stalledTask = uuid(32);
export const heldTask = uuid(33);
export const watchedTask = uuid(34);
export const mergedTask = uuid(35);

/** Longer than a phone's screen is wide, so its rows wrap. */
export const longProject =
  "Личный кабинет покупателя и программа лояльности розничной сети";

const storeProject = project(storeId, "store", longProject, "team");

export const longTitle =
  "Перенести расчёт комиссии платёжного шлюза в отдельную службу и согласовать порядок отключения прежнего расчёта для всех магазинов, которые принимают оплату в нескольких валютах одновременно";

function proposal(
  id: string,
  projectId: string,
  title: string,
  minutes: number,
): Owner_pages_proposal {
  return {
    id,
    project_id: projectId,
    title,
    area: "product",
    asked_by: { role_id: leadRole, label: "Лид" },
    created_at: ago(minutes),
    state: "open",
    current_round: {
      number: 1,
      submitted_at: ago(minutes),
      description:
        "Нужен ваш выбор, чтобы продолжить работу. Оба варианта готовы.",
      options: [
        { id: "yes", label: "Согласен" },
        { id: "rework", label: "Доработать", action: "rework" },
      ],
      links: [],
      media: [],
      verdict: null,
    },
  };
}

function question(
  id: string,
  projectId: string,
  text: string,
  minutes: number,
): Common_TaskMail {
  return {
    id,
    project_id: projectId,
    task_id: null,
    origin: { installation_id: uuid(2) },
    from: { kind: "role", role_id: workerRole },
    to: { kind: "owner" },
    kind: "question",
    notice: null,
    text,
    reply_to: null,
    sent_at: ago(minutes),
    delivery: {
      state: "queued",
      reach: "owner",
      deliveries: 0,
      delivered_at: null,
      acked_at: null,
      nudge: null,
      failed: null,
    },
  };
}

const base = "a".repeat(40);
const head = "b".repeat(40);

function mergeTask(id: string, key: string, title: string): Common_TaskDetail {
  return {
    id,
    project_id: teamId,
    key,
    title,
    kind: "implementation",
    state: "open",
    step: "merge",
    status: "working",
    board: {
      status: "in_progress",
      position: 1024,
      assignees: [],
      labels: [],
      sprint_id: null,
      archived_at: null,
    },
    holder: {
      holder: { kind: "role", role_id: leadRole },
      purpose: "lead",
      assignment_id: uuid(3),
    },
    parent_id: null,
    worktree_id: null,
    branch: `task-${key.toLowerCase()}`,
    head,
    report_id: null,
    stacked_on: null,
    review: null,
    ci: "passed",
    outcome: null,
    created_at: ago(300),
    updated_at: ago(35),
    body: title,
    words: [],
    max_review_rounds: 2,
    created_by: { kind: "owner" },
    assignments: [],
    reviews: [],
    verifications: [],
    findings: [],
    same_maker: [],
    checks: [],
    merge: null,
    close: null,
    earlier_closes: [],
  };
}

function mergeCheck(id: string, ready: boolean): Common_TaskMergeCheck {
  return {
    project_id: teamId,
    target: "main",
    target_head: base,
    integration_head: head,
    ready,
    items: [
      {
        name: "ci_passed",
        state: ready ? "pass" : "fail",
        reason: ready ? null : "missing",
        evidence: {},
      },
    ],
    members: [
      {
        task_id: id,
        subject: { kind: "commit", base, head },
        items: [],
        covered_by: [],
        commits: [],
      },
    ],
    at: ago(1),
  };
}

/** A task whose checks stand as `ci` says. */
const ciTask = (
  id: string,
  key: string,
  title: string,
  ci: Pick<Common_TaskDetail, "ci" | "ci_standing" | "ci_told">,
): Common_TaskDetail => ({
  ...mergeTask(id, key, title),
  step: "lead",
  ...ci,
});

const runLink = (id: number) =>
  `https://github.com/example/payments/actions/runs/${String(id)}`;

/** The single project's agent writes in the dialogue and asks to run a command. */
const asking = (terminal: Common_Terminal): Common_Terminal =>
  terminal.id === agentTerminal && terminal.agent
    ? {
        ...terminal,
        agent: {
          ...terminal.agent,
          state: "waiting_approval",
          state_since: ago(8),
          notes: ["managed_dialogue"],
        },
      }
    : terminal;

/** The worker's tab, stopped at a limit with no account to move to. */
function blockedMove(): Common_Terminal[] {
  return terminals.map(asking).map((terminal) =>
    terminal.id === workerTerminal
      ? {
          ...terminal,
          account_move_blocked: {
            block_id: uuid(4),
            terminal_id: workerTerminal,
            role_id: workerRole,
            client: "claude_code",
            from_account_id: mainAccount,
            evidence: {
              signal: "claude_stop_failure_rate_limit",
              detail: "Limit reached",
              reading: null,
            },
            skipped: [],
            created_at: ago(50),
          },
        }
      : terminal,
  );
}

const empty: WaitingFixture = {
  projects: [teamProject, storeProject, singleProject],
  terminals,
  proposals: [],
  questions: [],
  tasks: [],
  checks: {},
  permissions: {},
  failing: [],
};

/** Nothing waits in any project. */
export const nothingWaits = () => ({
  waiting: structuredClone(empty),
  approvals: [] as Common_ControlApproval[],
});

/** One or two rows of every kind, over all three projects. */
export const everythingWaits = () => ({
  waiting: structuredClone<WaitingFixture>({
    ...empty,
    terminals: blockedMove(),
    // The newest comes first here, as the core lists them.
    proposals: [
      proposal(newProposal, teamId, "Новый экран оплаты", 20),
      proposal(singleProposal, singleId, "Адрес для сайта", 45),
      proposal(oldProposal, storeId, "Порядок приёмки на складе", 90),
    ],
    questions: [
      question(newQuestion, teamId, "Какой срок возврата указать?", 15),
      question(oldQuestion, storeId, "Нужна ли печать накладных?", 70),
    ],
    tasks: [
      mergeTask(readyTask, "PAY-7", "Проверка срока карты"),
      mergeTask(pendingTask, "PAY-8", "Журнал возвратов"),
    ],
    checks: {
      [readyTask]: mergeCheck(readyTask, true),
      [pendingTask]: mergeCheck(pendingTask, false),
    },
    permissions: {
      [agentTerminal]: {
        request_id: "request-1",
        tool: "Bash",
        input: '{"command":"npm run build -- --mode production"}',
        can_allow: true,
      },
    },
  }),
  approvals: tenPending().slice(0, 1),
});

/** The proposals of one project and every approval cannot be read. */
export const sourceFails = () => {
  const setup = everythingWaits();
  setup.waiting.failing = [
    `proposal.list:${storeId}`,
    "control.approval.list:undefined",
  ];
  return setup;
};

/** One proposal with a title longer than a phone's screen is wide. */
export const longTitleWaits = () => {
  const setup = nothingWaits();
  setup.waiting.proposals = [proposal(oldProposal, teamId, longTitle, 30)];
  return setup;
};

/** The only list that has something to say was refused. */
export const nothingKnown = () => {
  const setup = nothingWaits();
  setup.waiting.failing = [`proposal.list:${storeId}`];
  return setup;
};

/** `count` approvals and nothing else, the oldest first, of the projects in turn. */
export const approvalsWait = (count: number, projects = [teamId, singleId]) => {
  const setup = nothingWaits();
  setup.approvals = tenPending()
    .slice(0, count)
    .reverse()
    .map((item, index) => ({
      ...item,
      project_id: projects[index % projects.length]!,
    }));
  return setup;
};

/**
 * A plain terminal stands first in both projects, so a project opened without
 * a word about the tab shows that one.
 */
export const besideOtherTabs = () => {
  const setup = everythingWaits();
  const others = [teamId, singleId].map((projectId, index): Common_Terminal => {
    const { agent: _agent, ...plain } = structuredClone(terminals[0]!);
    return {
      ...plain,
      id: uuid(40 + index),
      project_id: projectId,
      shell: { program: "/usr/bin/fish", args: [] },
      title: "fish",
      title_user: null,
      accounts: [],
    };
  });
  setup.waiting.terminals = [
    ...others,
    ...setup.waiting.terminals.map((item) => ({ ...item, position: 1 })),
  ];
  return setup;
};

/**
 * CI nobody looks at: a check that stands still, written by a role that does
 * not run, and a run that this owner can approve. The third task is red, and
 * its author runs, so it waits for the author.
 */
export const ciWaits = () => {
  const setup = nothingWaits();
  setup.waiting.tasks = [
    ciTask(stalledTask, "PAY-9", "Возврат на закрытую карту", {
      ci: "running",
      ci_told: [leadRole],
      ci_standing: {
        state: "not_started",
        check: "gate",
        since: ago(95),
        url: runLink(41),
      },
    }),
    ciTask(heldTask, "PAY-10", "Выгрузка сверки в банк", {
      ci: "missing",
      ci_standing: {
        state: "approval",
        check: "deploy",
        since: ago(40),
        url: runLink(42),
        can_approve: true,
      },
    }),
    ciTask(watchedTask, "PAY-11", "Округление комиссии", {
      ci: "failed",
      ci_told: [workerRole, leadRole],
    }),
  ];
  return setup;
};

/** A task that is merged, and what its return named as not done. */
export const partsLeftOut = () => {
  const setup = nothingWaits();
  setup.waiting.notDone = true;
  setup.waiting.tasks = [
    {
      ...mergeTask(mergedTask, "PAY-12", "Поиск по платежам"),
      state: "closed",
      status: "closed",
      outcome: "merged",
      holder: null,
      board: {
        status: "done",
        position: 1024,
        assignees: [],
        labels: [],
        sprint_id: null,
        archived_at: null,
      },
      not_done: {
        items: [
          "Выгрузка найденного в таблицу: нужен доступ к хранилищу файлов, а его дают отдельно",
          "Фильтр по валюте: в базе нет индекса, поиск шёл бы около минуты",
          "Печать списка: её нет в макете",
        ],
        assignment_id: uuid(36),
        at: ago(25),
      },
    },
  ];
  return setup;
};

/** GitHub stopped answering after the check was found to stand still. */
export const stallUnanswered = () => {
  const setup = ciWaits();
  setup.waiting.tasks = setup.waiting.tasks
    .filter(({ id }) => id === stalledTask)
    .map((task) => ({ ...task, ci: "unavailable" }));
  return setup;
};
