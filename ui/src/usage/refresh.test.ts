// When the views ask again and which accounts opening «Лимиты» reads
// (docs/contracts/usage.md 2.6, 2.7, 3.8).
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type { Common_Terminal, Wire } from "../ipc/wire.generated";
import {
  RETRY_MS,
  createAgentReads,
  createDeadline,
  createLedgerRule,
  createLimitsRule,
  createPacer,
  delayUntil,
  readBar,
  readsOnOpen,
} from "./refresh";
import type { LimitsAccount, LimitsResult } from "./usage-source";

type Event = Wire["subscriptionEvent"];
type Reading = LimitsAccount["reading"];

const at = "2026-12-12T05:00:00.000Z";

const event = (name: string, data: object) =>
  ({ t: "evt", sub: 1, ev: 2, name, data }) as unknown as Event;

const terminal = (fields: object) =>
  ({
    id: "tab",
    state: "running",
    generation: 1,
    accounts: [],
    agent: {},
    ...fields,
  }) as unknown as Common_Terminal;

const account = (
  reading: Reading,
  client: LimitsAccount["client"] = "codex",
): LimitsAccount => ({
  account_id: "one",
  client,
  label: "one",
  kind: "subscription",
  is_default: false,
  sign_in: "signed_in",
  reading,
  projects: [],
});

describe("the wait for a change by the clock", () => {
  test("is counted from the core's own time", () => {
    expect(delayUntil(at, "2026-12-12T05:00:30.000Z")).toBe(30_000);
    expect(delayUntil(at, "2026-12-12T04:59:00.000Z")).toBe(0);
    expect(delayUntil(at, null)).toBeNull();
  });

  test("stays within a browser's longest timer", () => {
    // A `used` relation lapses after 30 days; a longer timer fires at once.
    expect(delayUntil(at, "2027-01-11T05:00:00.000Z")).toBe(2 ** 31 - 1);
  });
});

describe("the deadline of an answer", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  test("stands after a failed request that came before it", async () => {
    const ask = vi.fn();
    const clock = createDeadline(ask);
    clock.set(60_000);
    await vi.advanceTimersByTimeAsync(20_000);
    // An event asked again, and that request failed.
    clock.pause();
    await vi.advanceTimersByTimeAsync(1_000);
    clock.restore();
    await vi.advanceTimersByTimeAsync(38_999);
    expect(ask).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(ask).toHaveBeenCalledTimes(1);
  });

  test("is tried after a pause when its own request failed", async () => {
    const ask = vi.fn(() => {
      clock.pause();
      clock.restore();
    });
    const clock = createDeadline(ask);
    clock.set(1_000);
    await vi.advanceTimersByTimeAsync(1_000);
    expect(ask).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(RETRY_MS - 1);
    expect(ask).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(ask).toHaveBeenCalledTimes(2);
  });

  test("an answer that no clock changes sets none", async () => {
    const ask = vi.fn();
    const clock = createDeadline(ask);
    clock.restore();
    clock.set(1_000);
    clock.set(null);
    clock.restore();
    await vi.advanceTimersByTimeAsync(10 * RETRY_MS);
    expect(ask).not.toHaveBeenCalled();
  });
});

describe("the pacer", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  test("asks at once, then once more for every demand within the pause", async () => {
    const ask = vi.fn(() => Promise.resolve());
    const pacer = createPacer(500, ask);
    pacer.poke();
    expect(ask).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(100);
    pacer.poke();
    pacer.poke();
    await vi.advanceTimersByTimeAsync(399);
    expect(ask).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(ask).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(ask).toHaveBeenCalledTimes(2);
  });

  test("never has two requests out, and asks again after a slow one", async () => {
    let answer = () => {};
    const ask = vi.fn(
      () =>
        new Promise<void>((resolve) => {
          answer = resolve;
        }),
    );
    const pacer = createPacer(500, ask);
    pacer.poke();
    await vi.advanceTimersByTimeAsync(2_000);
    pacer.poke();
    expect(ask).toHaveBeenCalledTimes(1);
    answer();
    await vi.advanceTimersByTimeAsync(0);
    expect(ask).toHaveBeenCalledTimes(2);
  });

  test("asks nothing once stopped", async () => {
    const ask = vi.fn(() => Promise.resolve());
    const pacer = createPacer(500, ask);
    pacer.poke();
    await vi.advanceTimersByTimeAsync(0);
    pacer.poke();
    pacer.stop();
    pacer.poke();
    await vi.advanceTimersByTimeAsync(5_000);
    expect(ask).toHaveBeenCalledTimes(1);
  });
});

describe("the events of «Лимиты»", () => {
  const shown = {
    accounts: [account({ state: "none", why: "no_reading" })],
  } as unknown as LimitsResult;

  test("a terminal counts by its state, start and accounts alone", () => {
    const rule = createLimitsRule();
    rule.seed([terminal({})]);
    const updated = (fields: object) =>
      rule.matters(
        event("terminal.updated", { terminal: terminal(fields) }),
        shown,
      );
    expect(updated({ title: "another title" })).toBe(false);
    expect(updated({ generation: 2 })).toBe(true);
    expect(updated({ generation: 2 })).toBe(false);
    expect(updated({ generation: 2, state: "exited" })).toBe(true);
  });

  test("recorded usage counts for an account on screen", () => {
    const rule = createLimitsRule();
    const changed = (id: string) =>
      rule.matters(event("usage.changed", { account_ids: [id] }), shown);
    expect(changed("one")).toBe(true);
    expect(changed("two")).toBe(false);
  });

  test("a change of accounts, roles and projects counts", () => {
    const rule = createLimitsRule();
    for (const name of ["account.updated", "role.removed", "project.updated"])
      expect(rule.matters(event(name, {}), shown), name).toBe(true);
    expect(rule.matters(event("machine.load", {}), shown)).toBe(false);
  });
});

describe("the events of «Расход» and «Модели»", () => {
  const period = {
    from: "2026-12-05T05:00:00.000Z",
    to: "2026-12-12T05:00:00.000Z",
  };

  test("recorded usage counts inside the period on screen", () => {
    const rule = createLedgerRule();
    const changed = (first_hour: string, last_hour: string) =>
      rule.matters(event("usage.changed", { first_hour, last_hour }), period);
    expect(
      changed("2026-12-12T04:00:00.000Z", "2026-12-12T04:00:00.000Z"),
    ).toBe(true);
    // An import of old sessions, and the hour after the period's end.
    expect(
      changed("2026-11-01T00:00:00.000Z", "2026-11-02T00:00:00.000Z"),
    ).toBe(false);
    expect(
      changed("2026-12-12T05:00:00.000Z", "2026-12-12T05:00:00.000Z"),
    ).toBe(false);
  });

  test("a launch counts once, whatever its terminal reports later", () => {
    const rule = createLedgerRule();
    rule.seed([terminal({})]);
    const updated = (fields: object) =>
      rule.matters(
        event("terminal.updated", { terminal: terminal(fields) }),
        period,
      );
    expect(updated({ state: "exited" })).toBe(false);
    expect(updated({ generation: 2 })).toBe(true);
    expect(updated({ generation: 2 })).toBe(false);
    expect(updated({ generation: 3, agent: null })).toBe(false);
  });
});

describe("the reads", () => {
  const windows = {
    source: "codex_app_server" as const,
    read_at: at,
    completeness: "complete" as const,
    headline: null,
    windows: [],
  };
  const none = (why: Extract<Reading, { state: "none" }>["why"]): Reading => ({
    state: "none",
    why,
  });

  test("opening reads what is missing or old, not what cannot be read", () => {
    expect(readsOnOpen(account(none("no_reading")))).toBe(true);
    expect(readsOnOpen(account(none("agy_no_windows"), "antigravity"))).toBe(
      true,
    );
    expect(readsOnOpen(account({ state: "stale", ...windows }))).toBe(true);
    expect(
      readsOnOpen(
        account({ state: "empty", source: "codex_app_server", read_at: at }),
      ),
    ).toBe(true);
    expect(readsOnOpen(account({ state: "fresh", ...windows }))).toBe(false);
    expect(readsOnOpen(account(none("probe_blocked"), "claude_code"))).toBe(
      true,
    );
    for (const why of [
      "quota_only",
      "signed_out",
      "probe_not_eligible",
      "claude_platform_unsupported",
    ] as const)
      expect(readsOnOpen(account(none(why))), why).toBe(false);
  });

  test("«Обновить» names why it would bring nothing", () => {
    expect(readBar(account({ state: "fresh", ...windows }))).toBeNull();
    expect(readBar(account({ state: "stale", ...windows }))).toBeNull();
    expect(readBar(account(none("no_reading")))).toBeNull();
    expect(readBar(account(none("agy_no_windows"), "antigravity"))).toBeNull();
    expect(readBar(account(none("probe_blocked"), "claude_code"))).toBeNull();
    for (const why of [
      "signed_out",
      "probe_not_eligible",
      "claude_platform_unsupported",
    ] as const)
      expect(readBar(account(none(why))), why).toBe(why);
    // Also with the quota error's reading: only the next error brings another.
    expect(readBar(account({ state: "fresh", ...windows }, "qwen_code"))).toBe(
      "quota_only",
    );
    expect(readBar(account(none("quota_only"), "qwen_code"))).toBe(
      "quota_only",
    );
  });
});

describe("an agent that starts under an open view", () => {
  const waiting = account({ state: "none", why: "no_reading" }, "open_code2");
  const result = (...accounts: LimitsAccount[]) =>
    ({ accounts }) as unknown as LimitsResult;
  const runs = (fields: object = {}) =>
    event("terminal.updated", {
      terminal: terminal({
        project_id: "project",
        accounts: [{ client: "open_code2", account_id: "one" }],
        ...fields,
      }),
    });

  test("is asked about once, for the account it runs on", () => {
    const reads = createAgentReads();
    reads.seed([]);
    expect(
      reads.accounts(runs({ state: "starting" }), result(waiting), null),
    ).toEqual([]);
    expect(reads.accounts(runs(), result(waiting), null)).toEqual(["one"]);
    expect(reads.accounts(runs(), result(waiting), null)).toEqual([]);
    expect(
      reads.accounts(runs({ generation: 2 }), result(waiting), null),
    ).toEqual(["one"]);
  });

  test("is not asked about where the answer is known or no agent is new", () => {
    const answered = account(
      { state: "none", why: "opencode_no_windows" },
      "open_code2",
    );
    const ask = (
      terminalFields: object,
      shown: LimitsAccount,
      projectId: string | null = null,
    ) =>
      createAgentReads().accounts(
        runs(terminalFields),
        result(shown),
        projectId,
      );
    expect(ask({}, answered)).toEqual([]);
    expect(
      ask({}, account({ state: "none", why: "no_reading" }, "claude_code")),
    ).toEqual([]);
    expect(ask({ accounts: [] }, waiting)).toEqual([]);
    expect(ask({ agent: undefined }, waiting)).toEqual([]);
    expect(ask({}, waiting, "another")).toEqual([]);
    expect(ask({}, waiting, "project")).toEqual(["one"]);
    const seeded = createAgentReads();
    seeded.seed([terminal({})]);
    expect(seeded.accounts(runs(), result(waiting), null)).toEqual([]);
  });
});
