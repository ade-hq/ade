// Role control on demo data (control.md section 10): approvals that wait in
// «Ждёт вас», the consents of a project and the sessions of callers outside.
// The owner's decisions change only this page's copy; times are relative to
// when the page opened, so the cards always read as fresh.
import { createSignal } from "solid-js";
import type {
  Common_ControlApproval,
  Common_ControlConsent,
  Common_ControlSession,
} from "../ipc/wire.generated";
import type { DemoDataset } from "./demo-fixtures";
import type {
  ControlAccount,
  ControlActions,
  ControlState,
} from "./projects-source";

const minute = 60_000;
/** control.md 5.2: an approval waits 12 hours (`approval_pending_ms`). */
const pendingMs = 12 * 60 * minute;
/** control.md 3.4: a session lasts 7 days (`cli_session_ms`). */
const sessionMs = 7 * 24 * 60 * minute;

const accounts: Readonly<Record<string, ControlAccount>> = {
  "demo-claude-main": {
    label: "Claude, основной",
    client: "claude_code",
    kind: "subscription",
    overage: "unknown",
  },
  "demo-claude-night": {
    label: "Claude, ночной",
    client: "claude_code",
    kind: "subscription",
    overage: "possible",
  },
  "demo-codex-api": {
    label: "Codex по ключу",
    client: "codex",
    kind: "api_key",
    overage: "none",
  },
};

const brief = [
  "Задача F-412: экран оплаты в мобильном приложении.",
  "Первым делом выполни `ade context` и вставь ответ в отчёт.",
  "Сделай форму карты по макету из задачи, проверь ввод срока и CVC.",
  "Тесты и скриншоты на 390 и 1440 px приложи к отчёту.",
  "Отчёт приложи к задаче, последняя строка: Ready: F-412 <commit>.",
].join("\n");

/** A brief that runs past what a card shows (control.md 5.3: 2,000 characters). */
const longBrief = Array.from(
  { length: 30 },
  (_, index) =>
    `${String(index + 1)}. Шаг проверки платёжного шлюза: сверить ответ банка с журналом, записать расхождения и время ответа в отчёт.`,
)
  .join("\n")
  .slice(0, 2_000);

interface Spec {
  project: string;
  minutesAgo: number;
  approval: Omit<
    Common_ControlApproval,
    "id" | "project_id" | "state" | "created_at" | "expires_at" | "decided_at"
  >;
}

const lead = (title: string) =>
  ({
    kind: "role",
    role_id: "demo-role-lead",
    key: "lead",
    title,
  }) as const;

/**
 * Approvals of an ordinary day, in two of the worst dataset's projects. The
 * demo dataset keeps none waiting: its section «Обзор» says what will be
 * there, and «Ждёт вас» on «Лотос» holds only the team's tasks.
 */
function everydaySpecs(): readonly Spec[] {
  const ya = "ya";
  return [
    {
      project: ya,
      minutesAgo: 3,
      approval: {
        requester: lead("Лид разработки"),
        op: "agent.start",
        reasons: ["overage_account"],
        subject: {
          terms: {
            set: "worker",
            client: "claude_code",
            account_id: "demo-claude-main",
            account_kind: "subscription",
            overage: "unknown",
            model: "claude-opus-5-5",
            effort: "high",
          },
          role_key: "dev-4",
          role_title: "Разработчик 4",
          account_label: "Claude, основной",
          worktree_path: `~/project/.worktrees/${ya}/f-412-payment-screen`,
          branch: `${ya}/f-412-payment-screen`,
          text: brief,
        },
      },
    },
    {
      project: ya,
      minutesAgo: 18,
      approval: {
        requester: { kind: "cli" },
        op: "worktree.remove",
        reasons: ["cli_write", "external_worktree"],
        subject: {
          terms: { worktree_id: `worst-${ya}:external` },
          worktree_path: `~/old/${ya}-hotfix`,
          branch: `${ya}/hotfix-login`,
        },
      },
    },
    {
      project: "shuju-tongbu-fuwu",
      minutesAgo: 41,
      approval: {
        requester: { kind: "cli" },
        op: "control.session.open",
        reasons: ["cli_session"],
        subject: {
          terms: { set: "lead", session_name: "night-lead" },
          session_expires_at: new Date(Date.now() + sessionMs).toISOString(),
        },
      },
    },
  ];
}

function demoSpecs(dataset: DemoDataset): readonly Spec[] {
  if (dataset !== "worst") return [];
  const project = "integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv";
  return [
    ...everydaySpecs(),
    {
      project,
      minutesAgo: 1,
      approval: {
        requester: lead(
          "Ведущий разработчик интеграции платёжного шлюза фермерских хозяйств",
        ),
        op: "agent.start",
        reasons: ["api_account", "standing_role"],
        subject: {
          terms: {
            set: "lead",
            client: "codex",
            account_id: "demo-codex-api",
            account_kind: "api_key",
            overage: "none",
            model: null,
            effort: null,
          },
          role_key: "lead-payments-gateway-reconciliation",
          role_title: "Лид сверки платежей",
          account_label: "Codex по ключу",
          text: longBrief,
          text_truncated: true,
        },
      },
    },
    {
      project,
      minutesAgo: 4,
      approval: {
        requester: { kind: "cli", session: "night-lead" },
        op: "agent.relaunch",
        reasons: ["overage_account"],
        subject: {
          terms: {
            set: "worker",
            client: "claude_code",
            account_id: "demo-claude-night",
            account_kind: "subscription",
            overage: "possible",
            model: "claude-sonnet-5-5",
            effort: "medium",
          },
          role_key: "dev-2",
          role_title: "Разработчик 2",
          account_label: "Claude, ночной",
        },
      },
    },
    {
      project,
      minutesAgo: 9,
      approval: {
        requester: lead("Лид"),
        op: "worktree.remove",
        reasons: ["ignored_files"],
        subject: {
          terms: { worktree_id: "worst-w-1", ignored_digest: "demo" },
          worktree_path:
            "~/project/.worktrees/integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv/f-9001-reconciliation-report-for-regional-cooperatives",
          branch:
            "payments/f-9001-reconciliation-report-for-regional-cooperatives",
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
      },
    },
    ...Array.from({ length: 7 }, (_, index): Spec => {
      const number = String(index + 1);
      return {
        project,
        minutesAgo: 12 + index * 7,
        approval: {
          requester: { kind: "cli" },
          op: index % 2 === 0 ? "agent.stop" : "terminal.send",
          reasons: ["cli_write"],
          subject: {
            terms: {},
            role_key: `dev-${number}`,
            role_title: `Разработчик ${number}`,
            ...(index % 2 === 0
              ? {}
              : { text: "Проверь CI на своей ветке и допиши отчёт." }),
          },
        },
      };
    }),
  ];
}

function approvalsOf(dataset: DemoDataset): Common_ControlApproval[] {
  const now = Date.now();
  return demoSpecs(dataset).map((spec, index) => {
    const created = now - spec.minutesAgo * minute;
    return {
      ...spec.approval,
      id: `${dataset}-approval-${String(index + 1)}`,
      project_id: `${dataset}-${spec.project}`,
      state: "pending",
      created_at: new Date(created).toISOString(),
      expires_at: new Date(created + pendingMs).toISOString(),
      decided_at: null,
    };
  });
}

function sessionsOf(dataset: DemoDataset): Common_ControlSession[] {
  if (dataset !== "demo" && dataset !== "worst") return [];
  const now = Date.now();
  const opened = (days: number) => new Date(now - days * 24 * 60 * minute);
  const session = (
    name: string,
    project: string,
    set: Common_ControlSession["set"],
    days: number,
  ): Common_ControlSession => ({
    name,
    project_id: `${dataset}-${project}`,
    set,
    created_at: opened(days).toISOString(),
    expires_at: new Date(opened(days).getTime() + sessionMs).toISOString(),
  });
  return dataset === "demo"
    ? [session("lotos-lead", "lotos", "lead", 2)]
    : [
        session(
          "payments-gateway-night-duty-for-regional-cooperatives",
          "integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv",
          "duty",
          6,
        ),
        session("pm-ya", "ya", "pm", 1),
      ];
}

function consentsOf(
  dataset: DemoDataset,
): Map<string, Common_ControlConsent[]> {
  const at = new Date(Date.now() - 26 * 60 * minute).toISOString();
  if (dataset === "demo")
    return new Map([
      [
        "demo-lotos",
        [
          {
            account_id: "demo-claude-night",
            overage: "possible",
            consented_at: at,
            in_force: true,
          },
        ],
      ],
    ]);
  return new Map();
}

/** The demo's role control: offered, with each dataset's own cards. */
export function createDemoControl(dataset: DemoDataset): () => ControlState {
  const [approvals, setApprovals] = createSignal(approvalsOf(dataset));
  const [sessions, setSessions] = createSignal(sessionsOf(dataset));
  const consents = consentsOf(dataset);
  const actions: ControlActions = {
    rolesReady: () => true,
    approvals,
    decide(approvalId, decision) {
      const found = approvals().find((item) => item.id === approvalId);
      if (!found || found.state !== "pending")
        return Promise.reject(new Error(`No pending approval ${approvalId}`));
      const decided: Common_ControlApproval = {
        ...found,
        state: decision === "approve" ? "approved" : "denied",
        decided_at: new Date().toISOString(),
      };
      setApprovals((items) =>
        items.map((item) => (item.id === approvalId ? decided : item)),
      );
      return Promise.resolve(decided);
    },
    readApproval: (approvalId) =>
      Promise.resolve(approvals().find((item) => item.id === approvalId)),
    consents: (projectId) => Promise.resolve(consents.get(projectId) ?? []),
    setConsent(projectId, accountId, allowed) {
      const others = (consents.get(projectId) ?? []).filter(
        (item) => item.account_id !== accountId,
      );
      const overage = accounts[accountId]?.overage;
      const next =
        allowed && (overage === "possible" || overage === "unknown")
          ? [
              ...others,
              {
                account_id: accountId,
                overage,
                consented_at: new Date().toISOString(),
                in_force: true,
              },
            ]
          : others;
      consents.set(projectId, next);
      return Promise.resolve(next);
    },
    sessions,
    endSession(name) {
      setSessions((items) => items.filter((item) => item.name !== name));
      return Promise.resolve();
    },
    // The demo's roles are the team's (team/), which has no sets yet.
    role: () => undefined,
    roleTitle: () => undefined,
    setRoleControl: () => Promise.resolve(),
    localRoleSettings: () => true,
    standingRole: () => false,
    recovery: () => undefined,
    projectRoles: () => [],
    setRecovery: () => Promise.resolve(),
    setAgentMode: () => Promise.resolve(),
    agentMode: () => "team",
    account: (accountId) => accounts[accountId],
  };
  const state: ControlState = { offered: true, actions };
  return () => state;
}
