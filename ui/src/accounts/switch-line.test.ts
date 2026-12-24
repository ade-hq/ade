// The one line of an agent's tab about its account (ADE-519; docs/contracts/pick.md, "What the
// agent's tab says"). A wrong line blames an account that the agent did not pass over, or names a
// time that has gone by.
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type { Result } from "../ipc/wire";
import type { Common_AccountPlanSlowedFrom } from "../ipc/wire.generated";
import { catalogs, strings } from "../strings";
import { switchLine } from "./switch-line";

type Preview = Result<"account.plan.preview">;
type Shown = Pick<Preview, "active" | "outcome">;

// The bare time today and the day with it on another day, both by the local clock.
const local = (day: number, hour: number, minute: number) =>
  new Date(2026, 11, day, hour, minute);
const until = local(24, 12, 25).toISOString();
const now = local(24, 12, 0).getTime();
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"], now });
});
afterEach(() => {
  vi.useRealTimers();
});

const text = strings.accounts.plan;
const { ru, en } = catalogs;
const [day, night, spare] = ["day", "night", "spare"] as const;
const name = (id: string) => id.toUpperCase();

const slowed = (
  over: Partial<Common_AccountPlanSlowedFrom> = {},
): Common_AccountPlanSlowedFrom => ({
  account_id: day,
  reason: "no_room",
  window: "five_hour",
  used_percent: 98,
  until,
  ...over,
});

/** The agent runs on `night`. */
const onNight = (
  slowed_from?: Common_AccountPlanSlowedFrom,
  outcome: Shown["outcome"] = null,
): Shown => ({
  active: {
    account_id: night,
    client: "claude_code",
    chosen_by: "plan",
    ...(slowed_from && { slowed_from }),
  },
  outcome,
});

const switched = (
  from: string,
  over: Partial<NonNullable<Shown["outcome"]>> = {},
): NonNullable<Shown["outcome"]> => ({
  id: "move",
  from_account_id: from,
  to_account_id: night,
  transition: "resume",
  done: true,
  share_percent: null,
  failure: null,
  ...over,
});

const line = (shown: Shown, blocked = false, at = now) =>
  switchLine(shown, name, at, blocked);
// Built in the case: the words of a time go by its clock.
const reason = () => text.slowedFrom("NIGHT", "DAY", until);

describe("an agent that the plan started past a slowed account", () => {
  test("says the account, the slowed one and the time", () => {
    expect(line(onNight(slowed()))).toBe(reason());
    expect(ru.accounts.plan.slowedFrom("NIGHT", "DAY", until)).toBe(
      "Агент работает на «NIGHT»: аккаунт «DAY» замедлен до 12:25.",
    );
    expect(en.accounts.plan.slowedFrom("NIGHT", "DAY", until)).toBe(
      "The agent runs on “NIGHT”: account “DAY” is slowed down until 12:25.",
    );
  });

  test("says it while the time is not known, and not once it has passed", () => {
    expect(line(onNight(slowed({ until: null })))).toBe(
      text.slowedFrom("NIGHT", "DAY"),
    );
    expect(ru.accounts.plan.slowedFrom("NIGHT", "DAY")).toBe(
      "Агент работает на «NIGHT»: аккаунт «DAY» замедлен до сброса лимита.",
    );
    expect(en.accounts.plan.slowedFrom("NIGHT", "DAY")).toBe(
      "The agent runs on “NIGHT”: account “DAY” is slowed down until the limit resets.",
    );
    const reset = Date.parse(until);
    expect(line(onNight(slowed()), false, reset - 1)).toBe(reason());
    expect(line(onNight(slowed()), false, reset)).toBeUndefined();
  });

  test("speaks of another model when the reserve of Claude is kept", () => {
    const kept = onNight(slowed({ reason: "claude_reserve" }));
    expect(line(kept)).toBe(text.claudeReserve);
  });

  test("says nothing of the account it runs on, and nothing without a reason", () => {
    // Only the model or the effort is another one then.
    expect(line(onNight(slowed({ account_id: night })))).toBeUndefined();
    expect(line(onNight())).toBeUndefined();
    expect(line({ active: null, outcome: null })).toBeUndefined();
  });

  test("leaves the reason to the list of a blocked move", () => {
    expect(line(onNight(slowed()), true)).toBeUndefined();
    const moved = onNight(slowed(), switched(day));
    expect(line(moved, true)).toBe(text.switched("NIGHT", "DAY"));
  });
});

describe("beside the last switch", () => {
  test("a switch away from the slowed account reads once, with its reason", () => {
    expect(line(onNight(slowed(), switched(day)))).toBe(reason());
    // The reason has passed, and the switch still explains the agent.
    expect(
      line(onNight(slowed(), switched(day)), false, Date.parse(until)),
    ).toBe(text.switched("NIGHT", "DAY"));
  });

  test("a switch from another account is what the person sees", () => {
    expect(line(onNight(slowed(), switched(spare)))).toBe(
      text.switched("NIGHT", "SPARE"),
    );
  });

  test("a switch that failed comes before the reason", () => {
    const failed = (over: Partial<NonNullable<Shown["outcome"]>>) =>
      line(onNight(slowed(), switched(day, { done: false, ...over })));
    const role = strings.terminal.role;
    expect(failed({ failure: "rolled_back" })).toBe(role.moveRolledBack);
    expect(failed({ failure: "old_lost" })).toBe(role.moveOldLost);
    expect(failed({})).toBe(role.moveFailed);
    expect(failed({ transition: "handover" })).toBe(text.handoverFailed);
  });

  test("a switch without a slowdown keeps its words", () => {
    expect(line(onNight(undefined, switched(day)))).toBe(
      text.switched("NIGHT", "DAY"),
    );
    expect(line(onNight(undefined, switched(day, { share_percent: 30 })))).toBe(
      text.switchedShare("NIGHT", "DAY", "30"),
    );
  });
});
