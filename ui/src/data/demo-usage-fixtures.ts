// What the demo's «Лимиты», «Расход» and «Модели» are made of
// (docs/contracts/usage.md 6.6): accounts with their readings and relations,
// and a small ledger the demo source sums as the core would. Project names
// and ids are those of demo-fixtures.ts; the accounts the demo team uses keep
// the percents of demo-team-fixtures.ts. Prices and models are made up.
import type {
  Common_AccountClient,
  Common_UsageLimitShare,
  Common_UsageLimitWindow,
  Common_UsageRate,
} from "../ipc/wire.generated";
import type { LimitsAccount } from "../usage/usage-source";
import { demoData, type DemoDataset } from "./demo-fixtures";

type Reading = LimitsAccount["reading"];
type Relation = LimitsAccount["projects"][number]["relations"][number];
type Client = Exclude<Common_AccountClient, "open_code2">;

export interface DemoRole {
  id: string;
  key: string;
  label: string;
  project: string;
  removed?: boolean;
}

/** Usage of one role with one model on one account over seven days. */
export interface DemoEntry {
  role: string;
  client: Client;
  /** Null: launched without a binding. */
  account: string | null;
  /** Empty: the record named no model. */
  model: string;
  input: number;
  cacheWrite: number;
  cacheRead: number;
  output: number;
  sessions: number;
  hours: number;
  /** The id of the price in force, when the model has one. */
  rate?: string;
}

/** Launches of a role with one client, and how many left usage. */
export interface DemoLaunches {
  role: string;
  client: Client;
  account: string | null;
  launches: number;
  withUsage: number;
}

export interface DemoLedger {
  accounts: readonly LimitsAccount[];
  projects: readonly { id: string; label: string; removed?: boolean }[];
  /** Accounts no longer in the list; their usage stays. */
  removedAccounts: readonly {
    id: string;
    label: string;
    client: Client;
    kind?: LimitsAccount["kind"];
  }[];
  roles: readonly DemoRole[];
  entries: readonly DemoEntry[];
  launches: readonly DemoLaunches[];
  rates: readonly Common_UsageRate[];
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/** Times are relative to the page's load, so the demo never looks old. */
const loaded = Date.now();
const time = (offset: number) => new Date(loaded + offset).toISOString();

function window(
  name: string,
  kind: Common_UsageLimitWindow["class"],
  percent: number | null,
  end:
    | { reset: number }
    /** The vendor gave no reset, only the window's length. */
    | { length: number }
    | null,
  reached = percent !== null && percent >= 100,
): Common_UsageLimitWindow {
  const at = end === null ? null : "reset" in end ? end.reset : end.length;
  const past = at !== null && at <= 0;
  return {
    name,
    class: kind,
    used_percent: percent,
    reached,
    resets_at: end !== null && "reset" in end ? time(end.reset) : null,
    window_minutes:
      kind === "five_hour" ? 300 : kind === "week" ? 10_080 : null,
    ends_at: at === null ? null : time(at),
    ends_by: end === null ? "none" : "reset" in end ? "reset" : "length",
    state: !past ? "current" : end && "reset" in end ? "reset" : "ended",
  };
}

const readers = {
  claude_code: "claude_statusline",
  codex: "codex_app_server",
  qwen_code: "qwen_quota_error",
  antigravity: "agy_usage",
} as const satisfies Record<Client, string>;

type Completeness = Extract<Reading, { windows: unknown }>["completeness"];

function read(
  client: Client,
  state: "fresh" | "stale",
  windows: readonly Common_UsageLimitWindow[],
  headline: string | null,
  completeness: Completeness = "complete",
): Reading {
  return {
    state,
    source: readers[client],
    read_at: time(state === "fresh" ? -2 * MINUTE : -3 * HOUR),
    completeness,
    headline,
    windows: windows.map((item) =>
      state === "fresh" && item.state === "current" && !item.forecast
        ? { ...item, forecast: { verdict: "not_enough_data" } }
        : item,
    ),
  };
}

function share(
  basis: Common_UsageLimitShare["basis"],
  limit: number | null,
  gate: Partial<Common_UsageLimitShare["gate"]> = {},
  inferredEnd = false,
): Common_UsageLimitShare {
  return {
    limit_percent: limit,
    gate: {
      state: "under",
      percent: null,
      window: null,
      resets_at: null,
      ...gate,
    },
    basis,
    inferred_end: inferredEnd,
  };
}

interface AccountSpec {
  label: string;
  client: Client;
  isDefault?: boolean;
  signIn?: LimitsAccount["sign_in"];
  reading: Reading;
  ceiling?: Common_UsageLimitShare;
  metered?: boolean;
  projects?: readonly [
    project: string,
    relations: readonly Relation[],
    share?: Common_UsageLimitShare,
    cap?: LimitsAccount["projects"][number]["spend_cap"],
  ][];
}

function account(
  dataset: DemoDataset,
  names: ReadonlyMap<string, string>,
  spec: AccountSpec,
): LimitsAccount {
  return {
    account_id: `${dataset}-account-${spec.label}`,
    client: spec.client,
    label: spec.label,
    kind: "subscription",
    metered: spec.metered ?? false,
    is_default: spec.isDefault ?? false,
    sign_in: spec.signIn ?? "signed_in",
    reading: spec.reading,
    ...(spec.ceiling ? { ceiling: spec.ceiling } : {}),
    projects: (spec.projects ?? []).map(([key, relations, part, cap]) => ({
      project_id: `${dataset}-${key}`,
      name: names.get(`${dataset}-${key}`) ?? key,
      relations: [...relations],
      share: part ?? share("unknown", null, { state: "none" }),
      ...(cap ? { spend_cap: cap } : {}),
    })),
  };
}

const price = (
  id: string,
  client: Client,
  model: string,
  site: string,
  from: string,
  lowerBound: boolean,
  [input, cacheWrite, cacheRead, output]: readonly [
    number,
    number,
    number,
    number,
  ],
): Common_UsageRate => ({
  id,
  client,
  model,
  from,
  currency: "USD",
  source: `https://${site}/pricing`,
  read_on: from,
  evidence: "Demo price",
  lower_bound: lowerBound,
  micros_per_mtok: {
    input,
    cache_write: cacheWrite,
    cache_read: cacheRead,
    output,
  },
});

const rates = {
  opus: price(
    "demo-opus",
    "claude_code",
    "claude-opus-5-5",
    "claude.example.com",
    "2026-12-01",
    false,
    [5_000_000, 6_250_000, 500_000, 25_000_000],
  ),
  sonnet: price(
    "demo-sonnet",
    "claude_code",
    "claude-sonnet-5-5",
    "claude.example.com",
    "2026-11-18",
    true,
    [3_000_000, 3_750_000, 300_000, 15_000_000],
  ),
  haiku: price(
    "demo-haiku",
    "claude_code",
    "claude-haiku-5-5",
    "claude.example.com",
    "2026-11-18",
    false,
    [1_000_000, 1_250_000, 100_000, 5_000_000],
  ),
  gemini: price(
    "demo-gemini",
    "antigravity",
    "gemini-3-pro",
    "gemini.example.com",
    "2026-10-06",
    true,
    [2_000_000, 2_000_000, 200_000, 12_000_000],
  ),
};

function projectsOf(dataset: DemoDataset) {
  return demoData(dataset).projects.map(({ id, name }) => ({
    id,
    label: name,
  }));
}

function namesOf(
  projects: readonly { id: string; label: string }[],
): ReadonlyMap<string, string> {
  return new Map(projects.map(({ id, label }) => [id, label]));
}

// -------------------------------------------------------------------- demo

function demoLedger(): DemoLedger {
  const projects = [
    ...projectsOf("demo"),
    { id: "demo-old-site", label: "Старый сайт", removed: true },
  ];
  const names = namesOf(projects);
  const specs: AccountSpec[] = [
    {
      label: "claude-1",
      client: "claude_code",
      isDefault: true,
      reading: read(
        "claude_code",
        "fresh",
        [
          {
            ...window("five_hour", "five_hour", 62, { reset: 95 * MINUTE }),
            forecast: {
              verdict: "runs_out_before_reset",
              rate_pp_per_hour: 40,
              sample_span_ms: 45 * MINUTE,
              runs_out_at: time(55 * MINUTE),
              uncertainty: "variable",
            },
          },
          {
            ...window("seven_day", "week", 41, { reset: 3 * DAY }),
            forecast: {
              verdict: "lasts_until_reset",
              rate_pp_per_hour: 0,
              sample_span_ms: HOUR,
              runs_out_at: null,
              uncertainty: "approximate",
            },
          },
          {
            ...window("spend_limit", "other", null, null),
            forecast: { verdict: "not_enough_data" },
          },
        ],
        "five_hour",
        "unknown",
      ),
      ceiling: share("observed", 80, { percent: 62, window: "five_hour" }),
      projects: [
        [
          "lotos",
          ["allowed", "bound", "used"],
          share("observed", 50, { percent: 34, window: "five_hour" }),
        ],
        [
          "granit",
          ["used"],
          share("observed", null, {
            state: "none",
            percent: 9,
            window: "five_hour",
          }),
        ],
      ],
    },
    {
      label: "claude-2",
      client: "claude_code",
      reading: read(
        "claude_code",
        "fresh",
        [
          window("five_hour", "five_hour", 8, { length: 200 * MINUTE }),
          window("seven_day", "week", 12, { reset: 5 * DAY }),
          window("seven_day_scoped.1", "week", 4, { reset: 5 * DAY }),
        ],
        "seven_day",
        "incomplete",
      ),
      // At its ceiling: the window has no reset of its own, only a length.
      ceiling: share(
        "observed",
        5,
        {
          state: "at",
          percent: 8,
          window: "five_hour",
          resets_at: time(200 * MINUTE),
        },
        true,
      ),
      projects: [
        ["lotos", ["bound", "used"]],
        [
          "granit",
          ["allowed", "bound", "saved", "used"],
          share("observed", 40, { percent: 5, window: "seven_day" }),
        ],
      ],
    },
    {
      label: "claude-3",
      client: "claude_code",
      signIn: "expired",
      reading: { state: "none", why: "signed_out" },
      ceiling: share("unknown", 70, { state: "unknown" }),
    },
    {
      label: "claude-4",
      client: "claude_code",
      reading: { state: "none", why: "probe_blocked" },
      ceiling: share("zero_limit", 0, { state: "at" }),
      projects: [
        ["sinitsa", ["saved"], share("zero_limit", 0, { state: "at" })],
      ],
    },
    {
      label: "claude-5",
      client: "claude_code",
      reading: { state: "none", why: "probe_not_eligible" },
    },
    {
      label: "claude-6",
      client: "claude_code",
      reading: read(
        "claude_code",
        "stale",
        [
          window("five_hour", "five_hour", 74, { reset: -50 * MINUTE }),
          window("seven_day", "week", 88, { reset: 26 * HOUR }),
        ],
        "seven_day",
      ),
      projects: [["sinitsa", ["allowed"]]],
    },
    {
      label: "claude-7",
      client: "claude_code",
      reading: read(
        "claude_code",
        "stale",
        [
          window("five_hour", "five_hour", 91, { reset: -70 * MINUTE }),
          window("seven_day", "week", 55, { reset: -20 * MINUTE }),
        ],
        null,
      ),
      ceiling: share("no_current_window", 90, { percent: 0 }),
      projects: [
        [
          "sinitsa",
          ["bound", "used"],
          share("no_current_window", 50, { percent: 0 }),
        ],
      ],
    },
    {
      label: "codex-1",
      client: "codex",
      isDefault: true,
      metered: true,
      reading: read(
        "codex",
        "fresh",
        [
          {
            ...window("primary", "five_hour", 18, { reset: 170 * MINUTE }),
            forecast: { verdict: "not_enough_data", boundary: "gap" },
          },
          window("secondary", "week", 70, { reset: 2 * DAY }),
        ],
        "secondary",
      ),
      projects: [
        [
          "lotos",
          ["allowed", "bound"],
          share("observed", 90, { percent: 52, window: "secondary" }),
          { amount_minor: 2500, currency: "USD", period: "week" },
        ],
        ["granit", ["allowed"]],
      ],
    },
    {
      label: "codex-2",
      client: "codex",
      reading: read(
        "codex",
        "fresh",
        [
          window("primary", "five_hour", 3, { reset: 280 * MINUTE }),
          window("secondary", "week", 9, { reset: 6 * DAY }),
        ],
        "secondary",
      ),
      projects: [["lotos", ["saved"]]],
    },
    {
      label: "codex-3",
      client: "codex",
      reading: {
        state: "empty",
        source: "codex_app_server",
        read_at: time(-12 * MINUTE),
      },
    },
    {
      label: "codex-4",
      client: "codex",
      reading: { state: "none", why: "no_reading" },
    },
    {
      label: "codex-5",
      client: "codex",
      reading: read(
        "codex",
        "stale",
        [
          window("primary", "five_hour", 33, { length: -15 * MINUTE }),
          window("secondary", "week", 100, { reset: 31 * HOUR }),
        ],
        "secondary",
        "unknown",
      ),
      ceiling: share("reached", 90, {
        state: "at",
        percent: 100,
        window: "secondary",
        resets_at: time(31 * HOUR),
      }),
      projects: [
        [
          "granit",
          ["saved"],
          share("reached", 30, {
            state: "at",
            percent: 41,
            window: "secondary",
            resets_at: time(31 * HOUR),
          }),
        ],
      ],
    },
    {
      label: "qwen-1",
      client: "qwen_code",
      isDefault: true,
      signIn: "configured",
      reading: { state: "none", why: "quota_only" },
    },
    {
      label: "qwen-2",
      client: "qwen_code",
      signIn: "configured",
      reading: read(
        "qwen_code",
        "fresh",
        [window("quota", "other", null, null, true)],
        "quota",
        "unknown",
      ),
      ceiling: share("reached", 95, {
        state: "at",
        percent: 100,
        window: "quota",
      }),
      projects: [
        ["granit", ["used"], share("unknown", 50, { state: "unknown" })],
      ],
    },
    {
      label: "gemini-1",
      client: "antigravity",
      isDefault: true,
      reading: read(
        "antigravity",
        "fresh",
        [
          window("gemini 5h", "five_hour", 5, { reset: 240 * MINUTE }),
          window("gemini week", "week", 12, { reset: 4 * DAY }),
        ],
        "gemini week",
      ),
      projects: [["lotos", ["used"]]],
    },
    {
      label: "gemini-2",
      client: "antigravity",
      signIn: "unknown",
      reading: {
        state: "none",
        why: "agy_no_windows",
        checked_at: time(-40 * MINUTE),
      },
    },
  ];
  const role = (
    project: string,
    key: string,
    label: string,
    removed = false,
  ): DemoRole => ({
    id: `demo-${project}:${key}`,
    key,
    label,
    project: `demo-${project}`,
    removed,
  });
  const on = (label: string) => `demo-account-${label}`;
  const entry = (
    owner: string,
    client: Client,
    from: string | null,
    model: string,
    tokens: readonly [number, number, number, number],
    sessions: number,
    hours: number,
    rate?: string,
  ): DemoEntry => {
    const [input, cacheWrite, cacheRead, output] = tokens;
    return {
      role: `demo-${owner}`,
      client,
      account: from === null ? null : on(from),
      model,
      input,
      cacheWrite,
      cacheRead,
      output,
      sessions,
      hours,
      ...(rate === undefined ? {} : { rate }),
    };
  };
  const launches = (
    owner: string,
    client: Client,
    from: string | null,
    count: number,
    withUsage: number,
  ): DemoLaunches => ({
    role: `demo-${owner}`,
    client,
    account: from === null ? null : on(from),
    launches: count,
    withUsage,
  });
  const claude = "claude_code";
  const opus = "claude-opus-5-5";
  const sonnet = "claude-sonnet-5-5";
  return {
    accounts: specs.map((spec) => account("demo", names, spec)),
    projects,
    removedAccounts: [
      {
        id: on("claude-old"),
        label: "claude-old",
        client: claude,
        kind: "api_key",
      },
    ],
    roles: [
      role("lotos", "pm", "ПМ"),
      role("lotos", "dev", "Разработка"),
      role("lotos", "dev-2", "Разработка 2"),
      role("lotos", "review", "Ревью"),
      role("granit", "pm", "ПМ"),
      role("granit", "dev", "Разработка"),
      role("sinitsa", "agent", "Агент"),
      role("old-site", "dev", "Разработка", true),
    ],
    entries: [
      entry(
        "lotos:pm",
        claude,
        "claude-1",
        opus,
        [184_000, 412_000, 9_240_000, 96_400],
        4,
        22,
        "demo-opus",
      ),
      entry(
        "lotos:dev",
        claude,
        "claude-1",
        opus,
        [231_000, 690_000, 14_800_000, 188_000],
        5,
        19,
        "demo-opus",
      ),
      entry(
        "lotos:dev",
        claude,
        "claude-2",
        sonnet,
        [96_000, 204_000, 3_120_000, 61_000],
        3,
        8,
        "demo-sonnet",
      ),
      entry(
        "lotos:dev-2",
        claude,
        null,
        sonnet,
        [18_000, 41_000, 512_000, 9_300],
        1,
        2,
        "demo-sonnet",
      ),
      entry(
        "lotos:dev-2",
        "antigravity",
        "gemini-1",
        "gemini-3-pro",
        [140_000, 0, 1_870_000, 38_000],
        2,
        6,
        "demo-gemini",
      ),
      entry(
        "lotos:review",
        claude,
        "claude-2",
        opus,
        [72_000, 133_000, 2_050_000, 24_600],
        6,
        9,
        "demo-opus",
      ),
      entry(
        "lotos:review",
        "antigravity",
        "gemini-1",
        "gemini-3-pro",
        [51_000, 0, 620_000, 8_900],
        2,
        3,
        "demo-gemini",
      ),
      entry(
        "granit:pm",
        claude,
        "claude-2",
        sonnet,
        [44_000, 98_000, 1_460_000, 19_500],
        2,
        7,
        "demo-sonnet",
      ),
      // An alias: the client decides what it means, so it has no price.
      entry(
        "granit:pm",
        claude,
        "claude-1",
        "opus",
        [21_000, 36_000, 402_000, 7_800],
        1,
        2,
      ),
      entry(
        "granit:dev",
        claude,
        "claude-1",
        "opus",
        [9_400, 14_000, 188_000, 3_100],
        1,
        1,
      ),
      entry(
        "granit:dev",
        "qwen_code",
        "qwen-2",
        "qwen3-coder-plus",
        [310_000, 0, 1_240_000, 52_000],
        5,
        11,
      ),
      entry(
        "granit:pm",
        "qwen_code",
        "qwen-2",
        "qwen3-coder-plus",
        [28_000, 0, 96_000, 4_400],
        1,
        1,
      ),
      entry(
        "granit:dev",
        "qwen_code",
        "qwen-2",
        "",
        [12_000, 0, 30_000, 2_700],
        1,
        1,
      ),
      entry(
        "sinitsa:agent",
        claude,
        "claude-7",
        "claude-haiku-5-5",
        [5_200, 8_100, 74_000, 1_900],
        1,
        1,
        "demo-haiku",
      ),
      entry(
        "old-site:dev",
        claude,
        "claude-old",
        "claude-haiku-5-5",
        [640, 900, 5_100, 310],
        1,
        1,
        "demo-haiku",
      ),
    ],
    launches: [
      launches("lotos:pm", claude, "claude-1", 4, 4),
      launches("lotos:dev", claude, "claude-1", 6, 5),
      launches("lotos:dev", claude, "claude-2", 3, 3),
      launches("lotos:dev-2", claude, null, 2, 1),
      launches("lotos:dev-2", "codex", "codex-2", 3, 0),
      launches("lotos:dev-2", "antigravity", "gemini-1", 2, 2),
      launches("lotos:review", claude, "claude-2", 6, 6),
      launches("lotos:review", "antigravity", "gemini-1", 2, 2),
      launches("granit:pm", claude, "claude-2", 3, 3),
      launches("granit:dev", "codex", "codex-1", 2, 0),
      launches("granit:dev", "qwen_code", "qwen-2", 7, 5),
      launches("sinitsa:agent", claude, "claude-7", 1, 1),
      launches("old-site:dev", claude, "claude-old", 1, 1),
    ],
    rates: Object.values(rates),
  };
}

// --------------------------------------------------------------------- one

function oneLedger(): DemoLedger {
  const projects = projectsOf("one");
  const names = namesOf(projects);
  const at = (label: string, client: Client): AccountSpec => ({
    label,
    client,
    isDefault: true,
    reading: read(
      client,
      "fresh",
      [
        window("five_hour", "five_hour", 1, { reset: 290 * MINUTE }),
        window("seven_day", "week", 1, { reset: 6 * DAY }),
      ],
      "five_hour",
    ),
    projects: [["sinitsa", ["allowed"]]],
  });
  return {
    accounts: [
      account("one", names, at("claude-1", "claude_code")),
      account("one", names, at("codex-1", "codex")),
    ],
    projects,
    removedAccounts: [],
    roles: [
      { id: "one-sinitsa:pm", key: "pm", label: "ПМ", project: "one-sinitsa" },
    ],
    entries: [
      {
        role: "one-sinitsa:pm",
        client: "claude_code",
        account: "one-account-claude-1",
        model: "claude-sonnet-5-5",
        input: 300,
        cacheWrite: 120,
        cacheRead: 900,
        output: 41,
        sessions: 1,
        hours: 1,
        rate: "demo-sonnet",
      },
    ],
    launches: [
      {
        role: "one-sinitsa:pm",
        client: "claude_code",
        account: "one-account-claude-1",
        launches: 1,
        withUsage: 1,
      },
    ],
    rates: [rates.sonnet],
  };
}

// ------------------------------------------------------------------- worst
// 64 accounts with labels of 80 characters and no reading, 40 models with ids
// of 200 characters and 12 kinds of role each, 1,001 roles (so a list of
// 1,000 rows and one more), 10^12 tokens in a record, 40 projects (the set
// under the cap), one of them without accounts.

const clients = [
  "claude_code",
  "codex",
  "qwen_code",
  "antigravity",
] as const satisfies readonly Client[];
const roleKeys = [
  "pm",
  "lead",
  "dev",
  "dev-2",
  "dev-3",
  "review",
  "design",
  "research",
  "ops",
  "docs",
  "qa",
  "release",
] as const;
const whys: Record<Client, readonly Reading[]> = {
  claude_code: [
    { state: "none", why: "probe_not_eligible" },
    { state: "none", why: "probe_blocked" },
    { state: "none", why: "signed_out" },
    { state: "none", why: "no_reading" },
  ],
  codex: [
    { state: "none", why: "no_reading" },
    { state: "none", why: "signed_out" },
  ],
  qwen_code: [
    { state: "none", why: "quota_only" },
    { state: "none", why: "signed_out" },
  ],
  antigravity: [
    {
      state: "none",
      why: "agy_no_windows",
      checked_at: time(-2 * DAY),
    },
    { state: "none", why: "no_reading" },
  ],
};

/** `index` counts within the client, so equal labels still differ. */
function longLabel(client: Client, index: number): string {
  const start = `${client}-${String(index + 1)}.aleksandra.wisniewska-kowalczyk@northwind-industries-holdings.example.com`;
  return start.padEnd(80, "-team").slice(0, 80);
}

function longModel(index: number): string {
  const start = `northwind-internal-router/model-${String(index + 1).padStart(2, "0")}-long-context-thinking-preview-2026-12-01`;
  return start.padEnd(200, "-fine-tuned-for-payments").slice(0, 200);
}

function worstLedger(): DemoLedger {
  const projects = projectsOf("worst");
  const perClient = 16;
  const used = new Map<string, Set<string>>();
  const roles: DemoRole[] = [];
  const entries: DemoEntry[] = [];
  const launches: DemoLaunches[] = [];
  const accountId = (client: Client, index: number) =>
    `worst-account-${longLabel(client, index)}`;
  // The long-named project keeps two accounts; «Заметки» has none at all.
  const withoutAccount = (project: number, index: number) =>
    project === 6 || (project === 0 && index >= 80);
  for (let index = 0; index < 1_001; index++) {
    const projectIndex = index % projects.length;
    const project = projects[projectIndex];
    const key = roleKeys[index % roleKeys.length];
    if (!project || !key) continue;
    const model = Math.floor(index / roleKeys.length) % 40;
    const client = clients[model % clients.length] ?? "claude_code";
    const bound = withoutAccount(projectIndex, index)
      ? null
      : accountId(client, index % perClient);
    const role: DemoRole = {
      id: `worst-role-${String(index)}`,
      key,
      label: `Роль ${String(index + 1)}: ${key}, сверка возвратов и чарджбэков по всем эквайерам`,
      project: project.id,
      removed: index % 50 === 49,
    };
    roles.push(role);
    if (bound !== null) {
      const there = used.get(bound) ?? new Set<string>();
      used.set(bound, there.add(project.id));
    }
    const size = Math.floor(10 ** 12 / (index + 1));
    const tokens = {
      input: size,
      cacheWrite: Math.floor(size / 3),
      cacheRead: size,
      output: Math.floor(size / 9),
      sessions: 1_001 - index,
      hours: 1 + (index % 168),
    };
    entries.push({
      role: role.id,
      client,
      account: bound,
      model: longModel(model),
      ...tokens,
      ...(index % 2 === 0 ? { rate: "demo-opus" } : {}),
    });
    // One record of each client named no model.
    if (index < roleKeys.length * 4 && index % roleKeys.length === 0)
      entries.push({
        role: role.id,
        client,
        account: bound,
        model: "",
        ...tokens,
      });
    launches.push({
      role: role.id,
      client,
      account: bound,
      launches: 3,
      withUsage: client === "codex" ? 0 : 1,
    });
  }
  const listed = new Set([
    "payments-gateway",
    "partner-cabinet-mobile",
    "zaiko-kanri",
  ]);
  const accounts = clients.flatMap((client) =>
    Array.from({ length: perClient }, (_, index): LimitsAccount => {
      const id = accountId(client, index);
      const reading = whys[client][index % whys[client].length];
      const allowed = projects.filter(
        (project) => index < 4 && listed.has(project.id.slice("worst-".length)),
      );
      const there = used.get(id) ?? new Set<string>();
      return {
        account_id: id,
        client,
        label: longLabel(client, index),
        kind: "subscription",
        is_default: index === 0,
        sign_in: "unknown",
        reading: reading ?? { state: "none", why: "no_reading" },
        ceiling: share("unknown", 80, { state: "unknown" }),
        projects: projects
          .filter(
            (project) => there.has(project.id) || allowed.includes(project),
          )
          .map((project) => ({
            project_id: project.id,
            name: project.label,
            relations: [
              ...(allowed.includes(project) ? (["allowed"] as const) : []),
              ...(there.has(project.id) ? (["used"] as const) : []),
            ],
            share: share("unknown", 50, { state: "unknown" }),
          })),
      };
    }),
  );
  return {
    accounts,
    projects,
    removedAccounts: [],
    roles,
    entries,
    launches,
    rates: [rates.opus],
  };
}

const ledgers: Record<DemoDataset, () => DemoLedger> = {
  demo: demoLedger,
  worst: worstLedger,
  one: oneLedger,
  empty: () => ({
    accounts: [],
    projects: [],
    removedAccounts: [],
    roles: [],
    entries: [],
    launches: [],
    rates: [],
  }),
};

export function demoLedgerOf(dataset: DemoDataset): DemoLedger {
  return ledgers[dataset]();
}
