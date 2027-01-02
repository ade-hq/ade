// What the role header says about a ceiling or a project share (ADE-75 B8,
// accounts.md 4.4). A wrong line names a limit the core did not stop the role
// for, or keeps a stop on screen after its window reset.
import { flush } from "solid-js";
import { describe, expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { language, setLanguage, strings } from "../strings";
import type { Common_AccountGateStop } from "../ipc/wire.generated";
import {
  commandWaitLine,
  limitOverLine,
  nextGateReset,
  roleGateLine,
  type RoleGate,
} from "./gates";

const now = Date.parse("2026-12-10T10:00:00.000Z");
const reset = "2026-12-10T14:00:00.000Z";
const text = strings.accounts.gate;

const shareStop: Common_AccountGateStop = {
  gate: "project_share",
  limit_percent: 50,
  percent: 61,
  window: "five_hour",
  resets_at: reset,
};
const unknownCeiling: RoleGate = {
  kind: "ceiling",
  limit: 90,
  gate: { state: "unknown", percent: null, window: null, resets_at: null },
};
const reachedShare: RoleGate = {
  kind: "share",
  limit: 50,
  gate: { state: "at", percent: 61, window: "five_hour", resets_at: reset },
};

describe("the end of a limit after which only the person starts the agent", () => {
  const stop = { ...shareStop, gate: "vendor_limit" as const };
  const after = Date.parse(reset);

  test.each([
    [
      "ru",
      "Лимит сброшен. Запустите агента сами.",
      "Время сброса лимита прошло. Запустите агента сами.",
    ],
    [
      "en",
      "The limit has reset. Start the agent yourself.",
      "The limit's reset time has passed. Start the agent yourself.",
    ],
  ] as const)("%s says no more than is known", (locale, read, passed) => {
    const previous = language();
    setLanguage(locale);
    flush();
    try {
      expect(limitOverLine(stop, now, false, true)).toBe(read);
      expect(limitOverLine(stop, after, false, true)).toBe(read);
      expect(limitOverLine(stop, after, false, undefined)).toBe(passed);
    } finally {
      setLanguage(previous);
      flush();
    }
  });

  test("says nothing before the reset, of another stop, or where adehq still goes on", () => {
    expect(limitOverLine(stop, now, false, undefined)).toBeNull();
    const undated = { ...stop, resets_at: null };
    expect(limitOverLine(undated, after, false, undefined)).toBeNull();
    expect(limitOverLine(shareStop, after, false, true)).toBeNull();
    expect(limitOverLine(undefined, after, false, true)).toBeNull();
    for (const goesOn of [true, undefined])
      for (const room of [true, undefined])
        expect(limitOverLine(stop, after, goesOn, room)).toBeNull();
  });
});

describe("the role header's gate line", () => {
  test.each([
    [
      "ru",
      "adehq сам не продолжит: запустите агента после сброса.",
      "adehq сам не продолжит: запустите агента, когда лимит освободится.",
    ],
    [
      "en",
      "adehq will not go on by itself: start the agent after the reset.",
      "adehq will not go on by itself: start the agent when the limit is free.",
    ],
  ] as const)(
    "%s shows a manual start only when the core says it will not continue",
    (locale, afterReset, whenFree) => {
      const previous = language();
      setLanguage(locale);
      flush();
      try {
        const dated = { ...shareStop, gate: "vendor_limit" as const };
        const undated = { ...dated, resets_at: null };
        expect(roleGateLine(dated, [], now, false)).toBe(
          `${text.vendorLimitReached(reset)}. ${afterReset}`,
        );
        expect(roleGateLine(undated, [], now, false)).toBe(
          `${text.vendorLimitReached(null)}. ${whenFree}`,
        );
        expect(roleGateLine(dated, [], now, true)).toBe(
          text.vendorLimitReached(reset),
        );
        expect(roleGateLine(dated, [], now)).toBe(
          text.vendorLimitReached(reset),
        );
      } finally {
        setLanguage(previous);
        flush();
      }
    },
  );

  test.each([
    ["ru", "Лимит аккаунта «Основной» исчерпан, сброс в 15:40."],
    ["en", "Account “Основной” reached its limit. It resets at 15:40."],
  ] as const)(
    "%s names the source limit while the tab names a successor",
    (locale, wanted) => {
      const previous = language();
      setLanguage(locale);
      flush();
      try {
        const today = new Date();
        today.setHours(15, 40, 0, 0);
        const dated = {
          ...shareStop,
          gate: "vendor_limit" as const,
          resets_at: today.toISOString(),
        };
        const before = today.getTime() - 60_000;
        expect(roleGateLine(dated, [], before, true, "Основной")).toBe(wanted);
        expect(roleGateLine(dated, [], before, true)).toBe(
          text.vendorLimitReached(dated.resets_at),
        );
        expect(roleGateLine(shareStop, [], now, true, "Основной")).toBe(
          text.shareReached(50, reset),
        );
      } finally {
        setLanguage(previous);
        flush();
      }
    },
  );

  test.each([
    [
      "ru",
      "Лимит почти исчерпан: 98\u00a0%, сброс в 14:00",
      "adehq сам не продолжит: запустите агента после сброса.",
      "adehq сам не продолжит: запустите агента, когда лимит освободится.",
    ],
    [
      "en",
      "Limit almost used up: 98%, resets at 14:00",
      "adehq will not go on by itself: start the agent after the reset.",
      "adehq will not go on by itself: start the agent when the limit is free.",
    ],
  ] as const)(
    "%s says of a stop at the start bound how much is used and when it resets",
    (locale, wanted, afterReset, whenFree) => {
      const previous = language();
      setLanguage(locale);
      flush();
      try {
        const today = new Date();
        today.setHours(14, 0, 0, 0);
        const before = today.getTime() - 60_000;
        const stop: Common_AccountGateStop = {
          gate: "start_bound",
          limit_percent: 98,
          percent: 98,
          window: "five_hour",
          resets_at: today.toISOString(),
        };
        // adehq moves the agent or starts it again by itself: nothing to do for the person.
        expect(roleGateLine(stop, [], before, true)).toBe(wanted);
        expect(roleGateLine(stop, [], before)).toBe(wanted);
        // The account's own name does not replace the figure.
        expect(roleGateLine(stop, [], before, true, "Основной")).toBe(wanted);
        expect(roleGateLine(stop, [], before, false)).toBe(
          `${wanted}. ${afterReset}`,
        );
        const undated = { ...stop, percent: null, resets_at: null };
        expect(roleGateLine(undated, [], before, false)).toBe(
          `${text.startBoundReached(98, null)}. ${whenFree}`,
        );
      } finally {
        setLanguage(previous);
        flush();
      }
    },
  );

  test("shows the stop the core recorded over an unknown ceiling", () => {
    expect(roleGateLine(shareStop, [unknownCeiling], now)).toBe(
      text.shareReached(50, reset),
    );
  });

  test("names the reached gate the core stops for, not the unknown one before it", () => {
    expect(roleGateLine(undefined, [unknownCeiling, reachedShare], now)).toBe(
      text.shareReached(50, reset),
    );
    expect(roleGateLine(undefined, [unknownCeiling], now)).toBe(
      text.ceilingUnknown(90),
    );
  });

  test("lifts the recorded stop and a reached gate at their reset time", () => {
    const after = Date.parse(reset);
    expect(nextGateReset(shareStop, [reachedShare], now)).toBe(after);
    expect(roleGateLine(shareStop, [reachedShare], after)).toBeNull();
    expect(nextGateReset(shareStop, [reachedShare], after)).toBeNull();
    expect(roleGateLine(shareStop, [unknownCeiling], after)).toBe(
      text.ceilingUnknown(90),
    );
  });

  test("adds until when the stop waits for the agent's own command", () => {
    const today = new Date();
    today.setHours(15, 40, 0, 0);
    const until = today.toISOString();
    expect(ru.accounts.gate.waitsForCommand(until)).toBe(
      "Агент ждёт свою фоновую команду, adehq остановит его не позже 15:40.",
    );
    expect(en.accounts.gate.waitsForCommand(until)).toBe(
      "The agent is waiting for its background command; adehq will stop it by 15:40.",
    );

    const reason = text.ceilingReached(90, reset);
    const waits = text.waitsForCommand(until);
    const due = today.getTime();
    expect(commandWaitLine(reason, until, due - 1)).toBe(`${reason}. ${waits}`);
    expect(commandWaitLine(null, until, due - 1)).toBe(waits);
    expect(commandWaitLine(reason, until, due)).toBe(reason);
    expect(commandWaitLine(reason, undefined, due - 1)).toBe(reason);
  });
});
