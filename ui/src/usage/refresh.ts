// When «Лимиты», «Расход» and «Модели» ask the core again, and which accounts
// opening «Лимиты» reads (docs/contracts/usage.md 2.6, 2.7, 3.8). Plain rules
// without a view or a connection, so they are tested alone.
import type { Common_Terminal as Terminal, Wire } from "../ipc/wire.generated";
import type { LimitsAccount, LimitsResult } from "./usage-source";

type Event = Wire["subscriptionEvent"];

/** «Лимиты» asks at most once per half second, the ledger's views per second. */
export const LIMITS_MS = 500;
export const LEDGER_MS = 1_000;

/** `account.read_limits` calls at a time. */
export const READS_AT_ONCE = 4;

/** The pause before a request the clock started and that failed runs again. */
export const RETRY_MS = 30_000;

/** Browsers fire a longer timer at once. */
const LONGEST_TIMER_MS = 2 ** 31 - 1;

/**
 * How long until `at`, by the core's clock: both times are the core's, so a
 * phone with another clock waits as long as the window does.
 */
export function delayUntil(asOf: string, at: string | null): number | null {
  if (at === null) return null;
  const delay = Date.parse(at) - Date.parse(asOf);
  return Math.min(LONGEST_TIMER_MS, Math.max(0, delay));
}

/**
 * Runs `ask` on demand, its starts at least `minMs` apart and never two at
 * once. Demands that come meanwhile are one more run. An immediate demand
 * bypasses the spacing, but still waits for the current run to settle.
 */
export function createPacer(minMs: number, ask: () => Promise<void>) {
  type Reading = {
    done: Promise<void>;
    finish: () => void;
    immediate: boolean;
  };
  let last = -Infinity;
  let current: Reading | undefined;
  let next: Reading | undefined;
  let stopped = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  function start() {
    timer = undefined;
    const reading = next;
    if (!reading) return;
    current = reading;
    next = undefined;
    last = performance.now();
    const finish = () => {
      current = undefined;
      reading.finish();
      schedule();
    };
    void ask().then(finish, finish);
  }

  function schedule() {
    if (stopped || current || !next || timer !== undefined) return;
    const wait = next.immediate ? 0 : last + minMs - performance.now();
    if (wait <= 0) start();
    else timer = setTimeout(start, wait);
  }

  function demand(immediate: boolean) {
    if (stopped) return Promise.resolve();
    if (!next) {
      let finish!: () => void;
      const done = new Promise<void>((resolve) => (finish = resolve));
      next = { done, finish, immediate };
    } else if (immediate && !next.immediate) {
      next.immediate = true;
      clearTimeout(timer);
      timer = undefined;
    }
    const { done } = next;
    schedule();
    return done;
  }

  return {
    /** Resolves when the read requested by this demand settles or is stopped. */
    poke() {
      return demand(false);
    },
    expedite() {
      return demand(true);
    },
    stop() {
      stopped = true;
      clearTimeout(timer);
      current?.finish();
      next?.finish();
      next = undefined;
    },
  };
}

/**
 * A person waiting for the coalesced read gets foreground admission.
 * A press can cancel a background read and bypass spacing.
 */
export function createReadPacer(
  minMs: number,
  ask: (background: boolean, signal: AbortSignal) => Promise<void>,
) {
  let foreground = false;
  let active: { background: boolean; controller: AbortController } | undefined;
  const reads = createPacer(minMs, async () => {
    const background = !foreground;
    foreground = false;
    const controller = new AbortController();
    active = { background, controller };
    try {
      await ask(background, controller.signal);
    } finally {
      active = undefined;
    }
  });
  function demand(background: boolean, immediate: boolean) {
    foreground ||= !background;
    if (immediate && active?.background) active.controller.abort();
    return immediate ? reads.expedite() : reads.poke();
  }
  return {
    poke(background: boolean) {
      return demand(background, false);
    },
    press() {
      return demand(false, true);
    },
    stop() {
      reads.stop();
      active?.controller.abort();
    },
  };
}

/** A clock tick only reads when the previous tick has settled. */
export function pollRead(
  ms: number,
  read: (signal: AbortSignal, first: boolean) => Promise<unknown> | undefined,
  immediately = false,
) {
  const visit = new AbortController();
  let reading = false;
  function tick(first = false) {
    if (reading) return;
    reading = true;
    void Promise.resolve()
      .then(() => {
        if (!visit.signal.aborted) return read(visit.signal, first);
      })
      .then(
        () => (reading = false),
        () => (reading = false),
      );
  }
  if (immediately) tick(true);
  const timer = setInterval(tick, ms);
  return () => {
    clearInterval(timer);
    visit.abort();
  };
}

/**
 * Asks again when an answer changes by the clock alone. A request pauses it;
 * a failed one leaves the last answer's time standing, and a time that has
 * passed meanwhile is tried after a pause.
 */
export function createDeadline(poke: () => void) {
  let due: number | null = null;
  let timer: ReturnType<typeof setTimeout> | undefined;
  return {
    pause() {
      clearTimeout(timer);
    },
    set(delay: number | null) {
      clearTimeout(timer);
      due = delay === null ? null : performance.now() + delay;
      if (delay !== null) timer = setTimeout(poke, delay);
    },
    restore() {
      clearTimeout(timer);
      if (due === null) return;
      const left = due - performance.now();
      timer = setTimeout(poke, left > 0 ? left : RETRY_MS);
    },
  };
}

/** What a view remembers of the terminals to tell a change that counts. */
export interface EventRule<T> {
  seed(terminals: readonly Terminal[]): void;
  /** The event may change the result on screen. */
  matters(event: Event, result: T | undefined): boolean;
}

export function createLimitsRule(): EventRule<LimitsResult> {
  const seen = new Map<string, string>();
  const mark = (terminal: Terminal) =>
    JSON.stringify([
      terminal.state,
      terminal.generation,
      terminal.accounts ?? [],
    ]);
  return {
    seed(terminals) {
      seen.clear();
      for (const terminal of terminals) seen.set(terminal.id, mark(terminal));
    },
    matters(event, result) {
      switch (event.name) {
        case "account.added":
        case "account.updated":
        case "account.removed":
        case "account.project.updated":
        case "account.move.updated":
        case "role.added":
        case "role.removed":
        case "project.added":
        case "project.updated":
        case "project.removed":
        case "terminal.exited":
          return true;
        case "terminal.removed":
          seen.delete(event.data.terminal_id);
          return true;
        case "terminal.added":
        case "terminal.updated": {
          const { terminal } = event.data;
          const next = mark(terminal);
          const changed = seen.get(terminal.id) !== next;
          seen.set(terminal.id, next);
          return changed || event.name === "terminal.added";
        }
        case "usage.limits.updated":
          return (
            result === undefined ||
            result.accounts.some(
              ({ account_id }) => account_id === event.data.account_id,
            )
          );
        case "usage.changed": {
          const touched = new Set(event.data.account_ids);
          return (
            result === undefined ||
            result.accounts.some((account) => touched.has(account.account_id))
          );
        }
        default:
          return false;
      }
    },
  };
}

export function createLedgerRule(): EventRule<{
  from: string;
  to: string;
  task_kinds?: readonly unknown[];
}> {
  const seen = new Set<string>();
  const mark = (terminal: Terminal) =>
    `${terminal.id}:${String(terminal.generation)}`;
  return {
    seed(terminals) {
      seen.clear();
      for (const terminal of terminals)
        if (terminal.agent) seen.add(mark(terminal));
    },
    matters(event, result) {
      switch (event.name) {
        case "terminal.added":
          if (event.data.terminal.agent) seen.add(mark(event.data.terminal));
          return true;
        case "terminal.updated": {
          const { terminal } = event.data;
          if (!terminal.agent || seen.has(mark(terminal))) return false;
          seen.add(mark(terminal));
          return true;
        }
        case "usage.changed":
          return (
            result === undefined ||
            result.task_kinds !== undefined ||
            (Date.parse(event.data.first_hour) < Date.parse(result.to) &&
              Date.parse(event.data.last_hour) >= Date.parse(result.from))
          );
        default:
          return false;
      }
    },
  };
}

/**
 * An OpenCode account's first numbers come through a running agent alone, so an
 * open view asks once when it hears that one runs (2.6). `projectId` keeps a
 * project's card to its own agents.
 */
export function createAgentReads() {
  const heard = new Set<string>();
  const runs = (terminal: Terminal) =>
    terminal.agent !== undefined && terminal.state === "running";
  const start = ({ id, generation }: Terminal) => `${id}:${String(generation)}`;
  return {
    seed(terminals: readonly Terminal[]) {
      heard.clear();
      for (const terminal of terminals)
        if (runs(terminal)) heard.add(start(terminal));
    },
    accounts(
      event: Event,
      result: LimitsResult | undefined,
      projectId: string | null,
    ): string[] {
      if (event.name !== "terminal.added" && event.name !== "terminal.updated")
        return [];
      const { terminal } = event.data;
      if (!runs(terminal) || heard.has(start(terminal))) return [];
      heard.add(start(terminal));
      if (projectId !== null && terminal.project_id !== projectId) return [];
      return (result?.accounts ?? [])
        .filter(
          ({ account_id, client, home, reading }) =>
            client === "open_code2" &&
            home === undefined &&
            reading.state === "none" &&
            reading.why === "no_reading" &&
            terminal.accounts?.some((used) => used.account_id === account_id),
        )
        .map(({ account_id }) => account_id);
    },
  };
}

/** Opening the view reads this account's limits (2.6). */
export function readsOnOpen(account: LimitsAccount): boolean {
  if (account.client === "qwen_code" || account.home) return false;
  const { reading } = account;
  switch (reading.state) {
    case "stale":
    case "empty":
      return true;
    case "none":
      return readBar(account) === null;
    case "fresh":
      return false;
  }
}

export function needsSignIn(account: LimitsAccount): boolean {
  return (
    account.home === undefined &&
    (account.sign_in === "signed_out" ||
      account.sign_in === "expired" ||
      (account.reading.state === "none" &&
        account.reading.why === "signed_out"))
  );
}

type ReadBar =
  | "home"
  | "quota_only"
  | "signed_out"
  | "probe_not_eligible"
  | "claude_platform_unsupported";

/**
 * Why «Обновить» would bring nothing for this account, or null where it can.
 * Qwen's console has its own window control. The CLI's quota error and the
 * sign-in or eligibility states cannot be refreshed by this button.
 */
export function readBar(account: LimitsAccount): ReadBar | null {
  if (account.home) return "home";
  if (account.client === "qwen_code") return "quota_only";
  const { reading } = account;
  if (reading.state !== "none") return null;
  switch (reading.why) {
    case "quota_only":
    case "signed_out":
    case "probe_not_eligible":
    case "claude_platform_unsupported":
      return reading.why;
    default:
      return null;
  }
}
