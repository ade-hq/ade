// ADE-167: a fake desktop core for the window of control.md section 10. It
// answers the reads the window makes, keeps approvals, consents, sessions,
// roles and projects in the page, publishes the events the real core does
// after each change, and records every control request in
// `window.ADE_CONTROL_REQUESTS`. Times are relative to when the fixture was
// built, in UTC.
import type { Page } from "@playwright/test";
import type { Args, Result } from "../../src/ipc/wire";
import type {
  Common_Account,
  Common_ConfirmFullLimit,
  Common_ConfirmUnknownLimit,
  Common_AccountClientInfo,
  Common_AccountMove,
  Common_AdapterHandoverFile,
  Common_AdapterRole,
  Common_ControlApproval,
  Common_ControlApprovalLetter,
  Common_ControlConsent,
  Common_ControlSession,
  Common_PaidElsewhere,
  Common_Project,
  Common_RoleProfileInput,
  Common_RoleRecovery,
  Common_TaskDetail,
  Common_TaskEvent,
  Common_LettersHeld,
  Common_TaskMail,
  Common_TaskMailKept,
  Common_TaskMergeCheck,
  Common_Terminal,
  Common_Worktree,
  Owner_pages_decision,
  Owner_pages_proposal,
} from "../../src/ipc/wire.generated";
import { addCoreBridge, type FixtureBuild } from "./core-build";

export const epoch = "01a254bc-f780-7000-8000-5eed00000000";
export const teamId = "01a254bc-f780-7001-8001-5eed00000001";
export const singleId = "01a254bc-f780-7001-8001-5eed00000002";
export const workerTerminal = "01a254bc-f780-7002-8002-5eed00000003";
export const agentTerminal = "01a254bc-f780-7002-8002-5eed00000004";
export const workerRole = "01a254bc-f780-7003-8003-5eed00000005";
export const agentRole = "01a254bc-f780-7003-8003-5eed00000006";
export const leadRole = "01a254bc-f780-7003-8003-5eed00000007";
export const mainAccount = "01a254bc-f780-7004-8004-5eed00000008";
export const nightAccount = "01a254bc-f780-7004-8004-5eed00000009";
export const keyAccount = "01a254bc-f780-7004-8004-5eed0000000a";
export const spareAccount = "01a254bc-f780-7004-8004-5eed0000000b";

const minute = 60_000;
const started = Date.now();
export const ago = (minutes: number) =>
  new Date(started - minutes * minute).toISOString();
export const ahead = (minutes: number) =>
  new Date(started + minutes * minute).toISOString();

export function project(
  id: string,
  key: string,
  name: string,
  mode: "single" | "team",
): Common_Project {
  return {
    id,
    key,
    name,
    path: `/projects/${key}`,
    canonical_path: `/projects/${key}`,
    common_dir: `/projects/${key}/.git`,
    default_branch: "main",
    state: "ok",
    agent_mode: mode,
    terminal_history_lines: 1000,
    summary: {
      worktrees: {
        total: 1,
        sibling: 0,
        external: 0,
        missing: 0,
        possible_survivors: 0,
      },
      terminals: { running: 1 },
    },
    added_at: ago(60 * 24),
  };
}

export const teamProject = project(
  teamId,
  "payments",
  "Платёжный шлюз",
  "team",
);
export const singleProject = project(singleId, "site", "Сайт", "single");

function account(
  id: string,
  label: string,
  client: Common_Account["client"],
  kind: Common_Account["kind"],
  overage: Common_Account["overage"],
): Common_Account {
  return {
    id,
    client,
    label,
    kind,
    overage,
    home: {
      path: `/accounts/${label}`,
      canonical_path: `/accounts/${label}`,
      location: "ade",
      origin: "created",
      state: "ok",
    },
    is_default: id === mainAccount,
    sign_in: {
      state: "signed_in",
      source: "vendor_status",
      method: "claude.ai",
      checked_at: ago(30),
      identity: null,
      plan: null,
      expires_at: null,
    },
    limits: null,
    projection: "none",
    created_at: ago(60 * 24 * 7),
    updated_at: ago(60),
  };
}

export const accounts: Common_Account[] = [
  account(
    mainAccount,
    "Claude, основной",
    "claude_code",
    "subscription",
    "unknown",
  ),
  account(
    nightAccount,
    "Claude, ночной",
    "claude_code",
    "subscription",
    "possible",
  ),
  account(keyAccount, "Codex по ключу", "codex", "api_key", "none"),
  // Consented while its overage was unknown; now it is known to be possible.
  account(
    spareAccount,
    "Claude, резервный",
    "claude_code",
    "subscription",
    "possible",
  ),
];

function terminal(
  id: string,
  projectId: string,
  roleId: string,
  title: string,
): Common_Terminal {
  return {
    id,
    project_id: projectId,
    worktree_id: null,
    cwd: `/projects/${projectId === teamId ? "payments" : "site"}`,
    shell: { program: "/usr/bin/claude", args: [] },
    title,
    title_user: title,
    title_program: null,
    size: { cols: 80, rows: 24 },
    state: "running",
    generation: 1,
    process: null,
    exit: null,
    survivors: "none",
    output_epoch: epoch,
    seq_head: 0,
    attached: 0,
    position: 0,
    created_at: ago(2),
    accounts: [
      { client: "claude_code", account_id: mainAccount, resolved_by: "role" },
    ],
    agent: {
      role_id: roleId,
      client: "claude_code",
      session_mode: "new",
      model: "claude-opus-5-5",
      effort: "high",
      state: "starting",
      state_since: ago(2),
      session: {
        client: "claude_code",
        id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
        bound_by: "launch",
        verification: "unverified",
        resumable: false,
      },
      last_error: null,
      idle_confirmed_at: null,
      limit: null,
      usage: null,
      notes: [],
    },
  };
}

export const terminals: Common_Terminal[] = [
  terminal(workerTerminal, teamId, workerRole, "Разработчик 2"),
  terminal(agentTerminal, singleId, agentRole, "Агент"),
];

function role(
  id: string,
  projectId: string,
  key: string,
  title: string,
  terminalId: string | null,
  control: Common_AdapterRole["control"],
): Common_AdapterRole {
  return {
    id,
    project_id: projectId,
    key,
    title,
    client: "claude_code",
    model: "claude-opus-5-5",
    effort: "high",
    worktree_id: null,
    terminal_id: terminalId,
    session: null,
    history: [],
    // The roster lists a role without a tab only before its first start.
    state: terminalId ? "starting" : "never_started",
    created_at: ago(60),
    updated_at: ago(2),
    removed_at: null,
    ...(control ? { control } : {}),
  };
}

/** control.md 6.4: 30 s passed without the client's report. */
export const unverified = {
  generation: 1,
  state: "unverified",
  reason: "no_report",
  spawned_at: ago(2),
  at: ago(1.5),
} as const;

export const roles: Common_AdapterRole[] = [
  role(leadRole, teamId, "lead", "Лид", null, {
    set: "lead",
    started_by: { kind: "owner" },
    keep: null,
    launch: null,
  }),
  role(workerRole, teamId, "dev-2", "Разработчик 2", workerTerminal, {
    set: "worker",
    started_by: { kind: "role", role_id: leadRole },
    keep: { until: null },
    launch: unverified,
  }),
  role(agentRole, singleId, "agent", "Агент", agentTerminal, {
    set: "agent",
    started_by: { kind: "owner" },
    keep: null,
    launch: unverified,
  }),
];

const leadAsks = {
  kind: "role",
  role_id: leadRole,
  key: "lead",
  title: "Лид",
} as const;

export const brief = [
  "Задача F-412: экран оплаты картой.",
  "Первым делом выполни ade context и вставь ответ в отчёт.",
  "Сделай форму карты по макету из задачи, проверь ввод срока и CVC.",
  "Тесты и скриншоты на 390 и 1440 px приложи к отчёту.",
  "Последняя строка отчёта: Ready: F-412 <commit>.",
].join("\n");

/** control.md 5.3: the card holds the first 2,000 characters. */
export const longBrief = Array.from(
  { length: 30 },
  (_, index) =>
    `${String(index + 1)}. Сверь ответ банка с журналом платежей, запиши расхождения и время ответа в отчёт.`,
)
  .join("\n")
  .slice(0, 2_000);

let serial = 0;
function approval(
  minutesAgo: number,
  fields: Pick<
    Common_ControlApproval,
    "requester" | "op" | "reasons" | "subject"
  > &
    Partial<Pick<Common_ControlApproval, "project_id">>,
): Common_ControlApproval {
  serial += 1;
  return {
    id: `01a254bc-f780-7005-8005-${String(serial).padStart(12, "0")}`,
    project_id: teamId,
    state: "pending",
    created_at: ago(minutesAgo),
    expires_at: ahead(12 * 60 - minutesAgo),
    decided_at: null,
    ...fields,
  };
}

/**
 * One approval per reason of control.md 5.1, the newest first. `strictness` has
 * its own cases in `approval-strictness.spec.ts`. It is left out by its name, so
 * that a new reason does not compile until it has a card.
 */
export function serverApproval() {
  return approval(1, {
    requester: leadAsks,
    op: "agent.start",
    reasons: ["local_server"],
    subject: {
      terms: {
        set: "worker",
        client: "open_code2",
        local: { address: "http://nas:11434/v1", model: "work" },
      },
      role_key: "dev-3",
      role_title: "Разработчик 3",
      worktree_path: "~/project/.worktrees/payments/f-412-card-form",
    },
  });
}

export function eachReason(): Record<
  Exclude<
    Common_ControlApproval["reasons"][number],
    "strictness" | "local_server" | "payer_unknown"
  >,
  Common_ControlApproval
> {
  return {
    overage_account: approval(1, {
      requester: leadAsks,
      op: "agent.start",
      reasons: ["overage_account"],
      subject: {
        terms: {
          set: "worker",
          client: "claude_code",
          account_id: mainAccount,
          account_kind: "subscription",
          overage: "unknown",
          model: "claude-opus-5-5",
          effort: "high",
        },
        role_key: "dev-3",
        role_title: "Разработчик 3",
        account_label: "Claude, основной",
        worktree_path: "~/project/.worktrees/payments/f-412-card-form",
        branch: "payments/f-412-card-form",
        text: brief,
      },
    }),
    api_account: approval(3, {
      requester: leadAsks,
      op: "agent.start",
      reasons: ["api_account"],
      subject: {
        terms: {
          set: "reviewer",
          client: "codex",
          account_id: keyAccount,
          account_kind: "api_key",
          overage: "none",
          model: null,
          effort: null,
        },
        role_key: "review",
        role_title: "Ревьюер",
        account_label: "Codex по ключу",
        text: "Проверь ветку payments/f-412-card-form и напиши вердикт.",
      },
    }),
    standing_role: approval(6, {
      requester: { kind: "cli", session: "night-lead" },
      op: "agent.start",
      reasons: ["standing_role"],
      subject: {
        terms: {
          set: "lead",
          client: "claude_code",
          account_id: nightAccount,
          account_kind: "subscription",
          overage: "none",
          model: "claude-sonnet-5-5",
          effort: "medium",
        },
        role_key: "lead-2",
        role_title: "Второй лид",
        account_label: "Claude, ночной",
      },
    }),
    external_worktree: approval(9, {
      requester: leadAsks,
      op: "worktree.remove",
      reasons: ["external_worktree"],
      subject: {
        terms: { worktree_id: "01a254bc-f780-7006-8006-5eed00000011" },
        worktree_path: "~/old/payments-hotfix",
        branch: "payments/hotfix-login",
      },
    }),
    ignored_files: approval(14, {
      requester: leadAsks,
      op: "worktree.remove",
      reasons: ["ignored_files"],
      subject: {
        terms: {
          worktree_id: "01a254bc-f780-7006-8006-5eed00000012",
          ignored_digest: "sha256:fixture",
        },
        worktree_path: "~/project/.worktrees/payments/f-409-email-login",
        branch: "payments/f-409-email-login",
        ignored: {
          count: 1_284,
          groups: [
            { path: "target/", files: 1_270 },
            { path: ".env", files: 1 },
            { path: "measurements/", files: 13 },
          ],
          truncated: false,
        },
      },
    }),
    cli_write: approval(20, {
      requester: { kind: "cli" },
      op: "agent.stop",
      reasons: ["cli_write"],
      subject: {
        terms: {},
        role_key: "dev-2",
        role_title: "Разработчик 2",
      },
    }),
    cli_session: approval(31, {
      requester: { kind: "cli" },
      op: "control.session.open",
      reasons: ["cli_session"],
      subject: {
        terms: { set: "lead", session_name: "night-lead" },
        session_expires_at: ahead(7 * 24 * 60),
        replaces: { created_at: ago(6 * 24 * 60), open_tasks: 2 },
      },
    }),
    unmeasured_limit: approval(40, {
      requester: leadAsks,
      op: "agent.start",
      reasons: ["unmeasured_limit"],
      subject: {
        terms: {
          set: "worker",
          client: "qwen_code",
          // Not in the list above, so the card's terms are not compared with a Claude account.
          account_id: "01a254bc-f780-7004-8004-5eed0000000e",
          account_kind: "subscription",
          overage: "none",
          model: null,
          effort: null,
        },
        role_key: "dev-4",
        role_title: "Разработчик 4",
        account_label: "Qwen Code",
      },
    }),
  };
}

/** An approval whose brief runs past what the card shows. */
export function withLongBrief(): Common_ControlApproval {
  return approval(2, {
    requester: leadAsks,
    op: "agent.start",
    reasons: ["overage_account", "standing_role"],
    subject: {
      terms: {
        set: "lead",
        client: "claude_code",
        account_id: nightAccount,
        account_kind: "subscription",
        overage: "possible",
        model: null,
        effort: null,
      },
      role_key: "lead-payments-reconciliation",
      role_title: "Лид сверки платежей",
      account_label: "Claude, ночной",
      text: longBrief,
      text_truncated: true,
    },
  });
}

/** Ten approvals that wait at once: commands typed outside without a session. */
export function tenPending(): Common_ControlApproval[] {
  return Array.from({ length: 10 }, (_, index) => {
    const number = String(index + 1);
    return approval(index * 4 + 1, {
      requester: { kind: "cli" },
      op: index % 2 === 0 ? "terminal.send" : "agent.stop",
      reasons: ["cli_write"],
      subject: {
        terms: {},
        role_key: `dev-${number}`,
        role_title: `Разработчик ${number}`,
        ...(index % 2 === 0
          ? { text: "Проверь CI на своей ветке и допиши отчёт." }
          : {}),
      },
    });
  });
}

export const sessions: Common_ControlSession[] = [
  {
    name: "night-lead",
    project_id: teamId,
    set: "lead",
    created_at: ago(2 * 24 * 60),
    expires_at: ahead(5 * 24 * 60),
  },
  {
    name: "site-pm",
    project_id: singleId,
    set: "pm",
    created_at: ago(60),
    expires_at: ahead(7 * 24 * 60 - 60),
  },
];

export const consents: Common_ControlConsent[] = [
  {
    account_id: nightAccount,
    overage: "possible",
    consented_at: ago(26 * 60),
    in_force: true,
  },
  {
    account_id: spareAccount,
    overage: "unknown",
    consented_at: ago(3 * 24 * 60),
    in_force: false,
  },
];

type DialogueApproval = NonNullable<Result<"dialogue.turn">["approval"]>;

/**
 * What the lists of «Ждёт вас» over all projects read (ADE-441): the core
 * then offers `owner_pages` and `tasks` too, and answers and publishes for
 * them as the real one does.
 */
export type WaitingFixture = {
  projects: Common_Project[];
  terminals: Common_Terminal[];
  proposals: Owner_pages_proposal[];
  questions: Common_TaskMail[];
  /** What roles have not read and went up to the owner (tasks.md 3.6). */
  unread?: Common_TaskMail[];
  /**
   * Questions that somebody answered before the window heard of it: the core
   * keeps the owner's answer to them as a note. Without them every answer counts.
   */
  late?: readonly string[];
  /** Questions the core has only once `waitingCore(page, "ask", id)` says so. */
  later?: readonly Common_TaskMail[];
  /** The core takes the owner's answer only once `waitingCore(page, "release")` says so. */
  holdAnswer?: boolean;
  /** The owner's answer is stored and waits, for this reason (tasks.md 3.3). */
  answerWaits?: {
    kept: Common_TaskMailKept;
    /** Left out for an agent that was only brought back with its window. */
    letters_held?: Common_LettersHeld;
    /** It reaches the agent before the window has the reply. */
    given?: boolean;
    /**
     * The reply comes only once `waitingCore(page, "release")` says so, also the
     * one to a note that answers nothing.
     */
    late?: boolean;
  };
  /** The messages of tasks, newest first; without them a thread is empty. */
  thread?: Common_TaskMail[];
  roleMail?: {
    pageSize: number;
    holdBefore?: string;
    updates: Common_TaskMail[];
  };
  /**
   * `settle` also puts the other role's answer into the thread, which shows
   * that a task was read again. Without it the question only closes, as at the
   * end of its asker's work.
   */
  threadAnswers?: boolean;
  tasks: Common_TaskDetail[];
  /** The core knows what returns left out (strictness.md 6). */
  notDone?: boolean;
  /** `task.events` by task id; a task without them has none. */
  events?: Record<string, Common_TaskEvent[]>;
  /** `merge.check` by task id. */
  checks: Record<string, Common_TaskMergeCheck>;
  /** What a tab in «Писать в диалоге» asks to allow, by terminal id. */
  permissions: Record<string, DialogueApproval>;
  /** The whole input of a request its status carries cut, by terminal id. */
  wholeInputs?: Record<string, WholeInput>;
  /** An allow finds the request gone, as when its turn ended a moment before. */
  endedOnAllow?: boolean;
  /** Reads refused until `waitingCore(page, "recover")`, as `op:project_id`. */
  failing: string[];
};

/** Read in parts of `partBytes`; past `stopAfter` bytes a read is refused, or
    left without a reply, until `waitingCore(page, "recover")`. */
export type WholeInput = {
  text: string;
  partBytes: number;
  stopAfter?: number;
  stop?: "refuse" | "hold";
};

/** What a test does in the page's core, as another window or the core would. */
type WaitingAction =
  | "answer"
  | "ask"
  | "deliver"
  | "mail"
  | "next"
  | "recover"
  | "release"
  | "settle";
type WaitingProbe = (action: WaitingAction, id?: string) => void;
type TerminalProbe = (
  terminal: Common_Terminal,
  preview?: Result<"account.plan.preview">,
) => void;
type ProjectProbe = (project: Common_Project) => void;
type ClientsProbe = (clients: Common_AccountClientInfo[]) => void;
type AccountProbe = (account: Common_Account) => void;
/**
 * One event of a role that joins the team or leaves it. The core sends a new tab
 * before its role, and takes a role away before its tab.
 */
type TeamChange =
  | { terminal: Common_Terminal }
  | { role: Common_AdapterRole }
  | { roleGone: string }
  | { terminalGone: string };
type TeamProbe = (change: TeamChange) => void;

/**
 * What the core does with a held `role.set_profile`: it saves, or refuses it because another program
 * holds its store, or tells the page of the role as it is and goes on holding.
 */
type HeldEnd = "save" | "locked" | "read";

export type ControlSetup = {
  unreadWait?: "unread_wait" | "unread_wait_routing";
  /** Whether the core offers the refusal lines in terminal and role reads. */
  refusedStarts?: boolean;
  /**
   * The core takes `agent.go_on`, and records it and `agent.stop`. `late`: it refuses the first press
   * only once the second one is there, and answers that one no more.
   */
  lettersHeld?: true | "refuses" | "late";
  branchPicker?: {
    offered?: boolean;
    manualRead?: boolean;
    manualPrepare?: boolean;
    reading: Result<"project.branches">;
    policy: Result<"task.policy.get">["policy"];
  };
  waiting?: WaitingFixture;
  /** control.md 3.3: false for a core without a cgroup per role tab. */
  available: boolean;
  approvals: Common_ControlApproval[];
  sessions: Common_ControlSession[];
  consents: Common_ControlConsent[];
  /** `control.overage.set` fails, so nothing may be approved after it. */
  refuseConsent?: boolean;
  /**
   * `control.approval.decide` finds the approval expired, as after a relay
   * drop between the consent and the approval: the row leaves, the consent
   * stays.
   */
  expireOnDecide?: boolean;
  /**
   * `control.approval.decide` decides, and the connection drops before its
   * event and its reply reach the window, as a relay that drops after the
   * core commits. The core stays out of reach until `controlOnline`.
   */
  loseDecideReply?: boolean;
  /**
   * control.md 5.2: the yes to these approvals, by id, goes to a letter, and
   * the reply says how the role comes to read it.
   */
  letters?: Partial<Record<string, Common_ControlApprovalLetter>>;
  /** The core offers the owner's pages: «Агенты» has its sections. */
  ownerPages?: boolean;
  decisions?: Owner_pages_decision[];
  /** A proposed and a saved preview, with an optional failure on the first confirmation. */
  memory?: {
    before: Result<"project.memory_preview">;
    after: Result<"project.memory_preview">;
    rejectFirst?: true;
    persistConfirmation?: true;
    registered?: Common_Project;
  };
  /** The answer to `project.ci`; without it the core refuses the request. */
  ci?: Result<"project.ci">;
  /** Accounts whose spending past the plan changed after the requests came. */
  overage?: Partial<Record<string, Common_Account["overage"]>>;
  /** recovery.md: the roles whose owner saved a recovery policy, by role id. */
  recovery?: Partial<Record<string, Common_RoleRecovery>>;
  /**
   * The window is a paired phone (core-ipc 4.7): the welcome names a phone
   * principal with a phone's grants, and the bridge refuses every other
   * operation with `permission_denied`, as the core does.
   */
  phone?: boolean;
  /** The roles and tabs of this core, in place of the shared ones. */
  roles?: Common_AdapterRole[];
  heldWork?: Result<"role.list">["held_work"];
  recordTerminalLists?: boolean;
  terminals?: Common_Terminal[];
  /**
   * `account.resolve` answers as the core does without a role or a project
   * preference: the client's default account, else `no_account`.
   */
  resolveNoAccount?: true;
  /**
   * What `agent.start` and `agent.relaunch` answer, in order. Without it the
   * bridge refuses both. The requests are recorded with the control ones.
   * `held` refuses an account on hold until that moment (pick.md, holds).
   * `spawn_failed` leaves the role with its ended tab, which `role.remove`
   * then takes away; the bridge refuses to remove any other role.
   */
  launches?: (
    | "started"
    | "spawn_failed"
    | "package_unavailable"
    | "wait_over"
    | "draft_possible"
    | "local_server"
    | "no_account"
    | { held: string; account: string }
    | { unusable: string; account: string }
    | { chooseFullAccountAt: string; withoutPlan?: true }
  )[];
  /** Hold relaunch requests until the case lets the core answer. */
  holdRelaunch?: true;
  /** Deliver the first half of an accepted mailbox restart and hold the other. */
  mailRelaunchOrder?: "event-first" | "reply-first" | "settled-first";
  /** A saved full Claude window requires the same reading to be confirmed. */
  fullLimit?: {
    account: string;
    readAt: string;
    resetsAt?: string;
    mayChargeExtra?: boolean;
    paidElsewhere?: Common_PaidElsewhere;
    staleUndated?: true;
    fresh?: true;
    chargeAfterFirstYes?: true;
    legacy?: true;
    reason?: "restore_limit";
    refusesResolve?: true;
    noDefault?: true;
  };
  unknownLimit?: {
    account: string;
    name: string;
    offerId: string;
    mayChargeExtra: boolean;
    paidElsewhere?: Common_PaidElsewhere;
    nextOfferId?: string;
  };
  /** Hold the role snapshot until the case lets the core answer. */
  holdRoleList?: boolean;
  /** The files of the role's pack: the core answers `agent.handover_pack`. */
  handoverFiles?: Common_AdapterHandoverFile[];
  /** The turn a tab in «Писать в диалоге» shows; `null` for none. */
  dialogueTurn?: Result<"dialogue.turn">["current"];
  /** The whole answer to `dialogue.read`, in place of the two around it. */
  dialogueRead?: Result<"dialogue.read">;
  /** The core offers «Новый проект» (projects.md): the wizard reads its accounts. */
  createProject?: boolean;
  /** The accounts of this core, in place of the shared ones. */
  accounts?: Common_Account[];
  pendingKeyAdds?: Result<"account.list">["pending_key_adds"];
  keyCheck?: Result<"account.key_check">;
  /**
   * What `account.detect` says of the clients; without it the bridge refuses
   * the read. `window.ADE_CONTROL_DETECTIONS` counts the answers.
   */
  clients?: Common_AccountClientInfo[];
  localModels?: Result<"agent.local_models"> | "silent" | "key" | "held";
  /**
   * Where Codex will ask about ADE's hooks at the next start: accounts, and
   * the waiting roles that start on one, by id.
   */
  hooksQuestion?: string[];
  /** The last limit readings of these accounts, by account id. */
  limits?: Partial<Record<string, Common_Account["limits"]>>;
  /** What the session's record says; without it the record is missing. */
  dialogueItems?: Result<"dialogue.read">["items"];
  /** Observe these searches and hold the first refusal for the first text. */
  paletteSearchTexts?: readonly [held: string, next?: string];
  /** `role.set_profile` answers only when `releaseLanguage` lets it. */
  holdLanguage?: boolean;
  /** Whether adehq answers the clients' trust questions; without it an older core. */
  skipFolderTrust?: boolean;
  /** The app-wide permission of new roles; without it an older core. */
  newRolesPermission?: "default" | "full";
  /** The setting changes elsewhere before the core applies it to the roles. */
  settingChanges?: boolean;
  /**
   * The answer to `usage.limits` (usage.md 5.3), or its refusal; the core then
   * offers `usage`. An account's `place` follows from its `projects`.
   */
  usageLimits?: Result<"usage.limits"> | "refused";
  /**
   * What `account.plan.preview` answers for these waiting roles, by role id
   * (accounts.md 3.4). Their projects have a plan, the others do not. Without
   * it the core offers no `account_plan`.
   */
  planPreviews?: Record<string, Result<"account.plan.preview">>;
  /**
   * The move of a role that `endMove` ends, and what `account.plan.preview`
   * answers for the role from then on.
   */
  endedMove?: {
    move: Common_AccountMove;
    preview: Result<"account.plan.preview">;
  };
  /** An in-progress move, with a record of the account reads around it. */
  accountMove?: Common_AccountMove;
};

type PaletteSearchEntry = {
  phase: "request" | "refusal";
  query: "first" | "next";
  id: number;
  at: number;
};

type PaletteSearchProbe = (release: boolean) => {
  held: boolean;
  released: boolean;
  dropped: number;
  entries: PaletteSearchEntry[];
};

/**
 * The grants of a paired phone that negotiated `agents`, `accounts` and
 * `control` (core-ipc 4.7, control.md 10): no `settings.*` among them.
 */
const phoneOps = [
  "core.status",
  "core.autostart",
  "core.set_autostart",
  "events.subscribe",
  "events.unsubscribe",
  "operation.get",
  "local_models.get",
  "local_models.action",
  "project.list",
  "project.ci",
  "project.register",
  "project.remove",
  "worktree.list",
  "worktree.create",
  "worktree.remove",
  "terminal.list",
  "terminal.create",
  "terminal.attach",
  "terminal.detach",
  "terminal.input",
  "terminal.resize",
  "terminal.signal",
  "terminal.rename",
  "terminal.close",
  "terminal.respawn",
  "stream.ack",
  "account.detect",
  "account.probe_home",
  "account.list",
  "account.register",
  "account.create",
  "account.update",
  "account.generator.get",
  "account.generator.preview",
  "account.generator.layer",
  "account.set_default",
  "account.remove",
  "account.check_sign_in",
  "account.read_limits",
  "account.sign_in",
  "account.resolve",
  "account.model_options",
  "account.project.get",
  "account.project.set",
  "account.move",
  "account.move.get",
  "account.move.preview",
  "account.install",
  "account.install.get",
  "account.client_icons",
  "agent.start",
  "agent.relaunch",
  "agent.stop",
  "agent.usage",
  "agent.local_models",
  "role.list",
  "role.remove",
  "dialogue.read",
  "dialogue.configure_codex",
  "dialogue.turn",
  "agent.handover_pack",
  "agent.handover_confirm",
  "role.recovery.set",
  "role.recovery.history",
  "control.approval.list",
  "control.approval.decide",
  "control.session.list",
  "control.session.end",
  "control.overage.list",
  "control.overage.set",
  "role.set_control",
  "role.set_profile",
  "role.apply_permission_default",
  "project.set_agent_mode",
  "role.keep",
  "role.reap",
  "terminal.read",
  "terminal.wait",
];

type BridgeSetup = FixtureBuild &
  ControlSetup & {
    epoch: string;
    at: string;
    projects: Common_Project[];
    terminals: Common_Terminal[];
    roles: Common_AdapterRole[];
    accounts: Common_Account[];
    phoneOps: string[];
  };

/** Runs in the page: everything it needs comes in `setup`. */
function controlBridge(setup: BridgeSetup) {
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.at,
    build: setup.build,
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1048576,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const status = {
    core,
    store: {
      state: "ok",
      schema_version: 4,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: setup.at },
    git: { available: true, version: null },
    projects_root: "/projects",
    skip_folder_trust: setup.skipFolderTrust,
    new_roles_permission: setup.newRolesPermission,
  };
  const control = setup.available
    ? { available: true }
    : { available: false, cause: "no_containment" };
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  // While true the window's reconnects fail.
  let offline = false;
  const requests: { op: string; args: unknown }[] = [];
  let holdRoleList = setup.holdRoleList;
  const heldLists: (() => void)[] = [];
  if (holdRoleList)
    Object.assign(window, {
      ADE_RELEASE_ROLE_LIST: (release: boolean) => {
        const count = heldLists.length;
        if (release) {
          holdRoleList = false;
          for (const answer of heldLists.splice(0)) answer();
        }
        return count;
      },
    });
  const heldRelaunches: (() => void)[] = [];
  let latePress: number | undefined;
  if (setup.holdRelaunch || setup.mailRelaunchOrder)
    Object.assign(window, {
      ADE_RELEASE_RELAUNCH: (release: boolean) => {
        const count = heldRelaunches.length;
        if (release) heldRelaunches.shift()?.();
        return count;
      },
    });
  // Apart from `requests`: a page asks it on its own, and cases count those.
  const planQuestions: Record<string, unknown>[] = [];
  let detections = 0;
  const approvals = setup.approvals.map((item) => ({ ...item }));
  let sessions = [...setup.sessions];
  let consents = [...setup.consents];
  // control.md 3.3: without role control a role carries no control fields.
  // (The frames are JSON, which leaves an undefined field out.)
  const roles = setup.roles.map((item) => ({
    ...item,
    ...(setup.available ? {} : { control: undefined }),
    ...(setup.recovery?.[item.id] ? { recovery: setup.recovery[item.id] } : {}),
  }));
  const projects = setup.projects.map((item) => ({ ...item }));
  // A real core keeps a row of the main folder for every project (ADE-851).
  // The snapshot and `worktree.list` both send these.
  const mainFolders = (projectId?: unknown): Common_Worktree[] =>
    projects
      .filter((item) => projectId === undefined || item.id === projectId)
      .map((item) => ({
        id: `01a254bc-f780-7851-8851-${item.id.slice(-12)}`,
        project_id: item.id,
        path: item.path,
        canonical_path: item.canonical_path,
        location: "main",
        origin: "discovered",
        task: null,
        branch: item.default_branch,
        head: "9a9b4721c3d5e7f9a1b3c5d7e9f1a3b5c7d9e1f3",
        base_commit: null,
        state: "ready",
        locked: null,
        prunable: null,
        path_issue: null,
        holders: [],
        created_at: setup.at,
        updated_at: setup.at,
      }));
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const refuse = (
    id: number,
    code: string,
    details: object = {},
    admitted = false,
    retryable = false,
  ) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code,
        message: `fixture: ${code}`,
        retryable,
        admitted,
        details,
      },
    });
  // control.md 4.1: a value left out stays, and the defaults are no profile.
  const saveProfile = (
    role: Common_AdapterRole,
    patch: Common_RoleProfileInput,
  ) => {
    const {
      answer_language = role.profile?.answer_language ?? null,
      permission = role.profile?.permission ?? "default",
    } = patch;
    if (permission === "full") role.profile = { answer_language, permission };
    else if (answer_language) role.profile = { answer_language };
    else delete role.profile;
    publish("role.updated", { role });
  };
  let heldLanguage: ((end: HeldEnd) => void) | undefined;
  if (setup.holdLanguage)
    Object.assign(window, {
      ADE_CONTROL_RELEASE_LANGUAGE: (end: HeldEnd) => {
        const held = heldLanguage;
        if (end !== "read") heldLanguage = undefined;
        held?.(end);
        return held !== undefined;
      },
    });
  const searchTexts = setup.paletteSearchTexts;
  const searchEntries: PaletteSearchEntry[] = [];
  let droppedSearchEntries = 0;
  let firstSearchSeen = false;
  let heldSearch: (() => void) | undefined;
  const recordSearch = (
    phase: PaletteSearchEntry["phase"],
    query: PaletteSearchEntry["query"],
    id: number,
  ) => {
    if (searchEntries.length < 8)
      searchEntries.push({ phase, query, id, at: performance.now() });
    else droppedSearchEntries++;
  };
  if (searchTexts) {
    const probe: PaletteSearchProbe = (release) => {
      const sendHeld = release ? heldSearch : undefined;
      if (sendHeld) {
        heldSearch = undefined;
        sendHeld();
      }
      return {
        held: heldSearch !== undefined,
        released: sendHeld !== undefined,
        dropped: droppedSearchEntries,
        entries: searchEntries,
      };
    };
    Object.assign(window, { ADE_CONTROL_PALETTE_SEARCH: probe });
  }
  const publish = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
  const { endedMove } = setup;
  if (endedMove)
    Object.assign(window, {
      ADE_CONTROL_END_MOVE: () => {
        const { move, preview } = endedMove;
        const role = String(move.role_id);
        setup.planPreviews = { ...setup.planPreviews, [role]: preview };
        publish("account.move.updated", { move });
      },
    });
  /** The connection ends as a dropped socket would. */
  const drop = () => {
    const end = encoder.encode(
      JSON.stringify({ reason: "io", detail: "dropped by the test" }),
    );
    const message = new Uint8Array(end.length + 1);
    message[0] = 0xff;
    message.set(end, 1);
    channel?.({ index: index++, message });
    channel = undefined;
  };
  const waiting = setup.waiting && {
    ...setup.waiting,
    failing: new Set(setup.waiting.failing),
    answered: new Set<string>(),
    late: new Set(setup.waiting.late),
    held: undefined as (() => void) | undefined,
  };
  /**
   * The core's rule for an open request (docs/contracts/waiting.md). Any other
   * wait is written in the fixture itself.
   */
  function withWait(terminal: Common_Terminal): Common_Terminal {
    const { agent, generation, id, state } = terminal;
    if (terminal.waits || state !== "running") return terminal;
    if (agent?.state !== "waiting_approval") return terminal;
    const since = agent.state_since;
    const asked = waiting?.permissions[id];
    const hooks =
      agent.client === "codex" && agent.session.verification === "pending";
    const reason = hooks
      ? "hooks_question"
      : asked?.tool === "AskUserQuestion"
        ? "question"
        : "permission";
    const request = hooks ? since : (asked?.request_id ?? since);
    const wait = `${hooks ? reason : "permission"}:${String(generation)}:${request}`;
    return { ...terminal, waits: { id: wait, reason, since } };
  }
  setup.terminals = setup.terminals.map(withWait);
  const features = [
    "agents",
    "accounts",
    ...(setup.fullLimit && !setup.fullLimit.legacy
      ? ["confirm_full_limit"]
      : []),
    ...(setup.unknownLimit ? ["confirm_unknown_limit"] : []),
    ...(setup.unreadWait ? ["unread_wait"] : []),
    ...(setup.refusedStarts ? ["refused_starts"] : []),
    ...(setup.unreadWait === "unread_wait_routing" ? [setup.unreadWait] : []),
    ...(setup.available ? ["control"] : []),
    ...(setup.memory ? ["project_memory_discovery"] : []),
    ...(setup.lettersHeld ? ["letters_held"] : []),
    ...(setup.ownerPages || waiting ? ["owner_pages"] : []),
    ...(waiting ? ["tasks"] : []),
    ...(waiting?.notDone ? ["not_done"] : []),
    ...(setup.createProject ? ["create_project"] : []),
    ...(setup.usageLimits ? ["usage"] : []),
    ...(setup.planPreviews ? ["account_plan"] : []),
    // Without it the page does not ask for an account's model options.
    ...(setup.hooksQuestion ? ["account_model_catalog"] : []),
    ...(setup.branchPicker && setup.branchPicker.offered !== false
      ? ["project_branches", "strictness"]
      : []),
  ];

  /** The owner's answer that waited is with the agent now (tasks.md 3.3). */
  function deliverAnswer(id: string) {
    const proposal = waiting?.proposals.find((item) => item.id === id);
    const question = waiting?.questions.find((item) => item.id === id);
    const mail = question ?? waiting?.questions[0];
    if (!mail) return;
    const round = proposal?.current_round;
    publish("mail.updated", {
      message: {
        ...mail,
        id: `${id.slice(0, -1)}f`,
        project_id: (proposal ?? mail).project_id,
        from: { kind: "owner" },
        to: proposal?.asked_by ?? mail.from,
        kind: "answer",
        reply_to: question ? id : null,
        delivery: { ...mail.delivery, state: "delivered" },
        ...(round?.verdict
          ? {
              proposal_verdict: {
                proposal_id: id,
                round: round.number,
                revision: round.verdict.revision,
                option_id: round.verdict.option_id,
              },
            }
          : {}),
      },
    });
  }

  /** The owner's verdict or answer, recorded and published. */
  function settleWaiting(id: string, option?: string, words = "") {
    const proposal = waiting?.proposals.find((item) => item.id === id);
    if (proposal) {
      proposal.state = "answered";
      proposal.current_round.verdict = {
        revision: 1,
        option_id: option ?? proposal.current_round.options[0]?.id ?? "",
        words,
        at: new Date().toISOString(),
        by: { kind: "owner", surface: "desktop" },
      };
      publish("owner_pages.changed", {
        project_id: proposal.project_id,
        section: "proposals",
      });
      const { given, late: _late, ...waits } = waiting?.answerWaits ?? {};
      if (given) deliverAnswer(id);
      return { proposal, ...waits };
    }
    const question = waiting?.questions.find((item) => item.id === id);
    if (!question) return null;
    waiting?.answered.add(id);
    const message = {
      ...question,
      id: `${id.slice(0, -1)}f`,
      from: { kind: "owner" },
      to: question.from,
      kind: waiting?.late.has(id) ? "note" : "answer",
      text: words,
      reply_to: id,
      sent_at: new Date().toISOString(),
    };
    const waits = waiting?.answerWaits;
    // The question can be read already, the answer to it is not.
    if (waits) message.delivery = { ...question.delivery, state: "queued" };
    publish("mail.updated", { message });
    if (!waits) return { message };
    if (waits.given) deliverAnswer(id);
    const { kept, letters_held } = waits;
    const delivery = { ...message.delivery, reach: "on_read", kept };
    return { message: { ...message, delivery }, letters_held };
  }

  /** The answered request leaves the tab's queue, and its agent works on. */
  function settlePermission(id: string) {
    const terminal = setup.terminals.find((item) => item.id === id);
    if (!waiting?.permissions[id] || !terminal?.agent) return false;
    delete waiting.permissions[id];
    terminal.agent.state = "running";
    delete terminal.waits;
    publish("terminal.updated", { terminal });
    return true;
  }

  /** A part of a cut request's input, as the core gives it (adapters.md 13.6). */
  function inputPart(
    tab: string,
    action: { request_id?: string; offset?: number },
  ) {
    const whole = waiting?.wholeInputs?.[tab];
    const { request_id, offset = 0 } = action;
    if (!whole || waiting.permissions[tab]?.request_id !== request_id)
      return "gone";
    if (whole.stopAfter !== undefined && offset >= whole.stopAfter)
      return whole.stop ?? "refuse";
    const bytes = encoder.encode(whole.text);
    let end = Math.min(offset + whole.partBytes, bytes.length);
    // Never inside a character.
    while (((bytes[end] ?? 0) & 0xc0) === 0x80) end--;
    return {
      request_id,
      offset,
      text: decoder.decode(bytes.subarray(offset, end)),
      next: end < bytes.length ? end : null,
    };
  }

  /** An approval denied in another window. */
  function settleApproval(id: string) {
    const approval = approvals.find((item) => item.id === id);
    if (!approval) return false;
    approval.state = "denied";
    approval.decided_at = new Date().toISOString();
    publish("control.approval.updated", { approval });
    return true;
  }

  /** The operations of the lists; undefined for any other. */
  function answerWaiting(
    id: number,
    op: string,
    args: Record<string, unknown>,
  ): (() => void) | undefined {
    if (!waiting) return undefined;
    const ofProject = <T extends { project_id: string }>(rows: T[]) =>
      rows.filter((row) => row.project_id === args.project_id);
    // `mail.list.unread` refuses that one list and leaves the other mail.
    const list = args.unread_raised === true ? `${op}.unread` : op;
    if (
      [op, list].some((name) =>
        waiting.failing.has(`${name}:${String(args.project_id)}`),
      )
    )
      return () => refuse(id, "unavailable");
    switch (op) {
      case "proposal.list":
        return () =>
          reply(id, {
            proposals: ofProject(waiting.proposals).filter(
              (item) => item.state === args.state,
            ),
            next_cursor: null,
          });
      case "proposal.verdict":
      case "mail.send": {
        requests.push({ op, args });
        const target = op === "mail.send" ? args.reply_to : args.proposal_id;
        const words = op === "mail.send" ? args.text : args.words;
        if (op === "mail.send" && waiting.holdAnswer) {
          waiting.held = () => {
            const kept = settleWaiting(
              String(target),
              undefined,
              String(words),
            );
            if (kept) reply(id, kept);
            else refuse(id, "not_found");
          };
          return () => undefined;
        }
        // A note of the owner to an agent answers nothing.
        if (waiting.answerWaits?.late && target === undefined) {
          const message = { ...waiting.questions[0], ...args, reply_to: null };
          waiting.held = () => reply(id, { message });
          return () => undefined;
        }
        const settled = settleWaiting(
          String(target),
          args.option_id as string | undefined,
          String(words),
        );
        if (settled && waiting.answerWaits?.late) {
          waiting.held = () => reply(id, settled);
          return () => undefined;
        }
        return () => (settled ? reply(id, settled) : refuse(id, "not_found"));
      }
      case "mail.list": {
        const holder = args.holder as
          { kind?: string; role_id?: string } | undefined;
        if (waiting.roleMail && holder?.kind === "role") {
          requests.push({ op, args });
          const before =
            typeof args.before === "string" ? args.before : undefined;
          const limit = Math.min(Number(args.limit), waiting.roleMail.pageSize);
          const matching = ofProject(waiting.thread ?? []).filter(
            ({ id, from, to }) =>
              (!before || id < before) &&
              ((from.kind === "role" && from.role_id === holder.role_id) ||
                (to.kind === "role" && to.role_id === holder.role_id)),
          );
          const messages = matching.slice(0, limit);
          const send = () =>
            reply(id, {
              messages,
              next: matching.length > limit ? messages.at(-1)?.id : null,
            });
          if (before && before === waiting.roleMail.holdBefore) {
            delete waiting.roleMail.holdBefore;
            waiting.held = send;
            return () => undefined;
          }
          return send;
        }
        return () =>
          reply(id, {
            messages: args.to_owner
              ? ofProject(waiting.questions).filter(
                  (item) => !waiting.answered.has(item.id),
                )
              : args.unread_raised
                ? ofProject(waiting.unread ?? []).filter(
                    (item) => !waiting.answered.has(item.id),
                  )
                : ofProject(waiting.thread ?? []).filter(
                    (item) => item.task_id === args.task_id,
                  ),
            next: null,
          });
      }
      case "dialogue.turn": {
        const action = args.action as {
          kind: string;
          request_id?: string;
          offset?: number;
        };
        const { kind } = action;
        const tab = String(args.terminal_id);
        let input_part: object | undefined;
        if (kind === "input") {
          const part = inputPart(tab, action);
          if (part === "hold") return () => undefined;
          if (part === "gone")
            return () => refuse(id, "conflict", { reason: "approval_changed" });
          if (part === "refuse") return () => refuse(id, "unavailable");
          input_part = part;
        }
        if (kind === "allow" && waiting.endedOnAllow) {
          delete waiting.permissions[tab];
          return () => refuse(id, "conflict", { reason: "approval_changed" });
        }
        if (kind === "submit") requests.push({ op, args });
        if (kind === "decide" || kind === "allow") {
          requests.push({ op, args });
          settlePermission(tab);
        }
        return () =>
          reply(id, {
            online: true,
            queued: 0,
            current: null,
            submission: null,
            approval: waiting.permissions[tab] ?? null,
            input_part,
          });
      }
      case "task.list": {
        const tasks = ofProject(waiting.tasks).filter(
          ({ not_done }) =>
            !args.not_done || (not_done?.items?.length && !not_done.seen_at),
        );
        return () => reply(id, { tasks, next: null });
      }
      case "task.not_done.seen": {
        requests.push({ op, args });
        const task = waiting.tasks.find((item) => item.id === args.task_id);
        if (!task?.not_done) return () => refuse(id, "not_found");
        if (args.at !== task.not_done.at) return () => reply(id, { task });
        const at = new Date().toISOString();
        task.not_done.seen_at = at;
        publish("task.updated", {
          task,
          event: {
            n: 1,
            task_id: task.id,
            project_id: task.project_id,
            kind: "updated",
            by: { kind: "owner" },
            at,
            data: { fields: ["not_done.seen_at"] },
          },
        });
        return () => reply(id, { task });
      }
      case "task.get": {
        const { task_id } = args.task as { task_id: string };
        const task = waiting.tasks.find((item) => item.id === task_id);
        return () => (task ? reply(id, { task }) : refuse(id, "not_found"));
      }
      case "task.events":
        return () =>
          reply(id, {
            events: waiting.events?.[String(args.task_id)] ?? [],
            next: null,
          });
      case "merge.check": {
        const check = waiting.checks[String((args.task_ids as string[])[0])];
        return () => (check ? reply(id, { check }) : refuse(id, "not_found"));
      }
      default:
        return undefined;
    }
  }
  let asked = 1;
  const probe: WaitingProbe = (action, id = "") => {
    if (action === "answer") {
      if (!settlePermission(id) && !settleApproval(id)) settleWaiting(id);
    } else if (action === "next") {
      // Another request of the tab takes the place of the one answered, and
      // the core publishes the tab with its id.
      const terminal = setup.terminals.find((item) => item.id === id);
      if (!waiting || !terminal?.agent) return;
      waiting.permissions[id] = {
        request_id: `request-${String(++asked)}`,
        tool: "Bash",
        input: '{"command":"npm test"}',
        can_allow: true,
      };
      const next = { ...terminal };
      delete next.waits;
      publishTab({
        ...next,
        agent: { ...terminal.agent, state: "waiting_approval" },
      });
    } else if (action === "release") {
      const held = waiting?.held;
      if (waiting) waiting.held = undefined;
      held?.();
    } else if (action === "deliver") {
      deliverAnswer(id);
    } else if (action === "ask") {
      const mail = waiting?.later?.find((item) => item.id === id);
      if (!waiting || !mail) return;
      // The core lists the newest first.
      waiting.questions = [mail, ...waiting.questions];
      publish("mail.updated", { message: mail });
    } else if (action === "mail") {
      const message = waiting?.roleMail?.updates.find((item) => item.id === id);
      if (!waiting || !message || !waiting.thread) return;
      waiting.thread = [
        message,
        ...waiting.thread.filter((item) => item.id !== id),
      ].sort((a, b) => b.id.localeCompare(a.id));
      publish("mail.updated", { message });
    } else if (action === "settle") {
      // Another role answered or read what had gone up to the owner. The core
      // publishes that message, and nothing from or to the owner.
      const mail = [
        ...(waiting?.questions ?? []),
        ...(waiting?.unread ?? []),
      ].find((item) => item.id === id);
      if (!waiting || !mail) return;
      waiting.answered.add(id);
      waiting.late.add(id);
      if (
        waiting.threadAnswers &&
        mail.kind === "question" &&
        mail.from.kind === "role" &&
        waiting.thread
      )
        waiting.thread = [
          {
            ...mail,
            id: `${id.slice(0, -1)}e`,
            from: mail.to,
            to: mail.from,
            kind: "answer",
            text: "Уже решили.",
            reply_to: id,
            sent_at: new Date().toISOString(),
            raised: undefined,
          },
          ...waiting.thread,
        ];
      publish("mail.updated", {
        message: { ...mail, delivery: { ...mail.delivery, state: "acked" } },
      });
    } else {
      waiting?.failing.clear();
      for (const whole of Object.values(waiting?.wholeInputs ?? {}))
        delete whole.stopAfter;
    }
  };
  Object.assign(window, { ADE_CONTROL_WAITING: probe });
  const publishTab: TerminalProbe = (published, preview) => {
    const terminal = withWait(published);
    if (preview && terminal.agent)
      setup.planPreviews = {
        ...setup.planPreviews,
        [terminal.agent.role_id]: preview,
      };
    const at = setup.terminals.findIndex((item) => item.id === terminal.id);
    setup.terminals[at] = terminal;
    publish("terminal.updated", { terminal });
  };
  Object.assign(window, { ADE_CONTROL_TERMINAL: publishTab });
  const changeTeam: TeamProbe = (change) => {
    if ("terminal" in change) {
      setup.terminals.push(change.terminal);
      publish("terminal.added", { terminal: change.terminal });
    } else if ("role" in change) {
      setup.roles.push(change.role);
      publish("role.added", { role: change.role });
    } else if ("roleGone" in change) {
      const at = setup.roles.findIndex(({ id }) => id === change.roleGone);
      setup.roles.splice(at, 1);
      publish("role.removed", { role_id: change.roleGone });
    } else {
      const at = setup.terminals.findIndex(
        ({ id }) => id === change.terminalGone,
      );
      setup.terminals.splice(at, 1);
      publish("terminal.removed", { terminal_id: change.terminalGone });
    }
  };
  Object.assign(window, { ADE_CONTROL_TEAM: changeTeam });
  const publishRole = (role: Common_AdapterRole) => {
    const at = roles.findIndex((item) => item.id === role.id);
    roles[at] = role;
    publish("role.updated", { role });
  };
  Object.assign(window, { ADE_CONTROL_ROLE: publishRole });
  const publishProjectRow: ProjectProbe = (project) => {
    const at = projects.findIndex((item) => item.id === project.id);
    projects[at] = project;
    publish("project.updated", { project });
  };
  Object.assign(window, { ADE_CONTROL_PROJECT: publishProjectRow });
  const setClients: ClientsProbe = (clients) => {
    setup.clients = clients;
  };
  Object.assign(window, { ADE_CONTROL_CLIENTS: setClients });
  const publishAccount: AccountProbe = (account) => {
    setup.accounts = [...(setup.accounts ?? []), account];
    publish("account.added", { account });
  };
  Object.assign(window, { ADE_CONTROL_ACCOUNT: publishAccount });
  const updateAccount: AccountProbe = (account) => {
    setup.accounts = setup.accounts?.map((item) =>
      item.id === account.id ? account : item,
    );
    publish("account.updated", { account });
  };
  Object.assign(window, { ADE_CONTROL_UPDATE_ACCOUNT: updateAccount });

  let initialBranchReadHeld = false;
  let branchSubscription: number | undefined;
  const branchReads = new Map<string, () => void>();
  const branchHolds = new Set<string>();
  const strictnessPlaces: Result<"strictness.get">["places"] = [
    {
      branch: null,
      strictness: { step: "usual", by: { kind: "core" }, at: setup.at },
      one_maker: false,
    },
  ];
  if (setup.branchPicker)
    Object.assign(window, {
      ADE_BRANCH_HOLD: (key: string) => branchHolds.add(key),
      ADE_BRANCH_READ_HELD: (key: string) => branchReads.has(key),
      ADE_BRANCH_ANSWER_HELD: (key: string) => {
        const answer = branchReads.get(key);
        branchReads.delete(key);
        answer?.();
      },
      ADE_BRANCH_UPDATE: (
        reading: Result<"project.branches">,
        projectId: string,
      ) => {
        if (!setup.branchPicker || branchSubscription === undefined) return;
        setup.branchPicker.reading = reading;
        send({
          t: "evt",
          sub: branchSubscription,
          ev: ++ev,
          name: "project.branches.updated",
          data: { project_id: projectId, revision: reading.revision },
        });
      },
    });

  const memoryStorage = "ade.test.memory-confirmed";
  let confirmedMemory = setup.memory?.persistConfirmation
    ? sessionStorage.getItem(memoryStorage) === "yes"
    : false;
  let firstMemoryConfirmation = true;
  function answer(id: number, op: string, args: Record<string, unknown>) {
    if (op === "project.register" && setup.memory?.registered) {
      requests.push({ op, args });
      projects.push(setup.memory.registered);
      return reply(id, {
        project: setup.memory.registered,
        outcome: "registered",
      });
    }
    if (
      setup.memory &&
      (op === "project.memory_preview" || op === "project.memory_confirm")
    ) {
      requests.push({ op, args });
      if (op === "project.memory_preview") {
        return reply(
          id,
          confirmedMemory ? setup.memory.after : setup.memory.before,
        );
      }
      if (firstMemoryConfirmation && setup.memory.rejectFirst) {
        firstMemoryConfirmation = false;
        return refuse(id, "invalid_argument", {
          reason: "memory_selection_changed",
        });
      }
      confirmedMemory = true;
      if (setup.memory.persistConfirmation)
        sessionStorage.setItem(memoryStorage, "yes");
      return reply(id, {});
    }
    if (setup.branchPicker) {
      const fixture = setup.branchPicker;
      switch (op) {
        case "events.subscribe":
          if (
            args.snapshot === false &&
            (args.topics as string[]).join() === "projects"
          ) {
            branchSubscription = 2;
            return reply(id, {
              sub: branchSubscription,
              cursor: { epoch: setup.epoch, ev },
            });
          }
          break;
        case "events.unsubscribe":
          if (args.sub === branchSubscription) branchSubscription = undefined;
          break;
        case "project.branches": {
          requests.push({ op, args });
          const query =
            typeof args.search === "string" ? args.search.toLowerCase() : "";
          const branches = fixture.reading.branches.filter(({ name, remote }) =>
            `${name} ${remote ?? ""}`.toLowerCase().includes(query),
          );
          const result = {
            ...fixture.reading,
            branches: branches.slice(0, 200),
            cut: branches.length > 200,
          };
          const key = query || String(args.refresh ?? "none");
          if (branchHolds.delete(key)) {
            branchReads.set(key, () => reply(id, result));
            return;
          }
          if (fixture.manualRead && !initialBranchReadHeld) {
            initialBranchReadHeld = true;
            Object.assign(window, {
              ADE_BRANCH_READ: () => {
                Object.assign(window, { ADE_BRANCH_READ: undefined });
                reply(id, result);
              },
            });
            return;
          }
          return reply(id, result);
        }
        case "project.branch.prepare": {
          requests.push({ op, args });
          const choice = fixture.reading.branches.find(
            ({ name, remote }) => name === args.name && remote === args.remote,
          );
          if (!choice || choice.name === "recently-deleted")
            return reply(id, { reason: "gone" });
          const result =
            choice.name === "refused"
              ? { reason: "sign_in_required" }
              : {
                  ref: choice.remote
                    ? `refs/remotes/${choice.remote}/${choice.name}`
                    : `refs/heads/${choice.name}`,
                };
          if (choice.on_disk) return reply(id, result);
          if (fixture.manualPrepare) {
            Object.assign(window, {
              ADE_BRANCH_FINISH: () => {
                Object.assign(window, { ADE_BRANCH_FINISH: undefined });
                reply(id, result);
              },
            });
            return;
          }
          return reply(id, result);
        }
        case "task.policy.get":
          return reply(id, { policy: fixture.policy });
        case "task.policy.set": {
          requests.push({ op, args });
          fixture.policy = args.policy as Result<"task.policy.get">["policy"];
          return reply(id, { policy: fixture.policy });
        }
        case "strictness.get":
          return reply(id, {
            places: strictnessPlaces,
            makers: ["anthropic", "openai"],
          });
        case "strictness.set": {
          requests.push({ op, args });
          const branch = args.branch as string | undefined;
          const index = strictnessPlaces.findIndex(
            (place) => place.branch === (branch ?? null),
          );
          if (index >= 0) strictnessPlaces.splice(index, 1);
          const step = args.step as
            | Result<"strictness.get">["places"][number]["strictness"]["step"]
            | null;
          const strictness =
            step === null
              ? null
              : ({ step, by: { kind: "core" }, at: setup.at } as const);
          if (strictness)
            strictnessPlaces.push({
              branch: branch ?? null,
              strictness,
              one_maker: false,
            });
          return reply(id, { strictness });
        }
        case "worktree.create": {
          requests.push({ op, args });
          const main = mainFolders(args.project_id)[0];
          if (!main) return refuse(id, "not_found");
          return reply(id, {
            worktree: {
              ...main,
              location: "sibling",
              origin: "ade",
              state: "ready",
              task: args.task,
            },
          });
        }
      }
    }
    if (
      op.startsWith("control.") ||
      op.endsWith(".set_control") ||
      op === "role.set_profile" ||
      op === "role.apply_permission_default" ||
      op === "role.recovery.set" ||
      op === "account.read_limits" ||
      op === "project.set_agent_mode" ||
      (op === "settings.set" &&
        (args.id === "terminal_history_lines" ||
          args.id === "new_roles_permission"))
    )
      requests.push({ op, args });
    // A paired phone calls only what its grants name (core-ipc 4.7).
    // `settings.set` is not among them, but for the one setting the phone changes (20).
    if (
      setup.phone &&
      !setup.phoneOps.includes(op) &&
      !(op === "settings.set" && args.id === "new_roles_permission")
    )
      return refuse(id, "permission_denied", { op, reason: "owner_only" });
    if (
      waiting?.roleMail &&
      ["event.wait", "mail.inbox", "mail.ack"].includes(op)
    )
      requests.push({ op, args });
    const listed = answerWaiting(id, op, args);
    if (listed) return listed();
    if (
      setup.accountMove &&
      [
        "account.list",
        "account.plan.get",
        "account.project.get",
        "account.move.get",
      ].includes(op)
    )
      requests.push({ op, args });
    switch (op) {
      case "core.status":
        return reply(id, { ...status, limits, control });
      case "decision.list":
        if (!setup.decisions) break;
        return reply(id, {
          decisions: setup.decisions.filter(
            (row) =>
              row.project_id === args.project_id &&
              row.withdrawn === (args.view === "withdrawn"),
          ),
          next_cursor: null,
        });
      case "events.subscribe":
        return reply(id, {
          sub: 1,
          cursor: { epoch: setup.epoch, ev },
          snapshot: {
            core: status,
            projects,
            terminals: setup.terminals,
            operations: [],
            worktrees: mainFolders(),
            accounts: setup.accounts,
          },
        });
      case "events.unsubscribe":
        return reply(id, {});
      case "terminal.list":
        if (setup.recordTerminalLists) requests.push({ op, args });
        return reply(id, { terminals: setup.terminals });
      case "agent.go_on": {
        if (!setup.lettersHeld) break;
        requests.push({ op, args });
        if (setup.lettersHeld === "refuses")
          return refuse(id, "conflict", { reason: "payer_changed" });
        if (setup.lettersHeld === "late") {
          if (latePress === undefined) latePress = id;
          else refuse(latePress, "conflict", { reason: "payer_changed" });
          return;
        }
        const { letters_held: _, ...rest } = setup.terminals.find(
          (item) => item.id === args.terminal_id,
        )!;
        publishTab(rest);
        return reply(id, {});
      }
      case "agent.stop":
        if (!setup.lettersHeld) break;
        requests.push({ op, args });
        return reply(id, {});
      case "worktree.list":
        return reply(id, { worktrees: mainFolders(args.project_id) });
      case "account.resolve":
        if (setup.resolveNoAccount) {
          // accounts/mod.rs: the client's default, or `no_account` with the client and, when it
          // has accounts that nobody made the default, `no_default`.
          const own = (setup.accounts ?? []).filter(
            (item) => item.client === args.client,
          );
          const chosen = own.find((item) => item.is_default);
          if (chosen)
            return reply(id, {
              account: chosen,
              binding: {
                account_id: chosen.id,
                client: chosen.client,
                resolved_by: "client_default",
              },
            });
          return refuse(id, "no_account", {
            client: args.client,
            ...(own.length ? { reason: "no_default" } : {}),
          });
        }
        if (!setup.fullLimit?.refusesResolve) break;
        if (setup.fullLimit.noDefault)
          return refuse(id, "no_account", {
            client: args.client,
            reason: "no_default",
            account_id: setup.fullLimit.account,
            confirm_full_limit: { read_at: setup.fullLimit.readAt },
          });
        return refuse(id, "account_unusable", {
          account_id: setup.fullLimit.account,
          reason: "vendor_limit_reached",
          resets_at: setup.fullLimit.resetsAt,
          confirm_full_limit: { read_at: setup.fullLimit.readAt },
        });
      case "account.list":
        return reply(id, {
          accounts: setup.accounts,
          pending_key_adds: setup.pendingKeyAdds,
        });
      case "account.key_check":
        if (setup.keyCheck) return reply(id, setup.keyCheck);
        break;
      case "account.key_cleanup":
        if (!setup.pendingKeyAdds) break;
        requests.push({ op, args });
        setup.pendingKeyAdds = setup.pendingKeyAdds.filter(
          (key) => key.op_id !== args.op_id,
        );
        return reply(id, {});
      case "account.move.preview":
        if (!setup.accountMove) break;
        return reply(id, { billing_route_verified: true });
      case "account.move":
        if (args.terminal_id !== setup.accountMove?.terminal_id) break;
        requests.push({ op, args });
        return reply(id, { move: setup.accountMove });
      case "account.move.get":
        if (args.move_id !== setup.accountMove?.move_id) break;
        return reply(id, { move: setup.accountMove });
      case "agent.local_models":
        if (!setup.localModels) break;
        // The server is still being asked.
        if (setup.localModels === "held") return;
        if (typeof setup.localModels === "string")
          return refuse(id, "unavailable", {
            what: "local_role",
            reason: setup.localModels === "key" ? "local_key" : "local_server",
          });
        // A case can have the server list other models from here on.
        if ("ADE_CONTROL_MODELS_GONE" in window)
          return reply(id, {
            ...setup.localModels,
            models: ["other", "another"].map((model) => ({
              id: model,
              context: 24000,
              tools: true,
            })),
          });
        return reply(id, setup.localModels);
      case "account.detect":
        if (!setup.clients) break;
        // A case can leave what the system has outstanding from here on.
        if ("ADE_CONTROL_HOLD_DETECT" in window) return;
        Object.assign(window, { ADE_CONTROL_DETECTIONS: ++detections });
        return reply(id, {
          clients: setup.clients,
          candidates: [],
          scan_partial: false,
        });
      case "usage.limits": {
        const limits = setup.usageLimits;
        if (!limits) break;
        if (limits === "refused") return refuse(id, "unavailable");
        const { project_id } = args;
        return reply(id, {
          ...limits,
          accounts: limits.accounts.map((account) => ({
            ...account,
            ...(project_id
              ? {
                  place: account.projects.some(
                    (project) => project.project_id === project_id,
                  )
                    ? "bound"
                    : "other",
                }
              : {}),
          })),
        });
      }
      case "account.project.get":
        return reply(id, {
          settings: {
            project_id: args.project_id,
            auto_move: false,
            allowed: [],
          },
        });
      case "account.plan.get":
        if (!setup.planPreviews) break;
        return reply(id, {
          revision: 1,
          mode: roles.some(
            (item) =>
              item.project_id === args.project_id &&
              setup.planPreviews?.[item.id],
          )
            ? "managed"
            : "legacy",
          plan: null,
          roles: [],
          limits: [],
        });
      case "account.plan.preview": {
        planQuestions.push(args);
        const named = setup.planPreviews?.[String(args.role_id)];
        if (!named) break;
        return reply(id, named);
      }
      case "role.list":
        return reply(id, {
          held_work: setup.heldWork?.filter(
            (item) => !args.project_id || item.project_id === args.project_id,
          ),
          roles: roles.filter(
            (item) => !args.project_id || item.project_id === args.project_id,
          ),
        });
      case "account.model_options":
        if (setup.hooksQuestion)
          return reply(id, {
            default_model: null,
            models: [],
            efforts: ["low", "high"],
            ...(setup.hooksQuestion.includes(
              String(args.account_id ?? args.role_id),
            )
              ? { codex_hooks_question: true }
              : {}),
          });
        if (!setup.launches) break;
        return reply(id, {
          default_model: "claude-opus-5-5",
          models: [
            {
              id: "claude-opus-5-5",
              output_micros_per_mtok: null,
              efforts: null,
            },
          ],
          efforts: [],
        });
      case "dialogue.turn":
        if (setup.dialogueTurn === undefined) break;
        return reply(id, {
          online: true,
          queued: 0,
          current: setup.dialogueTurn,
          submission: null,
          approval: null,
        });
      case "dialogue.read":
        if (setup.dialogueRead) return reply(id, setup.dialogueRead);
        if (setup.dialogueTurn === undefined) break;
        if (setup.dialogueItems)
          return reply(id, {
            state: "available",
            client: "claude_code",
            session_id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
            generation: 1,
            items: args.after === undefined ? setup.dialogueItems : [],
            start: 0,
            end: 1000,
            size: 1000,
            older: false,
            more: false,
          });
        return reply(id, {
          state: "unavailable",
          client: "claude_code",
          reason: "file_missing",
        });
      case "agent.start":
      case "agent.relaunch": {
        if (!setup.launches) break;
        requests.push({ op, args });
        if (setup.fullLimit) {
          const { account, readAt, resetsAt, chargeAfterFirstYes } =
            setup.fullLimit;
          const confirmation = args.confirm_full_limit as
            Common_ConfirmFullLimit | undefined;
          if (
            op === "agent.start" &&
            setup.fullLimit.noDefault &&
            !args.account_id
          )
            return refuse(id, "no_account", {
              client: args.client,
              reason: "no_default",
              ...(confirmation
                ? {}
                : {
                    account_id: account,
                    confirm_full_limit: { read_at: readAt },
                  }),
            });
          const mayChargeExtra =
            setup.fullLimit.mayChargeExtra ||
            (chargeAfterFirstYes && confirmation?.read_at === readAt);
          if (
            confirmation?.read_at !== readAt ||
            (mayChargeExtra && !confirmation.confirm_extra_charge)
          )
            return refuse(id, "account_unusable", {
              account_id: account,
              reason: setup.fullLimit.reason ?? "vendor_limit_reached",
              resets_at: resetsAt,
              confirm_full_limit: {
                read_at: readAt,
                ...(args.session === "resume" &&
                  setup.fullLimit.paidElsewhere && {
                    paid_elsewhere: setup.fullLimit.paidElsewhere,
                  }),
                ...(setup.fullLimit.fresh ? { fresh: true } : {}),
                ...(setup.fullLimit.staleUndated
                  ? { stale_undated: true }
                  : {}),
                ...(mayChargeExtra ? { may_charge_extra: true } : {}),
              },
            });
        }
        if (setup.unknownLimit) {
          const { account, name, offerId, mayChargeExtra } = setup.unknownLimit;
          const confirm = args.confirm_unknown_limit as
            Common_ConfirmUnknownLimit | undefined;
          if (
            confirm?.offer_id !== offerId ||
            args.expect_account_id !== account ||
            Boolean(confirm.confirm_extra_charge) !== mayChargeExtra
          )
            return refuse(id, "account_unusable", {
              account_id: account,
              client: setup.accounts?.find(({ id }) => id === account)?.client,
              reason: "vendor_limit_unknown",
              confirm_unknown_limit: {
                offer_id: offerId,
                ...(args.session === "resume" &&
                  setup.unknownLimit.paidElsewhere && {
                    paid_elsewhere: setup.unknownLimit.paidElsewhere,
                  }),
                account_name: name,
                may_charge_extra: mayChargeExtra,
              },
            });
          const current = setup.terminals.find(
            (tab) => tab.agent?.role_id === args.role_id,
          );
          const currentAccount = current?.accounts?.find(
            (binding) => binding.client === current?.agent?.session.client,
          )?.account_id;
          if (
            current &&
            current.generation !== args.expect_generation &&
            currentAccount &&
            currentAccount !== account
          ) {
            setup.unknownLimit = undefined;
            return refuse(id, "conflict", {
              reason: "account_changed",
              expected_account_id: account,
              account_id: currentAccount,
              current: current.generation,
            });
          }
          if (setup.unknownLimit.nextOfferId) {
            setup.unknownLimit.offerId = setup.unknownLimit.nextOfferId;
            delete setup.unknownLimit.nextOfferId;
            return refuse(id, "conflict", {
              reason: "unknown_limit_offer_changed",
            });
          }
        }
        const launch = setup.launches.shift();
        // accounts.md 3.1: no account of the client, refused before anything starts.
        if (launch === "no_account")
          return refuse(id, "no_account", { client: args.client });
        if (typeof launch === "object" && "chooseFullAccountAt" in launch)
          return refuse(id, "no_account", {
            reason: launch.withoutPlan ? "no_default" : "vendor_limit_reached",
            retry_at: launch.chooseFullAccountAt,
            choose_full_account: true,
          });
        if (typeof launch === "object" && "unusable" in launch)
          return refuse(id, "account_unusable", {
            account_id: launch.account,
            reason: launch.unusable,
          });
        if (typeof launch === "object")
          return refuse(id, "account_unusable", {
            account_id: launch.account,
            reason: "account_held",
            until: launch.held,
          });
        // recovery.md: the wait the restart answers has gone meanwhile.
        if (launch === "local_server")
          return refuse(id, "unavailable", {
            what: "local_role",
            reason: "local_server",
          });
        if (launch === "draft_possible")
          return refuse(
            id,
            "not_idle",
            { reason: "draft_possible" },
            false,
            true,
          );
        if (launch === "wait_over")
          return refuse(id, "conflict", { reason: "wait_over" });
        if (launch !== "started" && launch !== "spawn_failed")
          return refuse(id, "unavailable", {
            what: "managed_dialogue",
            reason: "package_unavailable",
          });
        const start =
          op === "agent.start"
            ? (args as unknown as Args<"agent.start">)
            : undefined;
        const template = setup.terminals.find((item) => item.agent);
        const before = start
          ? undefined
          : setup.terminals.find(
              (item) => item.agent?.role_id === args.role_id,
            );
        const source = before ?? template;
        if (!source?.agent) return refuse(id, "not_found");
        const next = `01a254bc-f780-7009-8009-${String(ev).padStart(12, "0")}`;
        const role: Common_AdapterRole | undefined = start
          ? {
              ...roles[0]!,
              ...start.role,
              id: next,
              project_id: start.project_id,
              client: start.client ?? "claude_code",
              ...(start.local && { local: start.local }),
              terminal_id: next,
              state: "starting" as const,
            }
          : roles.find((item) => item.id === args.role_id);
        if (!role) return refuse(id, "not_found");
        if (
          setup.mailRelaunchOrder === "settled-first" &&
          args.read_mail &&
          before?.waits
        ) {
          // The last letter is taken before the stop. The reply carries the
          // original generation and the clearing event follows it.
          const terminal = { ...before };
          delete terminal.waits;
          delete terminal.unread_mail;
          delete terminal.unread_mail_count;
          delete terminal.unread_mail_from_owner;
          delete terminal.read_waiting_mail;
          setup.terminals[setup.terminals.indexOf(before)] = terminal;
          heldRelaunches.push(() => publish("terminal.updated", { terminal }));
          return reply(id, { role, terminal });
        }
        if (start && setup.available) {
          const key = start.role.key;
          const existing = roles.find(
            (item) =>
              item.project_id === start.project_id &&
              item.key === key &&
              item.removed_at === null,
          );
          role.control = {
            ...(role.control ?? {
              started_by: { kind: "owner" },
              keep: null,
              launch: null,
            }),
            set:
              existing?.control?.set ??
              start.control?.set ??
              (key === "pm" || key === "lead" || key === "agent"
                ? key
                : "worker"),
          };
        }
        const inherited = source.agent.notes.includes("managed_dialogue");
        const managed = args.managed ?? (before ? inherited : false);
        const terminal: Common_Terminal = {
          ...source,
          id: before?.id ?? next,
          project_id: role.project_id,
          title: role.title,
          title_user: role.title,
          state: "running",
          exit: null,
          generation: before ? before.generation + 1 : 1,
          waits: undefined,
          // The core says it of a stopped tab only (tasks.md 2.8).
          handed_in: undefined,
          unread_mail: before?.unread_mail,
          unread_mail_count: before?.unread_mail_count,
          agent: {
            ...source.agent,
            role_id: role.id,
            client: role.client,
            state: "waiting_input",
            notes: managed ? ["managed_dialogue"] : [],
          },
        };
        if (before) setup.terminals[setup.terminals.indexOf(before)] = terminal;
        else {
          setup.terminals.push(terminal);
          roles.push(role);
          publish("role.added", { role });
        }
        // control.md 4.1: the request's profile is saved with the launch.
        const patch = args.profile as Common_RoleProfileInput | undefined;
        if (patch) saveProfile(role, patch);
        if (role.profile) terminal.agent!.profile = role.profile;
        else delete terminal.agent!.profile;
        if (launch === "spawn_failed") {
          // core-ipc 4.5.3: the start was admitted, so its role and tab stay.
          role.state = "ended";
          terminal.state = "exited";
          terminal.exit = {
            status: { kind: "unknown" },
            reason: "spawn_failed",
            forced: false,
            at: new Date().toISOString(),
          };
          terminal.agent!.state = "ended";
          terminal.agent!.session = {
            ...terminal.agent!.session,
            id: null,
            resumable: false,
          };
          publish("role.updated", { role });
          publish("terminal.updated", { terminal });
          return refuse(id, "spawn_failed", { platform_code: "os" }, true);
        }
        if (setup.mailRelaunchOrder && args.read_mail && before?.waits) {
          delete terminal.deaf;
          delete terminal.read_waiting_mail;
          terminal.waits = {
            ...before.waits,
            id: "unread:" + String(terminal.generation) + ":1796718390000",
          };
          const update = () => publish("terminal.updated", { terminal });
          const accept = () => reply(id, { role, terminal });
          if (setup.mailRelaunchOrder === "event-first") {
            heldRelaunches.push(accept);
            return update();
          }
          heldRelaunches.push(update);
          return accept();
        }
        publish("terminal.updated", { terminal });
        return reply(id, { role, terminal });
      }
      case "role.remove": {
        const tab = setup.terminals.find(
          (item) => item.agent?.role_id === args.role_id,
        );
        if (tab?.exit?.reason !== "spawn_failed") break;
        requests.push({ op, args });
        const at = roles.findIndex((item) => item.id === args.role_id);
        const { project_id } = roles[at]!;
        setup.terminals.splice(setup.terminals.indexOf(tab), 1);
        roles.splice(at, 1);
        publish("terminal.removed", { terminal_id: tab.id });
        publish("role.removed", { role_id: args.role_id, project_id });
        return reply(id, { role_id: args.role_id });
      }
      case "control.approval.list":
        return reply(id, { approvals });
      case "control.approval.decide": {
        const found = approvals.find((item) => item.id === args.approval_id);
        if (!found) return refuse(id, "not_found");
        if (found.state !== "pending")
          return refuse(id, "conflict", { state: found.state });
        if (setup.expireOnDecide) {
          found.state = "expired";
          publish("control.approval.updated", { approval: found });
          return refuse(id, "conflict", { state: found.state });
        }
        found.state = args.decision === "approve" ? "approved" : "denied";
        found.decided_at = new Date().toISOString();
        if (setup.loseDecideReply) {
          offline = true;
          return drop();
        }
        publish("control.approval.updated", { approval: found });
        const letter = setup.letters?.[found.id];
        return reply(id, { approval: found, ...(letter && { letter }) });
      }
      case "control.overage.list":
        return reply(id, { consents });
      case "control.overage.set": {
        if (setup.refuseConsent) return refuse(id, "internal");
        const accountId = String(args.account_id);
        consents = consents.filter((item) => item.account_id !== accountId);
        if (args.allowed)
          consents.push({
            account_id: accountId,
            overage: "unknown",
            consented_at: new Date().toISOString(),
            in_force: true,
          });
        return reply(id, { consents });
      }
      case "control.session.list":
        return reply(id, { sessions });
      case "control.session.end": {
        const found = sessions.find((item) => item.name === args.name);
        if (!found) return refuse(id, "not_found");
        sessions = sessions.filter((item) => item !== found);
        publish("control.session.updated", { session: found, ended: true });
        return reply(id, { session: found });
      }
      case "agent.handover_pack": {
        const files = setup.handoverFiles;
        if (!files) break;
        if (
          args.target &&
          typeof args.target === "object" &&
          "local" in args.target
        )
          requests.push({ op, args });
        return reply(
          id,
          args.handover_id
            ? {
                handover_id: args.handover_id,
                pack_sha256: "b".repeat(64),
                changed: false,
                pack_kept: true,
                parts: [],
                files,
              }
            : {
                estimate: true,
                resume: {
                  available: true,
                  via: "relaunch",
                  reasons: [],
                  checked: [],
                  deferred: [],
                },
                note: {
                  possible_after_wait: false,
                  eligible_now: false,
                  reason: "not_running",
                },
                confirm_default: false,
                parts: [],
              },
        );
      }
      case "role.set_profile": {
        const found = roles.find((item) => item.id === args.role_id);
        if (!found) return refuse(id, "not_found");
        const end = (how: HeldEnd) => {
          if (how === "read") return publish("role.updated", { role: found });
          if (how === "locked")
            return refuse(
              id,
              "store_unavailable",
              { state: "locked" },
              false,
              true,
            );
          saveProfile(found, args as Common_RoleProfileInput);
          reply(id, { role: found });
        };
        if (setup.holdLanguage) heldLanguage = end;
        else end("save");
        return;
      }
      case "role.apply_permission_default": {
        if (setup.settingChanges) {
          status.new_roles_permission =
            args.permission === "full" ? "default" : "full";
          publish("core.updated", status);
        }
        if (args.permission !== status.new_roles_permission)
          return refuse(id, "conflict", { state: "setting_changed" });
        const counts = { changed: 0, unchanged: 0, unsupported: 0 };
        for (const role of roles) {
          if ((role.profile?.permission ?? "default") === args.permission)
            counts.unchanged += 1;
          else {
            counts.changed += 1;
            saveProfile(role, {
              permission: args.permission as "default" | "full",
            });
          }
        }
        return reply(id, counts);
      }
      case "role.set_control": {
        const found = roles.find((item) => item.id === args.role_id);
        if (!found?.control) return refuse(id, "not_found");
        found.control = {
          ...found.control,
          ...(args.set === undefined ? {} : { set: args.set as never }),
          ...(typeof args.idle_compaction === "boolean"
            ? { idle_compaction: args.idle_compaction }
            : {}),
          ...(typeof args.restart_path === "string"
            ? { restart_path: args.restart_path }
            : {}),
          ...(typeof args.corrections_path === "string"
            ? { corrections_path: args.corrections_path }
            : {}),
        };
        publish("role.updated", { role: found });
        return reply(id, { role: found });
      }
      case "role.recovery.set": {
        const found = roles.find((item) => item.id === args.role_id);
        if (!found) return refuse(id, "not_found");
        const before = found.recovery;
        if ((before?.revision ?? 0) !== args.expect_revision)
          return refuse(id, "conflict", { reason: "stale_revision" });
        const authority = args.authority as Common_RoleRecovery["authority"];
        found.recovery = {
          on_reboot: Boolean(args.on_reboot),
          on_reset: Boolean(args.on_reset),
          on_crash: Boolean(args.on_crash),
          pm_role_id: (args.pm_role_id as string | undefined) ?? null,
          authority,
          revision:
            (before?.revision ?? 0) +
            (authority === (before?.authority ?? "none") ? 0 : 1),
          duty_role_id:
            authority === "duty"
              ? ((args.duty_role_id as string | undefined) ?? null)
              : null,
          state: before?.state ?? "idle",
          cause: before?.cause ?? null,
          attempts: before?.attempts ?? 0,
          waiting: before?.waiting ?? null,
          next_check_at: before?.next_check_at ?? null,
          deadline_at: before?.deadline_at ?? null,
          last: before?.last ?? null,
        };
        publish("role.updated", { role: found });
        return reply(id, { role: found });
      }
      case "project.ci":
        return setup.ci
          ? reply(id, setup.ci)
          : refuse(id, "unsupported", { what: op });
      case "project.set_agent_mode": {
        const found = projects.find((item) => item.id === args.project_id);
        if (!found) return refuse(id, "not_found");
        found.agent_mode = args.mode as never;
        publish("project.updated", { project: found });
        return reply(id, { project: found });
      }
      case "settings.set": {
        if (args.id === "new_roles_permission") {
          status.new_roles_permission = args.value as "default" | "full";
          publish("core.updated", status);
          return reply(id, { value: args.value, configured: true });
        }
        // core-ipc 24.1: of the others the bridge answers the terminal history only.
        if (args.id !== "terminal_history_lines")
          return refuse(id, "unsupported", { what: op });
        const found = projects.find((item) => item.id === args.project_id);
        if (!found) return refuse(id, "not_found");
        const lines = args.value;
        if (
          typeof lines !== "number" ||
          !Number.isInteger(lines) ||
          lines < 0 ||
          lines > 10_000
        )
          return refuse(id, "invalid_argument", {
            expected: "an integer from 0 to 10000",
          });
        found.terminal_history_lines = lines;
        publish("project.updated", { project: found });
        return reply(id, { value: lines, configured: true });
      }
      default:
        if (
          op === "search.query" &&
          searchTexts &&
          typeof args.text === "string"
        ) {
          const query =
            args.text === searchTexts[0]
              ? "first"
              : args.text === searchTexts[1]
                ? "next"
                : null;
          if (query) {
            recordSearch("request", query, id);
            const sendRefusal = () => {
              recordSearch("refusal", query, id);
              refuse(id, "unsupported", { what: op });
            };
            if (query === "first" && !firstSearchSeen) {
              firstSearchSeen = true;
              heldSearch = sendRefusal;
              return;
            }
            return sendRefusal();
          }
        }
    }
    return refuse(id, "unsupported", { what: op });
  }

  Object.assign(window, {
    isTauri: true,
    ADE_CONTROL_REQUESTS: requests,
    ADE_CONTROL_PLAN_QUESTIONS: planQuestions,
    ADE_CONTROL_ONLINE: () => {
      offline = false;
    },
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "core_open":
            if (offline) throw new Error("the core is not reachable");
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send": {
            const body = args as Uint8Array;
            const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
              t: string;
              id: number;
              op: string;
              args: Record<string, unknown>;
            };
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features,
                limits,
                principal: setup.phone
                  ? {
                      kind: "phone",
                      via: "phone-session",
                      device_id: "01a254bc-f780-7005-8005-5eed0000000c",
                    }
                  : { kind: "owner", via: "peer" },
                grants: [
                  {
                    ops: setup.phone ? setup.phoneOps : ["*"],
                    scope: { kind: "all" },
                  },
                ],
              });
            if (holdRoleList && frame.t === "req" && frame.op === "role.list") {
              heldLists.push(() => answer(frame.id, frame.op, frame.args));
              return null;
            }
            if (
              setup.holdRelaunch &&
              frame.t === "req" &&
              frame.op === "agent.relaunch"
            ) {
              heldRelaunches.push(() => answer(frame.id, frame.op, frame.args));
              return null;
            }
            if (frame.t === "req") answer(frame.id, frame.op, frame.args);
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

/** Installs the fake core before the page loads. */
export async function addControlCore(page: Page, setup: ControlSetup) {
  await addCoreBridge<BridgeSetup>(page, controlBridge, {
    ...setup,
    epoch,
    at: ago(60),
    projects: setup.waiting?.projects ?? [teamProject, singleProject],
    terminals: setup.waiting?.terminals ?? setup.terminals ?? terminals,
    roles: setup.roles ?? roles,
    phoneOps: setup.refusedStarts
      ? [...phoneOps, "agent.refused_start.get", "agent.refused_start.dismiss"]
      : phoneOps,
    accounts: (setup.accounts ?? accounts).map((item) => {
      const overage = setup.overage?.[item.id];
      const limits = setup.limits?.[item.id];
      return {
        ...item,
        ...(overage ? { overage } : {}),
        ...(limits ? { limits } : {}),
      };
    }),
  });
}

export function controlPaletteSearch(page: Page, release = false) {
  return page.evaluate(
    (release) =>
      (
        window as unknown as { ADE_CONTROL_PALETTE_SEARCH: PaletteSearchProbe }
      ).ADE_CONTROL_PALETTE_SEARCH(release),
    release,
  );
}

export function heldRelaunches(page: Page, release = false) {
  return page.evaluate(
    (shouldRelease) =>
      (
        window as unknown as {
          ADE_RELEASE_RELAUNCH: (release: boolean) => number;
        }
      ).ADE_RELEASE_RELAUNCH(shouldRelease),
    release,
  );
}

export function heldRoleLists(page: Page, release = false) {
  return page.evaluate(
    (release) =>
      (
        window as unknown as {
          ADE_RELEASE_ROLE_LIST: (release: boolean) => number;
        }
      ).ADE_RELEASE_ROLE_LIST(release),
    release,
  );
}

/** Lets the held `role.set_profile` go on, or shows the role meanwhile; false when none is held. */
export function releaseLanguage(page: Page, end: HeldEnd = "save") {
  return page.evaluate(
    (end) =>
      (
        window as unknown as {
          ADE_CONTROL_RELEASE_LANGUAGE: (end: HeldEnd) => boolean;
        }
      ).ADE_CONTROL_RELEASE_LANGUAGE(end),
    end,
  );
}

/** The core is reachable again after `loseDecideReply` dropped the line. */
export async function controlOnline(page: Page) {
  await page.evaluate(() =>
    (
      window as unknown as { ADE_CONTROL_ONLINE: () => void }
    ).ADE_CONTROL_ONLINE(),
  );
}

/** Acts in the page's core: an answer given elsewhere, or a list that reads again. */
export async function waitingCore(
  page: Page,
  action: WaitingAction,
  id?: string,
) {
  await page.evaluate(
    ({ action, id }) =>
      (
        window as unknown as { ADE_CONTROL_WAITING: WaitingProbe }
      ).ADE_CONTROL_WAITING(action, id),
    { action, id },
  );
}

/** The core publishes a tab as it is now: restarted, lost, another state. */
export function publishTerminal(
  page: Page,
  terminal: Common_Terminal,
  preview?: Result<"account.plan.preview">,
) {
  return page.evaluate(
    ({ terminal, preview }) =>
      (
        window as unknown as { ADE_CONTROL_TERMINAL: TerminalProbe }
      ).ADE_CONTROL_TERMINAL(terminal, preview),
    { terminal, preview },
  );
}

/** The core publishes one step of a role that joins the team or leaves it. */
export function changeTeam(page: Page, change: TeamChange) {
  return page.evaluate(
    (change) =>
      (window as unknown as { ADE_CONTROL_TEAM: TeamProbe }).ADE_CONTROL_TEAM(
        change,
      ),
    change,
  );
}

/** The core says that `endedMove` has ended, and nothing else of its tab. */
export function endMove(page: Page) {
  return page.evaluate(() =>
    (
      window as unknown as { ADE_CONTROL_END_MOVE: () => void }
    ).ADE_CONTROL_END_MOVE(),
  );
}

/** The core publishes a project as it is now: paused, its folder missing. */
export function publishProject(page: Page, project: Common_Project) {
  return page.evaluate(
    (project) =>
      (
        window as unknown as { ADE_CONTROL_PROJECT: ProjectProbe }
      ).ADE_CONTROL_PROJECT(project),
    project,
  );
}

/** From now on `account.detect` finds these clients, as after an installation. */
export function detectClients(page: Page, clients: Common_AccountClientInfo[]) {
  return page.evaluate(
    (clients) =>
      (
        window as unknown as { ADE_CONTROL_CLIENTS: ClientsProbe }
      ).ADE_CONTROL_CLIENTS(clients),
    clients,
  );
}

/** The core publishes an account that was added, as after the accounts panel. */
export function addAccount(page: Page, account: Common_Account) {
  return page.evaluate(
    (account) =>
      (
        window as unknown as { ADE_CONTROL_ACCOUNT: AccountProbe }
      ).ADE_CONTROL_ACCOUNT(account),
    account,
  );
}

/** The core publishes a fresh reading for an existing account. */
export function updateAccount(page: Page, account: Common_Account) {
  return page.evaluate(
    (account) =>
      (
        window as unknown as { ADE_CONTROL_UPDATE_ACCOUNT: AccountProbe }
      ).ADE_CONTROL_UPDATE_ACCOUNT(account),
    account,
  );
}

/** What the page asked `account.plan.preview`, in order. */
export function planQuestions(page: Page): Promise<Record<string, unknown>[]> {
  return page.evaluate(
    () =>
      (
        window as unknown as {
          ADE_CONTROL_PLAN_QUESTIONS: Record<string, unknown>[];
        }
      ).ADE_CONTROL_PLAN_QUESTIONS,
  );
}

/** The control requests the page sent, in order. */
export function controlRequests(
  page: Page,
): Promise<{ op: string; args: Record<string, unknown> }[]> {
  return page.evaluate(
    () =>
      (
        window as unknown as {
          ADE_CONTROL_REQUESTS: { op: string; args: Record<string, unknown> }[];
        }
      ).ADE_CONTROL_REQUESTS,
  );
}

/** The core publishes this role's new state without changing its terminal. */
export function publishRole(page: Page, role: Common_AdapterRole) {
  return page.evaluate(
    (role) =>
      (
        window as unknown as {
          ADE_CONTROL_ROLE: (role: Common_AdapterRole) => void;
        }
      ).ADE_CONTROL_ROLE(role),
    role,
  );
}
