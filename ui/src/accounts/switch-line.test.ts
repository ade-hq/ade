// The one line of an agent's tab about its account (ADE-519; docs/contracts/pick.md, "What the
// agent's tab says"). A wrong line blames an account that the agent did not pass over, or names a
// time that has gone by.
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type { Result } from "../ipc/wire";
import type { Common_AccountPlanSlowedFrom } from "../ipc/wire.generated";
import { catalogs, strings } from "../strings";
import { modelLine, switchLine } from "./switch-line";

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

  test("a return before the announced reset says so", () => {
    const early = switched(day, { early_return: true });
    expect(line(onNight(undefined, early))).toBe(text.returnedEarly);
    expect(ru.accounts.plan.returnedEarly).toBe(
      "Вернулся раньше срока: лимит аккаунта снова свободен",
    );
    expect(en.accounts.plan.returnedEarly).toBe(
      "Back early: the account's limit has room again",
    );
  });

  test("a switch without a slowdown keeps its words", () => {
    expect(line(onNight(undefined, switched(day)))).toBe(
      text.switched("NIGHT", "DAY"),
    );
    expect(line(onNight(undefined, switched(day, { share_percent: 30 })))).toBe(
      text.switchedShare("NIGHT", "DAY", 30),
    );
  });
});

// A wrong line names a model that the agent did not run, or gives a reason that nobody knows.
describe("a new session that ADE opened on another model", () => {
  const [fable, opus] = ["claude-fable-5-2", "claude-opus-5-6"] as const;
  type Model = NonNullable<NonNullable<Shown["outcome"]>["model"]>;
  const gone = (model?: Model, over: Partial<Shown["outcome"]> = {}) =>
    modelLine({
      outcome: switched(day, {
        transition: "handover",
        ...(model && { model }),
        ...over,
      }),
    });

  test("says both models and the reason", () => {
    const said = (words: typeof ru, reason: NonNullable<Model["reason"]>) => {
      const { modelChanged, modelReasons } = words.accounts.plan;
      const names = ["Claude Fable 5.2", "Claude Opus 5.6"] as const;
      return modelChanged(...names, modelReasons[reason]);
    };
    const expected = {
      not_allowed: [
        "новые сессии на прежней запрещены в настройках",
        "new sessions on the old one are off in settings",
      ],
      paused: ["прежняя на паузе", "the old one is paused"],
      not_on_account: [
        "на этом аккаунте прежней нет",
        "the old one is not on this account",
      ],
      no_room: [
        "для прежней не хватило лимита",
        "too little limit was left for the old one",
      ],
      overloaded: ["прежняя была перегружена", "the old one was overloaded"],
    } as const;
    for (const reason of Object.keys(expected) as (keyof typeof expected)[]) {
      const [russian, english] = expected[reason];
      expect(said(ru, reason)).toBe(
        `Сменил модель с Claude Fable 5.2 на Claude Opus 5.6: ${russian}.`,
      );
      expect(said(en, reason)).toBe(
        `Changed the model from Claude Fable 5.2 to Claude Opus 5.6: ${english}.`,
      );
      expect(gone({ from: fable, to: opus, reason })).toBe(
        said(strings, reason),
      );
    }
  });

  test("ends after the new model when the reason is not known", () => {
    const names = ["Claude Fable 5.2", "Claude Opus 5.6"] as const;
    const bare = text.modelChanged(...names);
    expect(ru.accounts.plan.modelChanged(...names)).toBe(
      "Сменил модель с Claude Fable 5.2 на Claude Opus 5.6.",
    );
    expect(en.accounts.plan.modelChanged(...names)).toBe(
      "Changed the model from Claude Fable 5.2 to Claude Opus 5.6.",
    );
    expect(gone({ from: fable, to: opus })).toBe(bare);
    // A reason that only a newer core knows.
    const newer = { from: fable, to: opus, reason: "later" } as unknown;
    expect(gone(newer as Model)).toBe(bare);
  });

  test("says nothing without another model, or when the switch failed", () => {
    expect(gone()).toBeUndefined();
    expect(modelLine({ outcome: null })).toBeUndefined();
    const model = { from: fable, to: opus };
    expect(gone(model, { done: false })).toBeUndefined();
  });

  test("leaves the line about the account as it is", () => {
    const outcome = switched(day, { model: { from: fable, to: opus } });
    expect(line(onNight(undefined, outcome))).toBe(
      text.switched("NIGHT", "DAY"),
    );
    expect(line(onNight(slowed(), outcome))).toBe(reason());
  });
});
