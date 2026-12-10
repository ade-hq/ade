// Demo and worst-case data for the demo source. Shapes follow the records in
// projects-source.ts; summaries are computed from the worktrees, so a count in
// the list always matches the expanded list.
import type {
  CheckStatus,
  CiRun,
  DeployTarget,
  LoadSample,
  ModelRank,
  ProjectOverview,
  Spend,
  WorktreeStatus,
} from "../overview/overview-source";
import { strings } from "../strings";
import type {
  Project,
  ProjectAgent,
  ProjectState,
  Worktree,
  WorktreeState,
} from "./projects-source";

export const demoDatasets = ["demo", "worst", "one", "empty"] as const;
export type DemoDataset = (typeof demoDatasets)[number];

export interface DemoData {
  projects: readonly Project[];
  worktrees: ReadonlyMap<string, readonly Worktree[]>;
}

const root = "/home/user/project";

interface WorktreeSpec {
  /** Folder name under `<root>/.worktrees/<key>/`; absent for an external worktree. */
  task?: string;
  /** Absolute path of an external worktree. */
  external?: string;
  branch: string | null;
  state?: WorktreeState;
}

interface ProjectSpec {
  name: string;
  key: string;
  path?: string;
  state?: ProjectState;
  defaultBranch?: string | null;
  running?: number;
  worktrees?: readonly WorktreeSpec[];
  /** The agent the card names; none when absent. */
  agent?: ProjectAgent;
}

function build(dataset: DemoDataset, specs: readonly ProjectSpec[]): DemoData {
  const projects: Project[] = [];
  const worktrees = new Map<string, readonly Worktree[]>();
  for (const spec of specs) {
    const id = `${dataset}-${spec.key}`;
    const path = spec.path ?? `${root}/${spec.key}`;
    const defaultBranch =
      spec.defaultBranch === undefined ? "main" : spec.defaultBranch;
    const list: Worktree[] = [
      {
        id: `${id}:main`,
        project_id: id,
        path,
        location: "main",
        task: null,
        branch: defaultBranch,
        state: spec.state === "missing" ? "missing" : "ready",
      },
    ];
    (spec.worktrees ?? []).forEach((worktree, index) => {
      list.push({
        id: `${id}:${index}`,
        project_id: id,
        path:
          worktree.external ??
          `${root}/.worktrees/${spec.key}/${worktree.task ?? String(index)}`,
        location: worktree.external ? "external" : "sibling",
        task: worktree.external ? null : (worktree.task ?? null),
        branch: worktree.branch,
        state: worktree.state ?? "ready",
      });
    });
    worktrees.set(id, list);
    projects.push({
      id,
      key: spec.key,
      name: spec.name,
      path,
      default_branch: defaultBranch,
      state: spec.state ?? "ok",
      ...(spec.agent ? { agent: spec.agent } : {}),
      summary: {
        worktrees: {
          total: list.length,
          sibling: list.filter((w) => w.location === "sibling").length,
          external: list.filter((w) => w.location === "external").length,
          missing: list.filter((w) => w.state === "missing").length,
        },
        terminals: { running: spec.running ?? 0 },
      },
    });
  }
  return { projects, worktrees };
}

const demo: readonly ProjectSpec[] = [
  {
    name: "Лотос",
    key: "lotos",
    running: 3,
    agent: { client: "claude_code", state: "running" },
    worktrees: [
      { task: "f-412-payment-screen", branch: "lotos/f-412-payment-screen" },
      { task: "f-415-address-search", branch: "lotos/f-415-address-search" },
      { task: "f-409-email-login", branch: "lotos/f-409-email-login" },
    ],
  },
  {
    name: "Гранит",
    key: "granit",
    running: 1,
    agent: { client: "codex", state: "running" },
    worktrees: [
      { task: "f-88-rate-limits", branch: "granit/f-88-rate-limits" },
    ],
  },
  {
    name: "Синица",
    key: "sinitsa",
    agent: { client: "codex", state: "waiting_input" },
  },
  { name: "Бриз", key: "briz", state: "missing" },
];

const one: readonly ProjectSpec[] = [
  {
    name: "Синица",
    key: "sinitsa",
    running: 1,
    agent: { client: "codex", state: "running" },
    worktrees: [
      { task: "f-57-greeting-text", branch: "sinitsa/f-57-greeting-text" },
    ],
  },
];

const paymentTopics = [
  "refund-partial-captures",
  "chargeback-evidence-upload",
  "3ds2-challenge-timeout",
  "sbp-qr-payments",
  "idempotency-keys-for-webhooks",
  "currency-rounding-kzt-uzs",
  "split-payments-marketplace-sellers",
  "payout-schedule-weekends",
  "fraud-rules-velocity-checks",
  "receipt-fiscalization-54fz",
  "recurring-billing-retry-policy",
  "apple-pay-merchant-validation",
  "google-pay-tokenization",
  "bank-statement-reconciliation",
  "webhook-signature-rotation",
  "invoice-pdf-cyrillic-fonts",
  "merchant-onboarding-kyc",
  "settlement-report-timezones",
  "card-bin-lookup-cache",
  "payment-links-expiry",
  "dispute-deadline-reminders",
  "ledger-double-entry-audit",
  "acquirer-failover-routing",
  "tokenized-cards-migration",
  "refund-to-original-method",
  "subscription-proration",
  "tax-calculation-vat-20",
  "payment-form-accessibility",
  "rate-limits-per-merchant",
];

const paymentWorktrees: WorktreeSpec[] = [
  ...paymentTopics.map((topic, index): WorktreeSpec => {
    const task = `pay-${1001 + index}-${topic}`;
    const states: Record<number, WorktreeState> = {
      4: "creating",
      9: "missing",
      14: "removing",
      19: "failed",
    };
    return {
      task,
      branch:
        index % 7 === 3
          ? null
          : index % 5 === 0
            ? `feature/${task}-and-reversals-for-marketplace-sellers-with-several-acquirers`
            : `feature/${task}`,
      state: states[index] ?? "ready",
    };
  }),
  {
    external:
      "/mnt/data/checkouts/payments-gateway-incident-2026-12-double-charge-review",
    branch: "hotfix/incident-2026-12-double-charge",
  },
];

const fillerNames: readonly [string, string][] = [
  ["CRM для салонов", "crm-salony"],
  ["Склад", "sklad"],
  ["Касса самообслуживания", "kassa"],
  ["Лендинг весна 2027", "landing-vesna-2027"],
  ["Telegram Mini App", "telegram-mini-app"],
  ["Аналитика продаж", "analitika-prodazh"],
  ["Сайт школы", "sait-shkoly"],
  ["API доставки", "api-dostavki"],
  ["Бэкенд игры", "game-backend"],
  ["Внутренний портал", "portal"],
  ["Рассылки", "rassylki"],
  ["Каталог товаров", "katalog"],
  ["Мобильный банк (прототип)", "mobile-bank-prototype"],
  ["Расписание", "raspisanie"],
  ["Админка", "admin"],
  ["billing-service", "billing-service"],
  ["auth", "auth"],
  ["docs", "docs"],
  ["infra", "infra"],
  ["design-system", "design-system"],
  ["Чат-бот записи", "chatbot-zapis"],
  ["Учёт рабочего времени", "uchet-vremeni"],
  ["Платформа курсов", "kursy"],
  ["Отзывы", "otzyvy"],
  ["Поиск по адресу", "poisk-po-adresu"],
  ["Карта магазинов", "karta-magazinov"],
  ["Интеграция с 1С", "integratsiya-1c"],
  ["Экспорт отчётов", "eksport-otchetov"],
];

const worst: readonly ProjectSpec[] = [
  {
    name: "Интеграция платёжного шлюза для маркетплейса фермерских хозяйств Ленинградской области",
    key: "integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv",
    running: 21,
    agent: { client: "antigravity", state: "waiting_approval" },
    worktrees: [
      {
        task: "pay-2207-otchyot-o-vozvratakh-dlya-buhgalterii-po-regionam",
        branch:
          "feature/pay-2207-otchyot-o-vozvratakh-dlya-buhgalterii-po-regionam-i-valyutam-s-uchyotom-nds",
      },
      {
        external:
          "/mnt/backup/checkouts/integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv-hotfix-dekabr-2026",
        branch: "hotfix/2026-12-double-charge",
      },
    ],
  },
  {
    name: "payments-gateway",
    key: "payments-gateway",
    running: 5,
    agent: { client: "claude_code", state: "at_limit" },
    worktrees: paymentWorktrees,
  },
  {
    name: "数据同步服务",
    key: "shuju-tongbu-fuwu",
    path: `${root}/数据同步服务`,
    running: 2,
    worktrees: [{ task: "sync-retry", branch: "修复/同步重试" }],
  },
  {
    name: "Я",
    key: "ya",
    running: 1,
    worktrees: [{ task: "a", branch: "a" }],
  },
  {
    name: "northwind-industries-holdings-customer-portal-monorepo",
    key: "northwind-industries-holdings-customer-portal-monorepo",
    path: `${root}/clients/northwind-industries-holdings/northwind-industries-holdings-customer-portal-monorepo`,
    worktrees: [
      { task: "np-77-sso-saml", branch: "np-77-sso-saml" },
      { task: "np-81-invoice-export", branch: null },
    ],
  },
  { name: "Старый лендинг", key: "stary-landing", state: "missing" },
  { name: "Заметки 📝", key: "notes", state: "not_a_repository" },
  { name: "Бот поддержки", key: "support-bot", state: "identity_changed" },
  { name: "Пустой репозиторий", key: "empty-repo", defaultBranch: null },
  {
    name: "Кабинет партнёра — мобильное приложение (iOS и Android)",
    key: "partner-cabinet-mobile",
    running: 4,
    agent: { client: "qwen_code", state: "running" },
    worktrees: [
      { task: "pc-12-push", branch: "pc-12-push" },
      { task: "pc-13-dark-theme", branch: "pc-13-dark-theme" },
      { task: "pc-15-offline-mode", branch: "pc-15-offline-mode" },
    ],
  },
  {
    name: "在庫管理システム",
    key: "zaiko-kanri",
    running: 11,
    worktrees: [
      { task: "inventory-csv-import", branch: "在庫/csv-インポート" },
    ],
  },
  { name: "주문 관리 대시보드", key: "jumun-dashboard" },
  ...fillerNames.map(([name, key], index): ProjectSpec => ({
    name,
    key,
    running: index % 4,
    worktrees: Array.from({ length: index % 3 }, (_, n) => ({
      task: `${key}-task-${n + 1}`,
      branch: `${key}/task-${n + 1}`,
    })),
  })),
];

const specs: Record<DemoDataset, readonly ProjectSpec[]> = {
  demo,
  worst,
  one,
  empty: [],
};

export function demoData(dataset: DemoDataset): DemoData {
  return build(dataset, specs[dataset]);
}

// ------------------------------------------------------------ Project overview
// Overview blocks per project key and dataset, in the shapes of
// overview-source.ts. Load, model rating and spend have no source yet, so the
// demo and the one-project set leave them null; the worst case fills them to
// stress the layout. Change counts are derived from the worktrees above, so
// the overview and the Worktree tab count the same entries.

interface OverviewSpec {
  runs?: readonly CiRun[];
  live?: readonly CiRun[];
  deploy?: DeployTarget;
  /** Status of each worktree by its index in the project's list, main first. */
  status?: (index: number) => WorktreeStatus;
  load?: LoadSample;
  models?: readonly ModelRank[];
  spend?: Spend;
}

type StageSpec = readonly [string, CheckStatus, string | (() => string)];

const ciText = strings.overview.ci;
const noErrors = () => ciText.noErrors;
const queued = () => ciText.state.queued;
const notRun = () => ciText.notRun;
const seconds = (value: number) => () => ciText.duration(value);
const packages = (count: number) => () => ciText.packages(count);
const failedTests = (count: number, total: number) => () =>
  ciText.failedTests(count, total);

/** `HH:MM` on the day `daysAgo` before today, local time, as ISO 8601. */
function demoTime(at: string, daysAgo: number): string {
  const [hours, minutes] = at.split(":").map(Number);
  const date = new Date();
  date.setDate(date.getDate() - daysAgo);
  date.setHours(hours ?? 0, minutes ?? 0, 0, 0);
  return date.toISOString();
}

function ciRun(
  run: string,
  head: string,
  branch: string,
  at: string,
  daysAgo: number,
  time: number | null,
  stages: readonly StageSpec[],
): CiRun {
  const items = stages.map(([name, status, detail]) => ({
    name,
    status,
    get detail() {
      return typeof detail === "function" ? detail() : detail;
    },
  }));
  const has = (status: CheckStatus) =>
    items.some((item) => item.status === status);
  const status: CheckStatus = has("failed")
    ? "failed"
    : has("running")
      ? "running"
      : has("queued")
        ? "queued"
        : "passed";
  return {
    run,
    head,
    branch,
    status,
    startedAt: demoTime(at, daysAgo),
    get duration() {
      return time === null ? null : ciText.duration(time);
    },
    stages: items,
  };
}

function clean(): WorktreeStatus {
  return { modified: 0, untracked: 0, ahead: 0, behind: 0 };
}

/** A spread of change counts that repeats every few worktrees. */
function varied(index: number): WorktreeStatus {
  return {
    modified: (index * 7) % 13,
    untracked: (index * 3) % 5,
    ahead: index % 4,
    behind: index % 3,
  };
}

const lotosOverview: OverviewSpec = {
  deploy: { server: "lotos-stand-01 · stage" },
  runs: [
    ciRun("#318", "7c2e118", "main", "14:20", 0, 192, [
      ["lint", "passed", noErrors],
      ["unit", "passed", "812/812"],
      ["e2e", "passed", "58/58"],
      ["build", "passed", seconds(51)],
    ]),
    ciRun("#317", "b41d09a", "main", "11:05", 0, 178, [
      ["lint", "passed", noErrors],
      ["unit", "passed", "812/812"],
      ["e2e", "failed", "57/58"],
      ["build", "passed", seconds(49)],
    ]),
    ciRun("#316", "0e9f3c2", "main", "18:47", 1, 185, [
      ["lint", "passed", noErrors],
      ["unit", "passed", "806/806"],
      ["e2e", "passed", "58/58"],
      ["build", "passed", seconds(50)],
    ]),
  ],
  live: [
    ciRun("#320", "d18a4f2", "f-418-dark-theme", "14:31", 0, null, [
      ["lint", "passed", noErrors],
      ["unit", "running", "512/812"],
      ["e2e", "queued", queued],
      ["build", "queued", queued],
    ]),
    ciRun("#319", "4be2c90", "f-412-payment-screen", "14:27", 0, null, [
      ["lint", "passed", noErrors],
      ["unit", "passed", "812/812"],
      ["e2e", "running", "31/58"],
      ["build", "queued", queued],
    ]),
  ],
  status: (index) =>
    [
      clean(),
      { modified: 9, untracked: 3, ahead: 4, behind: 0 },
      { modified: 2, untracked: 1, ahead: 2, behind: 1 },
      { modified: 1, untracked: 0, ahead: 6, behind: 0 },
    ][index] ?? clean(),
};

const granitOverview: OverviewSpec = {
  runs: [
    ciRun("#92", "51aa0e4", "main", "10:41", 0, 97, [
      ["lint", "passed", noErrors],
      ["unit", "passed", "164/164"],
      ["build", "passed", seconds(22)],
    ]),
  ],
  status: (index) =>
    index === 1 ? { modified: 4, untracked: 0, ahead: 1, behind: 2 } : clean(),
};

const sinitsaOneOverview: OverviewSpec = {
  runs: [
    ciRun("#1", "3f0c7d1", "main", "09:12", 0, 41, [
      ["lint", "passed", noErrors],
      ["unit", "passed", "1/1"],
    ]),
  ],
  status: (index) =>
    index === 1 ? { modified: 1, untracked: 0, ahead: 1, behind: 0 } : clean(),
};

const paymentsOverview: OverviewSpec = {
  runs: [
    ciRun(
      "#4821",
      "9b0e5d7",
      "feature/pay-1001-refund-partial-captures-and-reversals-for-marketplace-sellers-with-several-acquirers",
      "23:58",
      0,
      891,
      [
        ["lint", "passed", noErrors],
        ["unit", "failed", "1 284/1 290"],
        ["e2e", "failed", failedTests(3, 58)],
        ["licenses", "passed", packages(312)],
        ["build", "queued", notRun],
      ],
    ),
    ...Array.from({ length: 9 }, (_, index) =>
      ciRun(
        `#${4820 - index}`,
        `a${String(4820 - index)}f0e`,
        "main",
        `${String(22 - index).padStart(2, "0")}:1${String(index)}`,
        0,
        782,
        [
          ["lint", "passed", noErrors],
          ["unit", index % 3 === 0 ? "failed" : "passed", "1 290/1 290"],
          ["e2e", "passed", "58/58"],
          ["licenses", "passed", packages(312)],
          ["build", "passed", seconds(108)],
        ],
      ),
    ),
  ],
  status: (index) =>
    index === 1
      ? { modified: 1_284, untracked: 977, ahead: 312, behind: 1_046 }
      : varied(index),
  live: Array.from({ length: 7 }, (_, index) =>
    ciRun(
      `#${4829 - index}`,
      `c${String(4829 - index)}d1`,
      `feature/pay-${String(1010 + index)}-chargeback-evidence-upload-for-marketplace-sellers-step-${String(index + 1)}`,
      `23:5${String(9 - index)}`,
      0,
      null,
      [
        ["lint", "passed", noErrors],
        ["unit", index % 2 === 0 ? "running" : "passed", "640/1 290"],
        ["e2e", index % 2 === 0 ? "queued" : "running", "12/58"],
        ["licenses", "queued", queued],
        ["build", "queued", queued],
      ],
    ),
  ),
  deploy: { server: "payments-prod-01 · eu-central-1 · stage и production" },
  load: { cpu: 100, ramUsedGb: 127.6, ramTotalGb: 128, gpu: null },
  models: [
    {
      model: "Opus 5.5 (1M контекст, долгое рассуждение)",
      client: "claude",
      closed: 1_284,
    },
    { model: "GPT-6.2 Codex Max", client: "codex", closed: 977 },
    { model: "Qwen3 Coder 480B A35B Instruct", client: "qwen", closed: 0 },
  ],
  spend: { period: "month", tokens: 1_284_000_000, share: 137 },
};

const longProjectOverview: OverviewSpec = {
  runs: [
    ciRun(
      "#2207",
      "e5c81b0",
      "feature/pay-2207-otchyot-o-vozvratakh-dlya-buhgalterii-po-regionam-i-valyutam-s-uchyotom-nds",
      "07:03",
      3,
      null,
      [
        ["lint", "passed", noErrors],
        ["unit", "running", "412/1 290"],
        ["e2e", "queued", queued],
        ["build", "queued", queued],
      ],
    ),
  ],
  deploy: {
    server:
      "fermer-pay-gateway-production-backend-cluster-eu-central-1a.internal.example",
  },
  status: varied,
  load: { cpu: 3, ramUsedGb: 0.4, ramTotalGb: 7.6, gpu: 0 },
  models: [{ model: "GPT-6.2", client: "codex", closed: 1 }],
  spend: { period: "week", tokens: 0, share: 0 },
};

const overviewSpecs: Record<
  DemoDataset,
  Readonly<Record<string, OverviewSpec>>
> = {
  demo: { lotos: lotosOverview, granit: granitOverview },
  worst: {
    "payments-gateway": paymentsOverview,
    "integratsiya-platezhnogo-shlyuza-fermerskikh-khozyaystv":
      longProjectOverview,
  },
  one: { sinitsa: sinitsaOneOverview },
  empty: {},
};

function buildOverview(
  spec: OverviewSpec,
  worktrees: readonly Worktree[],
): ProjectOverview {
  const worktreeStatus: Record<string, WorktreeStatus> = {};
  worktrees.forEach((worktree, index) => {
    if (worktree.state === "ready")
      worktreeStatus[worktree.id] = (spec.status ?? clean)(index);
  });
  return {
    runs: spec.runs ?? [],
    live: spec.live ?? [],
    worktreeStatus,
    load: spec.load ?? null,
    models: spec.models ?? null,
    spend: spec.spend ?? null,
    deploy: spec.deploy ?? null,
  };
}

/** Every demo project's overview by project id, across all datasets. */
export function demoOverviews(): ReadonlyMap<string, ProjectOverview> {
  const overviews = new Map<string, ProjectOverview>();
  for (const dataset of demoDatasets) {
    const data = demoData(dataset);
    for (const project of data.projects) {
      const spec = overviewSpecs[dataset][project.key] ?? {};
      overviews.set(
        project.id,
        buildOverview(spec, data.worktrees.get(project.id) ?? []),
      );
    }
  }
  return overviews;
}
