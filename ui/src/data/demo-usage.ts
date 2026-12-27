// The demo's answers to `usage.limits`, `usage.spend` and `usage.models`: the
// fixtures summed by the rules of docs/contracts/usage.md (2.4, 3.1 to 3.6,
// 4.1, 4.2), so a row, its detail and the totals agree.
import { createMemo, createSignal } from "solid-js";
import { demoModelOutcomes } from "./demo-model-outcomes";
import {
  calendarMonths,
  isCalendarMonth,
  retainedUsageHour,
} from "../usage/address";
import type {
  Common_AccountClient,
  Common_UsageTaskKindTotal,
} from "../ipc/wire.generated";
import type {
  LimitsAccount,
  LimitsResult,
  ModelsArgs,
  ModelsResult,
  SpendArgs,
  SpendFilter,
  SpendResult,
  SpendRow,
  UsageSource,
  UsageWatch,
} from "../usage/usage-source";
import type { DemoDataset } from "./demo-fixtures";
import {
  demoLedgerOf,
  type DemoEntry,
  type DemoLedger,
  type DemoRole,
} from "./demo-usage-fixtures";

type Period = ModelsArgs["period"];
type Measures = Pick<
  ModelsResult["models"][number],
  | "sessions"
  | "usage_hours"
  | "roles"
  | "projects"
  | "tokens"
  | "counted_tokens"
  | "equivalent"
  | "rate_ids"
>;

const HOUR = 3_600_000;
const periodHours: Record<Period, number> = {
  "24h": 24,
  "7d": 168,
  "30d": 720,
};
/** The fixtures hold seven days; the other periods are scaled from them. */
const periodScale: Record<Period, number> = {
  "24h": 0.15,
  "7d": 1,
  "30d": 3.7,
};
const clientOrder: readonly Common_AccountClient[] = [
  "claude_code",
  "codex",
  "qwen_code",
  "antigravity",
];
const places = ["allowed", "bound", "saved", "used"] as const;

function localMonthKey(date: Date): string {
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}`;
}

function localMonthBoundary(key: string, monthsLater = 0): number {
  const month = new Date(`${key}-01T00:00:00Z`);
  month.setUTCMonth(month.getUTCMonth() + monthsLater);
  return Date.parse(`${month.toISOString().slice(0, 10)}T00:00:00`);
}

function times<P extends SpendArgs["period"]>(period: P) {
  const now = Date.now();
  let to = (Math.floor(now / HOUR) + 1) * HOUR;
  let from: number;
  if (isCalendarMonth(period)) {
    from = Math.ceil(localMonthBoundary(period) / HOUR) * HOUR;
    to = Math.min(to, Math.ceil(localMonthBoundary(period, 1) / HOUR) * HOUR);
  } else {
    const hours = period === "24h" ? 24 : period === "30d" ? 720 : 168;
    from = to - hours * HOUR;
  }
  return {
    as_of: new Date(now).toISOString(),
    period,
    from: new Date(from).toISOString(),
    to: new Date(to).toISOString(),
  };
}

function groups<T>(
  items: readonly T[],
  key: (item: T) => string,
): Map<string, [T, ...T[]]> {
  const found = new Map<string, [T, ...T[]]>();
  for (const item of items) {
    const id = key(item);
    const group = found.get(id);
    if (group) group.push(item);
    else found.set(id, [item]);
  }
  return found;
}

function codePoints(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function taskKindTotals(
  ledger: DemoLedger,
  projectId: string | undefined,
): Common_UsageTaskKindTotal[] {
  // These are cumulative task journal figures, separate from the hourly demo.
  const perProject: readonly Common_UsageTaskKindTotal[] = [
    { kind: "critical", tasks: 2, counted_tokens: 153_510 },
    { kind: "design", tasks: 5, counted_tokens: 406_240 },
    { kind: "implementation", tasks: 12, counted_tokens: 2_931_476 },
    { kind: "research", tasks: 3, counted_tokens: 726_300 },
    { kind: "routine", tasks: 4, counted_tokens: 51_840 },
  ];
  const projects = ledger.projects.filter(
    ({ id }) => projectId === undefined || id === projectId,
  ).length;
  return projects === 0
    ? []
    : perProject.map(({ kind, tasks, counted_tokens }) => ({
        kind,
        tasks: tasks * projects,
        counted_tokens: counted_tokens * projects,
      }));
}

export function createDemoUsageSource(
  dataset: DemoDataset,
  showModelOutcomes = false,
): UsageSource {
  // Built on first use: most pages of the stand never open these views.
  let built: DemoLedger | undefined;
  const ledger = () => (built ??= demoLedgerOf(dataset));
  let rolesById: ReadonlyMap<string, DemoRole> | undefined;
  const role = (id: string) => {
    rolesById ??= new Map(ledger().roles.map((item) => [item.id, item]));
    return rolesById.get(id);
  };

  function matches(
    item: {
      role: string;
      client: Common_AccountClient;
      account: string | null;
    },
    filter: SpendFilter,
  ): boolean {
    return (
      (filter.project_id === undefined ||
        role(item.role)?.project === filter.project_id) &&
      (filter.role_id === undefined || item.role === filter.role_id) &&
      (filter.client === undefined || item.client === filter.client) &&
      (filter.account_id === undefined || item.account === filter.account_id)
    );
  }

  function measure(
    entries: readonly DemoEntry[],
    hours: number,
    scale: number,
  ): Measures {
    const sum = (of: (entry: DemoEntry) => number) =>
      entries.reduce(
        (total, entry) => total + Math.round(of(entry) * scale),
        0,
      );
    const tokens = {
      input_tokens: sum((entry) => entry.input),
      cache_write_tokens: sum((entry) => entry.cacheWrite),
      cache_read_tokens: sum((entry) => entry.cacheRead),
      output_tokens: sum((entry) => entry.output),
      reasoning_tokens: null,
    };
    const rateOf = (entry: DemoEntry) =>
      ledger().rates.find((rate) => rate.id === entry.rate);
    const priced = entries.filter(rateOf);
    const unpriced = entries.filter((entry) => !rateOf(entry));
    const rateIds = [
      ...new Set(priced.flatMap((entry) => entry.rate ?? [])),
    ].sort(codePoints);
    return {
      sessions: entries.reduce(
        (total, entry) =>
          total + Math.max(1, Math.round(entry.sessions * scale)),
        0,
      ),
      usage_hours: Math.min(
        hours,
        entries.reduce(
          (total, entry) =>
            total + Math.max(1, Math.round(entry.hours * scale)),
          0,
        ),
      ),
      roles: new Set(entries.map((entry) => entry.role)).size,
      projects: new Set(entries.map((entry) => role(entry.role)?.project)).size,
      tokens,
      counted_tokens:
        tokens.input_tokens + tokens.cache_write_tokens + tokens.output_tokens,
      equivalent: {
        state:
          priced.length === 0
            ? "none"
            : unpriced.length === 0
              ? "priced"
              : "partial",
        amount_micros: Math.round(
          priced.reduce((total, entry) => {
            const prices = rateOf(entry)?.micros_per_mtok;
            if (!prices) return total;
            return (
              total +
              (scale *
                (entry.input * prices.input +
                  entry.cacheWrite * prices.cache_write +
                  entry.cacheRead * prices.cache_read +
                  entry.output * prices.output)) /
                1_000_000
            );
          }, 0),
        ),
        currency: "USD",
        unpriced_tokens: unpriced.reduce(
          (total, entry) =>
            total +
            Math.round(
              (entry.input +
                entry.cacheWrite +
                entry.cacheRead +
                entry.output) *
                scale,
            ),
          0,
        ),
        lower_bound: priced.some((entry) => rateOf(entry)?.lower_bound),
      },
      rate_ids: rateIds,
    };
  }

  function coverage(filter: SpendFilter): SpendResult["coverage"] {
    const launches = ledger().launches.filter((item) => matches(item, filter));
    const byClient = groups(launches, (item) => item.client);
    return {
      model_filter_ignored: filter.model !== undefined,
      clients: clientOrder.flatMap((client) => {
        const items = byClient.get(client);
        if (!items) return [];
        return {
          client,
          intake: "supported" as const,
          launches: items.reduce((sum, item) => sum + item.launches, 0),
          with_usage: items.reduce((sum, item) => sum + item.withUsage, 0),
        };
      }),
    };
  }

  function keyOf(entry: DemoEntry, by: SpendArgs["by"]): SpendRow["key"] {
    const owner = role(entry.role);
    const project = ledger().projects.find(
      (item) => item.id === owner?.project,
    );
    switch (by) {
      case "project":
        return {
          kind: "project",
          id: project?.id ?? "",
          label: project?.label ?? "",
          removed: project?.removed ?? false,
        };
      case "role":
        return {
          kind: "role",
          id: entry.role,
          key: owner?.key ?? "",
          label: owner?.label ?? "",
          project_id: project?.id ?? "",
          project_label: project?.label ?? "",
          removed: owner?.removed ?? false,
        };
      case "account": {
        if (entry.account === null)
          return { kind: "no_account", client: entry.client };
        const live = ledger().accounts.find(
          (item) => item.account_id === entry.account,
        );
        const gone = ledger().removedAccounts.find(
          (item) => item.id === entry.account,
        );
        return {
          kind: "account",
          id: entry.account,
          label: live?.label ?? gone?.label ?? "",
          client: entry.client,
          removed: live === undefined,
        };
      }
      case "model":
        return entry.model === ""
          ? { kind: "no_model", client: entry.client }
          : { kind: "model", client: entry.client, model: entry.model };
    }
  }

  const labelOf = (key: SpendRow["key"]) =>
    key.kind === "model" ? key.model : "label" in key ? key.label : "";

  function row(
    key: SpendRow["key"],
    entries: readonly DemoEntry[],
    hours: number,
    scale: number,
  ): SpendRow {
    const { tokens, counted_tokens, sessions, equivalent, rate_ids } = measure(
      entries,
      hours,
      scale,
    );
    return {
      key,
      tokens,
      counted_tokens,
      sessions,
      equivalent,
      rate_ids,
      ...(key.kind === "account"
        ? {
            charges: {
              state: "unavailable" as const,
              reason: "no_supported_read" as const,
            },
          }
        : {}),
    };
  }

  function spend({
    period,
    by,
    filter = {},
    limit = 1_000,
    matrix,
    task_kinds,
  }: SpendArgs): SpendResult {
    const range = times(period);
    const now = Date.parse(range.as_of);
    const months = calendarMonths(now, localMonthKey);
    const calendar = isCalendarMonth(period);
    const until = Date.parse(range.to);
    const start = Date.parse(range.from);
    const retained = Math.max(start, retainedUsageHour(now));
    const hours = Math.max(0, (until - (calendar ? retained : start)) / HOUR);
    const scale =
      period === "24h" || period === "7d" || period === "30d"
        ? periodScale[period]
        : hours / periodHours["7d"];
    const entries =
      hours === 0
        ? []
        : ledger().entries.filter(
            (entry) =>
              matches(entry, filter) &&
              (filter.model === undefined || entry.model === filter.model),
          );
    const grouped = [
      ...groups(entries, (entry) => JSON.stringify(keyOf(entry, by))).values(),
    ].flatMap((items) => {
      const [first] = items;
      return first
        ? { items, row: row(keyOf(first, by), items, hours, scale) }
        : [];
    });
    const apart = (item: (typeof grouped)[number]) =>
      item.row.key.kind === "no_account" || item.row.key.kind === "no_model";
    const rows = grouped
      .filter((item) => !apart(item))
      .sort(
        (a, b) =>
          b.row.counted_tokens - a.row.counted_tokens ||
          codePoints(labelOf(a.row.key), labelOf(b.row.key)),
      );
    const hidden = rows.slice(limit);
    const total = row({ kind: "rest", rows: 0 }, entries, hours, scale);
    const shown = rows.slice(0, limit).map((item) => item.row);
    if (hidden.length > 0)
      shown.push(
        row(
          { kind: "rest", rows: hidden.length },
          hidden.flatMap((item) => item.items),
          hours,
          scale,
        ),
      );
    const unallocated = grouped.filter(apart).map((item) => item.row);
    const named = new Set(
      [...shown, ...unallocated].flatMap((item) => item.rate_ids),
    );
    const matrixOf = (): NonNullable<SpendResult["matrix"]> => {
      const accountKey = (entry: DemoEntry) =>
        JSON.stringify(keyOf(entry, "account"));
      const accountGroups = [...groups(entries, accountKey).values()];
      const indices = new Map<string, number>();
      const amount = (items: readonly DemoEntry[]) => {
        const { counted_tokens, equivalent } = measure(items, hours, scale);
        return { counted_tokens, equivalent };
      };
      const columns = accountGroups.map((items, index) => {
        const [first] = items;
        const key = keyOf(first, "account");
        indices.set(accountKey(first), index);
        const account =
          key.kind === "account"
            ? (ledger().accounts.find((item) => item.account_id === key.id)
                ?.kind ??
              ledger().removedAccounts.find((item) => item.id === key.id)?.kind)
            : undefined;
        return {
          key,
          ...(account ? { account_kind: account } : {}),
          ...amount(items),
        };
      });
      const partitions: DemoEntry[][] = rows
        .slice(0, limit)
        .map((item) => item.items);
      if (hidden.length > 0)
        partitions.push(hidden.flatMap((item) => item.items));
      return {
        columns,
        rows: partitions.map((items) => ({
          cells: [...groups(items, accountKey)].flatMap(([key, items]) => {
            const column = indices.get(key);
            return column === undefined ? [] : [{ column, ...amount(items) }];
          }),
        })),
      };
    };
    return {
      ...range,
      by,
      total: {
        tokens: total.tokens,
        counted_tokens: total.counted_tokens,
        sessions: total.sessions,
        equivalent: total.equivalent,
      },
      rows: shown,
      unallocated,
      coverage: coverage(filter),
      calendar: {
        months,
        refresh_at: new Date(
          localMonthBoundary(localMonthKey(new Date(now)), 1),
        ).toISOString(),
      },
      ...(matrix && by === "project" ? { matrix: matrixOf() } : {}),
      ...(task_kinds
        ? { task_kinds: taskKindTotals(ledger(), filter.project_id) }
        : {}),
      ...(calendar
        ? {
            month_coverage: {
              retained_from:
                retained <
                Math.ceil(localMonthBoundary(period, 1) / HOUR) * HOUR
                  ? new Date(retained).toISOString()
                  : null,
              first_recorded_hour: entries.length
                ? new Date(retained).toISOString()
                : null,
              last_recorded_hour: entries.length
                ? new Date(until - HOUR).toISOString()
                : null,
              ...(start < Date.parse(range.as_of) - 90 * 24 * HOUR
                ? { launch_history_partial: true }
                : {}),
            },
          }
        : {}),
      rates: ledger().rates.filter((rate) => named.has(rate.id)),
    };
  }

  function models({ period, filter = undefined }: ModelsArgs): ModelsResult {
    const entries = ledger().entries.filter((entry) =>
      matches(entry, filter ?? {}),
    );
    const bySample = (a: Measures, b: Measures) =>
      b.sessions - a.sessions || b.counted_tokens - a.counted_tokens;
    const rows = [
      ...groups(entries, (entry) => `${entry.client} ${entry.model}`).values(),
    ].flatMap((items) => {
      const [first] = items;
      if (!first) return [];
      const kinds = [
        ...groups(items, (entry) => role(entry.role)?.key ?? "").entries(),
      ]
        .map(([key, own]) => ({
          kind: { source: "role_key" as const, key },
          ...measure(own, periodHours[period], periodScale[period]),
        }))
        .sort((a, b) => bySample(a, b) || codePoints(a.kind.key, b.kind.key));
      return {
        client: first.client,
        model: first.model === "" ? null : first.model,
        kinds,
        ...measure(items, periodHours[period], periodScale[period]),
      };
    });
    rows.sort(
      (a, b) =>
        Number(a.model === null) - Number(b.model === null) ||
        bySample(a, b) ||
        codePoints(a.model ?? "", b.model ?? ""),
    );
    const named = new Set(rows.flatMap((item) => item.rate_ids));
    return {
      ...times(period),
      ...(showModelOutcomes
        ? demoModelOutcomes(rows, dataset === "worst")
        : {
            models: rows,
            outcomes: { state: "unavailable", reason: "no_task_journal" },
          }),
      coverage: coverage(filter ?? {}),
      rates: ledger().rates.filter((rate) => named.has(rate.id)),
    };
  }

  function limits(projectId: string | null): LimitsResult {
    const placed = ledger().accounts.map((account): LimitsAccount => {
      if (projectId === null) return account;
      const relations =
        account.projects.find((item) => item.project_id === projectId)
          ?.relations ?? [];
      return {
        ...account,
        place: places.find((place) => relations.includes(place)) ?? "other",
      };
    });
    const rank = (account: LimitsAccount) =>
      account.place === undefined
        ? 0
        : account.place === "other"
          ? places.length
          : places.indexOf(account.place);
    return {
      as_of: new Date().toISOString(),
      fresh_ms: 300_000,
      next_change_at: null,
      accounts: placed
        .map((account, index) => ({ account, index }))
        .sort((a, b) => rank(a.account) - rank(b.account) || a.index - b.index)
        .map(({ account }) => account),
    };
  }

  function settled<A, T>(
    args: () => A | null,
    answer: (args: A) => T,
  ): UsageWatch<T> {
    const result = createMemo(() => {
      const asked = args();
      return asked === null ? undefined : answer(asked);
    });
    return {
      result,
      pending: () => false,
      problem: () => null,
      retry: () => undefined,
    };
  }

  return {
    watchLimits(scope) {
      const [busy, setBusy] = createSignal<string | null>(null);
      const query = new URLSearchParams(location.search);
      const sequence = query.has("ade973_sequence");
      const [phase, setPhase] = createSignal(0);
      if (sequence)
        window.addEventListener("probe-ade973-reading", (event) =>
          setPhase((event as CustomEvent<number>).detail),
        );
      return {
        ...settled(scope, ({ projectId }): LimitsResult => {
          const result = limits(projectId);
          if (projectId !== "demo-lotos") return result;
          if (query.has("ade973_gap")) {
            const labels = [
              "codex-1",
              "claude-1",
              "claude-2",
              "codex-2",
              "gemini-1",
              "claude-6",
              "claude-7",
              "codex-5",
            ];
            return {
              ...result,
              accounts: labels.map((label, index): LimitsAccount => {
                const source = result.accounts.find(
                  (row) => row.label === label,
                );
                if (!source) throw new Error(`Missing demo account ${label}`);
                const bound = index < 2;
                return {
                  ...source,
                  place: bound ? "bound" : "used",
                  projects: [
                    {
                      project_id: projectId,
                      name: "Lotos",
                      relations: bound ? ["bound", "used"] : ["used"],
                    },
                  ],
                };
              }),
            };
          }
          const working = Number(query.get("ade973_height_working"));
          if (![3, 4].includes(working)) return result;
          const sample = result.accounts.find(
            ({ label }) => label === "claude-1",
          );
          if (!sample || !("windows" in sample.reading)) return result;
          const idle = query.get("ade973_height_idle") === "1";
          const eight = query.has("ade973_eight");
          const loaded = phase();
          const reading = {
            ...sample.reading,
            windows: sample.reading.windows
              .filter(
                (item) => item.class === "five_hour" || item.class === "week",
              )
              .map((window) => ({
                ...window,
                forecast: { verdict: "not_enough_data" as const },
              })),
          };
          return {
            ...result,
            accounts: Array.from(
              { length: eight ? 8 : working + Number(idle) },
              (_, index): LimitsAccount => {
                const active = index < working;
                const missing =
                  sequence &&
                  active &&
                  (loaded < 0 ? index === working - 1 : index >= loaded);
                return {
                  ...sample,
                  account_id: `probe-ade-973-account-${index + 1}`,
                  label: `Account ${index + 1}`,
                  is_default: false,
                  reading: missing
                    ? { state: "none", why: "no_reading" }
                    : eight && index === 2
                      ? { ...reading, windows: reading.windows.slice(0, 1) }
                      : reading,
                  place: active ? "bound" : "used",
                  projects: [
                    {
                      project_id: projectId,
                      name: "Lotos",
                      relations: active ? ["bound", "used"] : ["used"],
                    },
                  ],
                };
              },
            ),
          };
        }),
        reading: (id) => busy() === id,
        readFailed: () => false,
        // The demo has no client to ask: it only shows how a read looks.
        read(id) {
          setBusy(id);
          setTimeout(() => setBusy(null), 800);
        },
      };
    },
    watchSpend: (args) => settled(args, spend),
    watchModels: (args) => settled(args, models),
  };
}
