// «Лимиты», «Расход» and «Модели» from the core (docs/contracts/usage.md
// sections 2, 3 and 4). Each watch follows the events its contract names on a
// subscription of its own and asks again when one may change its answer.
import {
  createEffect,
  createMemo,
  createSignal,
  onCleanup,
  untrack,
  type Accessor,
} from "solid-js";
import { CoreError, type CoreClient } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type { Common_Terminal, Wire } from "../ipc/wire.generated";
import {
  LEDGER_MS,
  LIMITS_MS,
  READS_AT_ONCE,
  createDeadline,
  createLedgerRule,
  createLimitsRule,
  createPacer,
  delayUntil,
  createAgentReads,
  readsOnOpen,
  type EventRule,
} from "../usage/refresh";
import type {
  LimitsResult,
  LimitsScope,
  ModelsArgs,
  ModelsResult,
  SpendArgs,
  SpendResult,
  UsageProblem,
  UsageSource,
  UsageWatch,
} from "../usage/usage-source";
import { createVisibleLimits } from "../usage/visible-limits";
import type { CoreSource } from "./core-source";
import { connectionProblem, type BuildCheck } from "./projects-source";

type Subscribe = Pick<Args<"events.subscribe">, "topics" | "project_id">;

/** The protocol feature of the three operations (usage.md 5.1). */
const USAGE_FEATURE = "usage";

export function unavailableUsage(
  principal: Wire["welcome"]["principal"]["kind"],
  build: BuildCheck | null,
): "unsupported" | "older_core" {
  // The owner gets usage whenever the core supports these operations.
  if (principal === "owner") return "older_core";
  // The package release is the RPM workflow's run number. Development
  // builds and commit hashes do not give us an ordering.
  const release = (id: string | null) =>
    /-([0-9]+)\+[a-f0-9]{12}$/i.exec(id ?? "")?.[1];
  const own = release(build?.own ?? null);
  const core = release(build?.core ?? null);
  return own && core && Number(core) < Number(own)
    ? "older_core"
    : "unsupported";
}

/**
 * A live subscription: `onGap` runs when events were lost and it was taken up
 * again. The snapshot only tells what the terminals looked like at its start.
 */
function follow(
  client: CoreClient,
  filter: Subscribe,
  on: {
    terminals: (terminals: readonly Common_Terminal[]) => void;
    event: (event: Wire["subscriptionEvent"]) => void;
    gap: () => void;
  },
) {
  let sub: number | undefined;
  let stopped = false;
  const leave = (id: number) =>
    void client
      .request("events.unsubscribe", { sub: id })
      .catch(() => undefined);
  const open = () =>
    client.request(
      "events.subscribe",
      { ...filter, snapshot: true },
      (result) => {
        if (stopped) {
          leave(result.sub);
          return;
        }
        sub = result.sub;
        on.terminals(result.snapshot?.terminals ?? []);
      },
    );
  const unlisten = client.onEvent((event) => {
    if (!("sub" in event) || sub === undefined || event.sub !== sub) return;
    if (event.name === "events.lagged") {
      sub = undefined;
      open().then(on.gap, () => undefined);
    } else if ("ev" in event) on.event(event);
  });
  return {
    ready: open(),
    stop() {
      if (stopped) return;
      stopped = true;
      unlisten();
      if (sub !== undefined) leave(sub);
    },
  };
}

function problemOf(error: unknown): UsageProblem {
  if (!(error instanceof CoreError)) return "failed";
  switch (error.code) {
    case "response_too_large":
      return "too_large";
    case "not_found":
      return "not_found";
    case "unknown_op":
      return "unsupported";
    default:
      return "failed";
  }
}

interface Plan<A, T> {
  args: Accessor<A | null>;
  minMs: number;
  subscribe: (args: A, client: CoreClient) => Subscribe;
  ask: (client: CoreClient, args: A) => Promise<T>;
  rule: () => EventRule<T>;
  /** When the answer changes by the clock alone. */
  next: (result: T) => number | null;
  /** Events that make the view read something, beside asking again. */
  hears?: () => {
    seed: (terminals: readonly Common_Terminal[]) => void;
    event: (
      client: CoreClient,
      args: A,
      event: Wire["subscriptionEvent"],
      result: T | undefined,
      active: () => boolean,
    ) => void;
  };
  /** The first answer since the view opened or the core came back. */
  opened?: (
    client: CoreClient,
    args: A,
    result: T,
    active: () => boolean,
  ) => void;
}

/**
 * What a result is about. A longer list of it is the same question, so its
 * first rows stay until the rest is there.
 */
const selectionOf = (args: object) =>
  JSON.stringify({ ...args, limit: undefined });

export function createCoreUsageSource(
  core: CoreSource,
  refreshQwen?: () => void,
): UsageSource {
  function watch<A extends object, T>(plan: Plan<A, T>): UsageWatch<T> {
    // The arguments as text: an equal object is no change.
    const key = createMemo(() => {
      const args = plan.args();
      return args === null ? null : JSON.stringify(args);
    });
    const selection = createMemo(() => {
      const args = plan.args();
      return args === null ? null : selectionOf(args);
    });
    const [answer, setAnswer] = createSignal<{
      key: string;
      selection: string;
      result: T;
    }>();
    /** The answer to what is asked now, never another selection's. */
    const current = () => {
      const given = answer();
      return given?.selection === selection() ? given : undefined;
    };
    const [problem, setProblem] = createSignal<UsageProblem | null>(null);
    const [attempt, setAttempt] = createSignal(0);
    const startOver = () => setAttempt((count) => count + 1);
    /** What to do when the last answer's time comes. */
    let due = () => {};
    // One for all runs below: «Остальные», «Повторить» and a new connection
    // ask about the same selection, and a failure leaves its last answer's time.
    const clock = createDeadline(() => due());

    createEffect(
      () => ({ key: key(), client: core.currentClient(), attempt: attempt() }),
      ({ key: asked, client }) => {
        setProblem(null);
        const args = untrack(plan.args);
        if (asked === null || args === null || !client) return;
        if (!client.welcome.features.includes(USAGE_FEATURE)) {
          setProblem("unsupported");
          return;
        }
        let active = true;
        let last: T | undefined;
        const selected = selectionOf(args);
        const fail = (error: unknown) => {
          const failed = problemOf(error);
          setProblem(failed);
          // The other problems have the same answer an hour later, and another
          // selection's time says nothing about this one.
          if (failed === "failed" && untrack(answer)?.selection === selected)
            clock.restore();
        };
        const rule = plan.rule();
        const hears = plan.hears?.();
        const pacer = createPacer(plan.minMs, async () => {
          clock.pause();
          try {
            const result = await plan.ask(client, args);
            if (!active) return;
            const first = last === undefined;
            last = result;
            setAnswer({ key: asked, selection: selected, result });
            setProblem(null);
            clock.set(plan.next(result));
            if (first) plan.opened?.(client, args, result, () => active);
          } catch (error) {
            if (active) fail(error);
          }
        });
        due = pacer.poke;
        // Subscribed first, so no change falls between the answer and the
        // events that follow it.
        const feed = follow(client, plan.subscribe(args, client), {
          terminals: (terminals) => {
            rule.seed(terminals);
            hears?.seed(terminals);
          },
          event: (event) => {
            hears?.event(client, args, event, last, () => active);
            if (rule.matters(event, last)) pacer.poke();
          },
          gap: pacer.poke,
        });
        feed.ready.then(pacer.poke, (error: unknown) => {
          if (!active) return;
          // Without its events the view has to subscribe anew.
          due = startOver;
          fail(error);
        });
        const stop = () => {
          if (!active) return;
          active = false;
          pacer.stop();
          clock.pause();
          feed.stop();
        };
        // The requests of a closed connection fail; the next client asks anew.
        const unlisten = client.onClose(stop);
        return () => {
          unlisten();
          stop();
        };
      },
    );

    return {
      result: () => current()?.result,
      pending: () => key() !== null && current()?.key !== key(),
      problem: () => {
        const found = problem();
        const client = core.currentClient();
        if (found === "unsupported" && client)
          return unavailableUsage(
            client.welcome.principal.kind,
            core.core.buildCheck(),
          );
        return (
          found ??
          (current() === undefined && connectionProblem(core.core.connection())
            ? "offline"
            : null)
        );
      },
      retry: startOver,
    };
  }

  const keepVisible = createVisibleLimits(core.currentClient);

  // Account reads for a core without visible refresh, four at a time.
  const [reads, setReads] = createSignal<
    ReadonlyMap<string, "running" | "failed">
  >(new Map());
  const running = new Set<string>();
  let waiting: {
    client: CoreClient;
    id: string;
    active: () => boolean;
  }[] = [];
  function mark(id: string, state: "running" | "failed" | null) {
    setReads((current) => {
      const next = new Map(current);
      if (state === null) next.delete(id);
      else next.set(id, state);
      return next;
    });
  }
  function pump() {
    while (running.size < READS_AT_ONCE) {
      const next = waiting.shift();
      if (!next) return;
      const { client, id } = next;
      if (!next.active() || running.has(id)) continue;
      running.add(id);
      mark(id, "running");
      const done = (state: "failed" | null) => {
        running.delete(id);
        mark(id, state);
        pump();
      };
      client
        .request("account.read_limits", { account_id: id }, undefined, {
          background: true,
        })
        .then(
          () => done(null),
          // A lost connection says nothing about the account.
          (error: unknown) =>
            done(error instanceof CoreError ? "failed" : null),
        );
    }
  }
  function queue(client: CoreClient, id: string, active: () => boolean) {
    if (running.has(id)) return;
    waiting = [
      ...waiting.filter((read) => read.id !== id),
      { client, id, active },
    ];
    pump();
  }

  return {
    watchLimits(scope) {
      let open = true;
      onCleanup(() => {
        open = false;
        waiting = waiting.filter((read) => read.active());
      });
      const [supportedBy, setSupportedBy] = createSignal<CoreClient>();
      const limits = watch<LimitsScope, LimitsResult>({
        args: scope,
        minMs: LIMITS_MS,
        // Without `project_id` within a scope too: another project's spend
        // on the same account changes the shares (2.7).
        subscribe: () => ({
          topics: ["accounts", "roles", "terminals", "projects", "usage"],
        }),
        ask: (client, { projectId }) =>
          client.request(
            "usage.limits",
            projectId === null ? {} : { project_id: projectId },
            undefined,
            { background: true },
          ),
        rule: createLimitsRule,
        next: (result) => delayUntil(result.as_of, result.next_change_at),
        hears: () => {
          const agents = createAgentReads();
          return {
            seed: agents.seed,
            event(client, { projectId, reads }, event, result, active) {
              if (!result || result.visible_refresh || reads === "none") return;
              const own = reads === "project" ? projectId : null;
              for (const id of agents.accounts(event, result, own))
                queue(client, id, active);
            },
          };
        },
        opened(client, { reads: which }, result, active) {
          if (
            which !== "none" &&
            result.accounts.some(({ client }) => client === "qwen_code")
          ) {
            refreshQwen?.();
          }
          setSupportedBy(result.visible_refresh ? client : undefined);
          if (result.visible_refresh || which === "none") return;
          for (const account of result.accounts) {
            if (which === "project" && account.place === "other") continue;
            if (readsOnOpen(account)) queue(client, account.account_id, active);
          }
        },
      });
      return {
        ...limits,
        showAccounts(ids) {
          keepVisible(() =>
            scope() !== null &&
            supportedBy() === core.currentClient() &&
            limits.result()?.visible_refresh
              ? ids()
              : [],
          );
        },
        reading: (id) =>
          limits.result()?.visible_refresh
            ? limits
                .result()
                ?.accounts.find((account) => account.account_id === id)?.renewal
                ?.state === "reading"
            : reads().get(id) === "running",
        readFailed: (id) =>
          !limits.result()?.visible_refresh && reads().get(id) === "failed",
        read(id) {
          const client = untrack(core.currentClient);
          if (client && !untrack(limits.result)?.visible_refresh)
            queue(client, id, () => open);
        },
      };
    },
    watchSpend: (args) =>
      watch<SpendArgs, SpendResult>({
        args,
        minMs: LEDGER_MS,
        subscribe: ({ filter }) => ledgerTopics(filter?.project_id),
        ask: (client, asked) =>
          client.request("usage.spend", asked, undefined, { background: true }),
        rule: createLedgerRule,
        next: (result) => {
          // An archived month has already ended. Its retention boundary can
          // still move as hours age out of the ledger.
          const refreshCalendar = delayUntil(
            result.as_of,
            result.calendar?.refresh_at ?? null,
          );
          let refreshUsage: number | null;
          if (result.month_coverage && result.to <= result.as_of) {
            const hour = 3_600_000;
            refreshUsage = hour - (Date.parse(result.as_of) % hour) + 1;
          } else {
            refreshUsage = delayUntil(result.as_of, result.to);
          }
          if (refreshCalendar === null) return refreshUsage;
          if (refreshUsage === null) return refreshCalendar;
          return Math.min(refreshUsage, refreshCalendar);
        },
      }),
    watchModels: (args) =>
      watch<ModelsArgs, ModelsResult>({
        args,
        minMs: LEDGER_MS,
        subscribe: ({ filter }, client) => {
          const scope = ledgerTopics(filter?.project_id);
          if (client.welcome.features.includes("tasks"))
            scope.topics.push("tasks");
          return scope;
        },
        ask: (client, asked) =>
          client.request("usage.models", asked, undefined, {
            background: true,
          }),
        rule: () => {
          const ledger = createLedgerRule();
          return {
            ...ledger,
            matters: (event, result) =>
              event.name === "task.updated" ||
              (event.name === "usage.changed" &&
                result?.outcomes.state === "available") ||
              ledger.matters(event, result),
          };
        },
        next: (result) => delayUntil(result.as_of, result.to),
      }),
  };
}

function ledgerTopics(projectId: string | undefined): Subscribe {
  return {
    topics: ["usage", "terminals"],
    ...(projectId === undefined ? {} : { project_id: projectId }),
  };
}
