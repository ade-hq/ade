// A start that only slowing down near a limit keeps from its accounts (ADE-519;
// docs/contracts/usage.md 2.8). A wrong line sends the person to look for a missing account, or
// names a hold that is not what kept the agent from its account.
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { CoreError } from "../ipc/client";
import { catalogs, strings } from "../strings";
import { describeError, reasonText } from "./errors";
import { heldText, overloadedText, slowedText } from "./holds";
import {
  launchLine,
  planItem,
  unnamedReason,
  type LaunchPreview,
} from "./launch-account";

// A line has the bare time today and the day with it on another day, both by the local clock.
const local = (day: number, hour: number, minute: number) =>
  new Date(2026, 11, day, hour, minute);
const early = local(24, 12, 25).toISOString();
const late = local(25, 0, 15).toISOString();
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"], now: local(24, 12, 0) });
});
afterEach(() => {
  vi.useRealTimers();
});

const text = strings.core.slowed;
const launch = strings.core.launchAccount;
const { ru, en } = catalogs;

const slowed_from = {
  account_id: "day",
  reason: "no_room",
  window: "five_hour",
  used_percent: 98,
  until: early,
};
const candidate = (reason: string, until?: string) => ({
  account_id: "any",
  client: "claude_code",
  model: "claude-sonnet-5-5",
  reasons: [reason],
  ...(until ? { until } : {}),
});

describe("a refused start", () => {
  const details = {
    slowed_from,
    retry_at: early,
    candidates: [candidate("no_room"), candidate("no_room")],
  };

  test("names the limit near its end and when a start is possible", () => {
    expect(slowedText("no_account", details)).toBe(text.noneFree(early));
    const refused = new CoreError({
      code: "no_account",
      message: "",
      retryable: false,
      admitted: false,
      details,
    });
    expect(describeError(refused, true).text).toBe(text.noneFree(early));
    // A restart stopped nothing, and the line says so.
    expect(slowedText("no_account", details, true)).toBe(
      text.noneFreeRunning(early),
    );
  });

  test("has the words of the contract, with a bare time, a day and no time", () => {
    expect(ru.core.slowed.noneFree(early)).toBe(
      "Агент не запущен: лимит подходящего аккаунта на исходе. Запустить можно будет после 12:25.",
    );
    expect(ru.core.slowed.noneFreeRunning(late)).toBe(
      "Агент не перезапущен и работает как раньше: лимит подходящего аккаунта на исходе. Запустить можно будет после 25 дек., 00:15.",
    );
    expect(ru.core.slowed.noneFree()).toBe(
      "Агент не запущен: лимит подходящего аккаунта на исходе.",
    );
    expect(en.core.slowed.noneFree(early)).toBe(
      "The agent did not start: the suitable account is close to its limit. You can start it after 12:25.",
    );
    expect(en.core.slowed.noneFreeRunning(late)).toBe(
      "The agent was not restarted and goes on as before: the suitable account is close to its limit. You can start it after Dec 25, 00:15.",
    );
  });

  test("comes before a hold, an overloaded model and a chosen client", () => {
    for (const [reason, said] of [
      ["account_held", heldText],
      ["capacity_block", overloadedText],
    ] as const) {
      const both = {
        ...details,
        client: "claude_code",
        candidates: [candidate("no_room"), candidate(reason, early)],
      };
      expect(said("no_account", both)).toBeUndefined();
      expect(reasonText("no_account", both)).toBe(text.noneFree(early));
      // Without a slowdown the hold and the overload speak as before.
      const alone = { ...both, slowed_from: undefined };
      expect(said("no_account", alone)).toBeDefined();
      expect(reasonText("no_account", alone)).toBe(said("no_account", alone));
    }
    const picked = { ...details, client: "claude_code" };
    expect(reasonText("no_account", picked)).toBe(text.noneFree(early));
  });

  test("leaves every other refusal to its own words", () => {
    expect(
      slowedText("no_account", { ...details, slowed_from: undefined }),
    ).toBeUndefined();
    expect(slowedText("account_unusable", details)).toBeUndefined();
  });
});

describe("a form before the press", () => {
  const without = (over: Partial<LaunchPreview> = {}) =>
    ({
      active: null,
      outcome: null,
      next: null,
      reason: "no_room",
      retry_at: early,
      slowed_from,
      ...over,
    }) as LaunchPreview;
  const name = (id: string) => id.toUpperCase();

  test("names the limit near its end on the line, and the item stays short", () => {
    expect(planItem(without(), name)).toBe(launch.byPlanNone);
    const line = launch.byPlanSlowed(early);
    expect(unnamedReason(without())).toBe(line);
    expect(launchLine(without(), "new", undefined, name)).toBe(line);
    // The person picked a client: its account is near the limit too.
    expect(unnamedReason(without(), "codex")).toBe(line);
    expect(ru.core.launchAccount.byPlanSlowed(early)).toBe(
      "По плану проекта: лимит подходящего аккаунта на исходе. Запустить можно будет после 12:25.",
    );
    expect(en.core.launchAccount.byPlanSlowed(early)).toBe(
      "By the project plan: the suitable account is close to its limit. You can start it after 12:25.",
    );
  });

  test("comes before an overloaded model, and after a pause of the project", () => {
    const both = without({ reason: "capacity_block" });
    expect(unnamedReason(both)).toBe(launch.byPlanSlowed(early));
    const paused = { reason: "project_paused" };
    expect(unnamedReason(without(paused))).toBe(
      unnamedReason(without({ ...paused, slowed_from: undefined })),
    );
  });
});
