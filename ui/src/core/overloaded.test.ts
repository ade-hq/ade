// A model without capacity at its provider (ADE-560; docs/contracts/pick.md, "An overloaded
// model"). A wrong line sends the person to look for a missing account or for a limit that has not
// been reached, and a time without "try again" promises that the overload is over by then.
import { describe, expect, test } from "vitest";
import { catalogs, strings } from "../strings";
import { describeError } from "./errors";
import { waitWord } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import { heldText, overloadedText } from "./holds";
import type { Common_Terminal } from "../ipc/wire.generated";
import {
  launchLine,
  overloadedLine,
  planItem,
  unnamedReason,
  type LaunchPreview,
} from "./launch-account";
import {
  blockedByHold,
  blockedByOverload,
  moveBlockedText,
  moveSkipText,
  standingSkips,
} from "./moves";

const early = "2026-12-24T10:00:00Z";
const late = "2026-12-24T10:20:00Z";
const sonnet = "claude-sonnet-5-5";
const opus = "claude-opus-5-5";
const text = strings.core.overloaded;
const { ru, en } = catalogs;

const candidate = (reasons: string[], until?: string, model = sonnet) => ({
  account_id: "any",
  client: "claude_code",
  model,
  reasons,
  ...(until ? { until } : {}),
});

describe("a start for which every model is overloaded", () => {
  test("names the model whose next try comes first", () => {
    const candidates = [
      candidate(["vendor_limit_reached"], undefined, "claude-haiku-5-5"),
      candidate(["capacity_block"], late, opus),
      candidate(["capacity_block"], early),
    ];
    const said = text.noneFree("Claude Sonnet 5.5", early);
    expect(overloadedText("no_account", { candidates })).toBe(said);
    expect(heldText("no_account", { candidates })).toBeUndefined();
    const refused = new CoreError({
      code: "no_account",
      message: "",
      retryable: false,
      admitted: false,
      details: { candidates },
    });
    expect(describeError(refused, true).text).toBe(said);
    // A restart stopped nothing, and the line says so.
    expect(overloadedText("no_account", { candidates }, true)).toBe(
      text.noneFreeRunning("Claude Sonnet 5.5", early),
    );
  });

  test("gives way to a hold that ends earlier, and to every other reason", () => {
    const held = [
      candidate(["capacity_block"], late),
      candidate(["account_held"], early),
    ];
    expect(overloadedText("no_account", { candidates: held })).toBeUndefined();
    expect(heldText("no_account", { candidates: held })).toBe(
      strings.core.held.noneFree(early),
    );
    for (const candidates of [
      [candidate(["capacity_block", "vendor_limit_reached"], early)],
      [candidate(["vendor_limit_reached"], early)],
      [],
      undefined,
    ])
      expect(overloadedText("no_account", { candidates })).toBeUndefined();
    const candidates = [candidate(["capacity_block"], early)];
    expect(overloadedText("account_unusable", { candidates })).toBeUndefined();
  });
});

describe("a model that the person named", () => {
  const name = (id: string) => id.toUpperCase();
  const preview = (more: object = {}) =>
    ({
      next: { account_id: "a", client: "claude_code", model: sonnet },
      reason: "capacity_block",
      retry_at: early,
      choice: null,
      ...more,
    }) as unknown as LaunchPreview;
  const said = text.named("Claude Sonnet 5.5");
  const launch = strings.core.launchAccount;

  test("is told of before the press, with the account it starts on", () => {
    expect(overloadedLine(preview())).toBe(said);
    expect(launchLine(preview(), "new", undefined, name)).toBe(
      `${said} ${launch.newByPlan("A")}`,
    );
  });

  test("is not told of where the press starts nothing or meets no overload", () => {
    const choice = { account_id: "mine", client: "claude_code", applies: true };
    const blocked = preview({ choice: { ...choice, reason: "signed_out" } });
    expect(launchLine(blocked, "new", undefined, name)).toBe(
      launch.chosenBlocked("MINE", launch.reasons.signedOut),
    );
    expect(overloadedLine(preview({ next: null }))).toBeUndefined();
    expect(overloadedLine(preview({ reason: null }))).toBeUndefined();
    expect(launchLine(preview({ reason: null }), "new", undefined, name)).toBe(
      launch.newByPlan("A"),
    );
    const paused = preview({ reason: "project_paused" });
    expect(launchLine(paused, "new", undefined, name)).toBe(
      strings.core.paused.starts(launch.newByPlan("A")),
    );
  });
});

describe("a plan that gives no account because its models are overloaded", () => {
  const launch = strings.core.launchAccount;
  const name = (id: string) => id;
  const preview = (retry_at: string | null) =>
    ({
      next: null,
      reason: "capacity_block",
      retry_at,
      choice: null,
    }) as unknown as LaunchPreview;

  test("does not blame the accounts' room", () => {
    expect(planItem(preview(early), name)).toBe(launch.byPlanOverloaded);
    for (const until of [early, undefined]) {
      const said = launch.byPlanOverloadedLine(until);
      const shown = preview(until ?? null);
      expect(unnamedReason(shown)).toBe(said);
      expect(launchLine(shown, "new", undefined, name)).toBe(said);
    }
  });
});

describe("an agent that waits for its overloaded model", () => {
  type Skip = [reason: string, until?: string];
  const waiting = (state: string, ...skips: Skip[]) =>
    ({
      title: "Worker",
      state,
      waits: { id: "block", reason: "move_blocked", since: early },
      account_move_blocked: {
        skipped: skips.map(([reason, until], index) => ({
          account_id: `account-${String(index)}`,
          reason,
          ...(until ? { until } : {}),
        })),
      },
    }) as unknown as Common_Terminal;
  const role = strings.terminal.role;

  test("has the time of the next try and the short word", () => {
    const tab = waiting(
      "exited",
      ["model_overloaded", late],
      ["model_overloaded", early],
      ["reading_full"],
    );
    expect(moveBlockedText(tab)).toBe(role.moveOverloaded("Worker", early));
    expect(blockedByOverload(tab)).toBe(early);
    expect(waitWord(tab)).toBe("model_overloaded");
    expect(standingSkips(tab)).toHaveLength(3);
  });

  test("beside a hold names the one that ends first", () => {
    const model = waiting(
      "exited",
      ["account_held", late],
      ["model_overloaded", early],
    );
    expect(moveBlockedText(model)).toBe(role.moveOverloaded("Worker", early));
    expect(blockedByHold(model)).toBeUndefined();
    const hold = waiting(
      "exited",
      ["account_held", early],
      ["model_overloaded", late],
    );
    expect(moveBlockedText(hold)).toBe(role.moveHeld("Worker", early));
    expect(waitWord(hold)).toBe("account_held");
  });

  test("waits for the person when the time has passed and nothing was tried", () => {
    const stopped = waiting("exited", ["model_overloaded"], ["reading_full"]);
    expect(moveBlockedText(stopped)).toBe(role.moveStartAgain("Worker"));
    expect(waitWord(stopped)).toBe("hold_ended");
    expect(standingSkips(stopped).map(({ reason }) => reason)).toEqual([
      "reading_full",
    ]);
    // One that runs stands at its limit, as before.
    const limited = waiting("running", ["model_overloaded"]);
    expect(moveBlockedText(limited)).toBe(role.moveBlocked("Worker"));
    expect(waitWord(limited)).toBe("move_blocked");
  });
});

test("an account that only its model keeps out has the time of the next try", () => {
  const role = strings.terminal.role;
  expect(moveSkipText("model_overloaded", early)).toBe(
    role.moveSkippedOverloaded(early),
  );
  expect(moveSkipText("model_overloaded")).toBe(
    role.autoMoveSkipped.model_overloaded,
  );
});

// The words were read and agreed one by one, so each stands here whole.
test("the lines are the contract's own, with a time and without", () => {
  const time = /\d.*/.source;
  const line = (start: string, end: string) =>
    new RegExp(`^${start.replaceAll(".", "\\.")}${end}\\.$`);
  const russian = ru.core.overloaded;
  const refusedRu =
    "Агент не запущен: модель M сейчас перегружена у поставщика, другой подходящей нет.";
  expect(russian.noneFree("M")).toBe(refusedRu);
  expect(russian.noneFree("M", early)).toMatch(
    line(refusedRu, ` Попробуйте снова (в )?${time}`),
  );
  expect(russian.named("M")).toBe(
    "Модель M сейчас перегружена у поставщика: первый ответ может не прийти.",
  );
  const english = en.core.overloaded;
  const refusedEn =
    "The agent did not start: the provider's model M is overloaded right now, and no other suitable model is free.";
  expect(english.noneFree("M")).toBe(refusedEn);
  expect(english.noneFree("M", early)).toMatch(
    line(refusedEn, ` Try again (at )?${time}`),
  );
  expect(english.named("M")).toBe(
    "The provider's model M is overloaded right now: the first answer may not come.",
  );

  const skippedRu = "Модель на этом аккаунте сейчас перегружена у поставщика.";
  expect(ru.terminal.role.autoMoveSkipped.model_overloaded).toBe(skippedRu);
  expect(ru.terminal.role.moveSkippedOverloaded(early)).toMatch(
    line(skippedRu, ` adehq попробует снова (в )?${time}`),
  );
  const skippedEn =
    "The provider's model for this account is overloaded right now.";
  expect(en.terminal.role.autoMoveSkipped.model_overloaded).toBe(skippedEn);
  expect(en.terminal.role.moveSkippedOverloaded(early)).toMatch(
    line(skippedEn, ` adehq will try again (at )?${time}`),
  );

  const runningRu =
    "Агент не перезапущен и работает как раньше: модель M сейчас перегружена у поставщика, другой подходящей нет.";
  expect(russian.noneFreeRunning("M")).toBe(runningRu);
  const runningEn =
    "The agent was not restarted and goes on as before: the provider's model M is overloaded right now, and no other suitable model is free.";
  expect(english.noneFreeRunning("M")).toBe(runningEn);
  expect(ru.terminal.role.moveOverloaded("R", early)).toMatch(
    line(
      "R не может продолжить: модель сейчас перегружена у поставщика.",
      ` adehq попробует снова (в )?${time}`,
    ),
  );
  expect(en.terminal.role.moveOverloaded("R", early)).toMatch(
    line(
      "R cannot continue: the provider's model is overloaded right now.",
      ` adehq will try again (at )?${time}`,
    ),
  );
  expect(ru.terminal.role.moveStartAgain("R")).toBe(
    "R: запустите агента снова",
  );
  expect(en.terminal.role.moveStartAgain("R")).toBe("R: start the agent again");

  const itemRu = "По плану проекта: модель сейчас перегружена у поставщика";
  const itemEn =
    "By the project plan: the provider's model is overloaded right now";
  const eitherRu =
    "По плану сейчас тоже не запустить: модель перегружена у поставщика.";
  const eitherEn =
    "The plan cannot start it now either: the provider's model is overloaded.";
  const [launchRu, launchEn] = [ru.core.launchAccount, en.core.launchAccount];
  expect(launchRu.byPlanOverloaded).toBe(itemRu);
  expect(launchEn.byPlanOverloaded).toBe(itemEn);
  expect(launchRu.byPlanOverloadedLine()).toBe(`${itemRu}.`);
  expect(launchEn.byPlanOverloadedLine()).toBe(`${itemEn}.`);
  expect(launchRu.planOverloaded()).toBe(eitherRu);
  expect(launchEn.planOverloaded()).toBe(eitherEn);
  for (const [said, end] of [
    [launchRu.byPlanOverloadedLine(early), " Попробуйте снова (в )?"],
    [launchRu.planOverloaded(early), " Попробуйте снова (в )?"],
    [launchEn.byPlanOverloadedLine(early), " Try again (at )?"],
    [launchEn.planOverloaded(early), " Try again (at )?"],
  ] as const)
    expect(said).toMatch(new RegExp(`\\.${end}${time}\\.$`));
  expect(ru.shell.card.waits.model_overloaded).toBe("модель перегружена");
  expect(en.shell.card.waits.model_overloaded).toBe("model overloaded");

  const waits = "model_overloaded";
  expect(ru.control.recovery.waiting[waits]).toBe(
    "пока модель у поставщика освободится",
  );
  expect(en.control.recovery.waiting[waits]).toBe(
    "for the provider's model to have capacity",
  );
  expect(ru.control.recovery.waitingFor("пока роль освободится")).toBe(
    "Ждёт, пока роль освободится",
  );
  expect(ru.accounts.plan.overloaded).toBe(
    "Модель сейчас перегружена у поставщика",
  );
  expect(en.accounts.plan.overloaded).toBe(
    "The provider's model is overloaded right now",
  );
});
