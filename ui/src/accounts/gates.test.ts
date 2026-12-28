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
  ownStartLine,
  roleGateLine,
  type RoleGate,
  type StopFacts,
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

// ADE-1075: a line that leaves the start to the person while the account
// refuses it, or while adehq starts the agent itself, sends them for nothing.
describe("a bound after which only the person starts the agent", () => {
  const after = Date.parse(reset);
  const kinds = [
    ["ceiling", "ceiling"],
    ["project_share", "share"],
    ["five_hour_share", "share"],
    ["overflow_maximum", "overflow"],
  ] as const;
  const facts = (change: Partial<StopFacts>): StopFacts => ({
    stop: shareStop,
    now,
    goesOn: false,
    room: undefined,
    lifted: undefined,
    gates: [],
    plan: [],
    known: true,
    full: false,
    signedOut: false,
    ...change,
  });
  const line = (change: Partial<StopFacts>) =>
    ownStartLine(facts(change))?.line;

  test.each(kinds)("%s: each state has its own line", (gate, words) => {
    const stop = { ...shareStop, gate, limit_percent: 80 };
    const undated = { ...stop, resets_at: null };
    const reached = {
      ceiling: text.ceilingReached,
      share: text.shareReached,
      overflow: text.overflowExceeded,
    }[words];
    expect(line({ stop })).toBe(
      `${reached(80, reset)}. ${text.startAfterReset}`,
    );
    expect(line({ stop: undated })).toBe(
      `${reached(80, null)}. ${text.raiseAndStart[words]}`,
    );
    expect(line({ stop: undated, now: after })).toBe(
      `${reached(80, null)}. ${text.raiseAndStart[words]}`,
    );
    expect(line({ stop, now: after })).toBe(text.boundTimePassed[words](80));
    for (const at of [now, after]) {
      expect(line({ stop, now: at, room: true })).toBe(
        text.boundHasRoom[words](80),
      );
      expect(line({ stop, now: at, lifted: true })).toBe(
        text.boundLifted[words](80),
      );
    }
  });

  test.each(kinds)("%s of nothing", (gate, words) => {
    const stop = { ...shareStop, gate, limit_percent: 0 };
    if (words === "overflow") {
      expect(line({ stop })).toBe(
        `${text.overflowExceeded(0, reset)}. ${text.startAfterReset}`,
      );
      expect(line({ stop, room: true })).toBe(text.boundHasRoom.overflow(0));
    } else {
      expect(line({ stop: { ...stop, resets_at: null } })).toBe(
        text.nothingStarts[words],
      );
    }
    expect(line({ stop, lifted: true })).toBe(text.boundLifted[words](0));
  });

  test("only a line that says to raise or remove the bound names it for its link", () => {
    const change = (stop: Common_AccountGateStop, over = {}) =>
      ownStartLine(facts({ stop, ...over }))?.change;
    for (const [gate, words] of kinds) {
      const stop = { ...shareStop, gate, limit_percent: 80 };
      expect(change({ ...stop, resets_at: null })).toBe(words);
      expect(change({ ...stop, limit_percent: 0, resets_at: null })).toBe(
        words,
      );
      expect(change(stop)).toBeUndefined();
      for (const over of [{ now: after }, { room: true }, { lifted: true }])
        expect(change(stop, over)).toBeUndefined();
    }
  });

  test("nothing where adehq starts the agent, or has not said yet", () => {
    for (const [gate] of kinds)
      for (const goesOn of [true, undefined])
        for (const at of [now, after])
          expect(
            ownStartLine(
              facts({ stop: { ...shareStop, gate }, now: at, goesOn }),
            ),
          ).toBeNull();
    expect(ownStartLine(facts({ stop: undefined }))).toBeNull();
  });

  test("a bound that holds the account now comes before the one that is over", () => {
    const later = "2026-12-10T19:00:00.000Z";
    const held = { state: "at", percent: 96, window: null } as const;
    const ceiling: RoleGate = {
      kind: "ceiling",
      limit: 95,
      gate: { ...held, resets_at: later },
    };
    const planned = {
      kind: "overflow_maximum",
      limit_percent: 70,
      gate: { ...held, resets_at: null },
      vendor_percent: null,
    } as const;
    for (const over of [{ lifted: true }, { room: true }, { now: after }]) {
      expect(line({ ...over, gates: [ceiling] })).toBe(
        `${text.ceilingReached(95, later)}. ${text.startAfterReset}`,
      );
      expect(line({ ...over, plan: [planned] })).toBe(
        `${text.overflowExceeded(70, null)}. ${text.raiseAndStart.overflow}`,
      );
      expect(line({ ...over, gates: [unknownCeiling] })).toBe(
        text.ceilingUnknown(90),
      );
      expect(line({ ...over, full: true })).toBeNull();
    }
    expect(line({ now: after, gates: [reachedShare] })).toBe(
      text.boundTimePassed.share(50),
    );
  });

  test.each(kinds)(
    "%s: no word of a start while nobody knows what holds the account now",
    (gate, words) => {
      const stop = { ...shareStop, gate, limit_percent: 80 };
      const only = { line: text.boundStopped[words](80), signIn: false };
      const unread = {
        kind: gate,
        limit_percent: 85,
        gate: {
          state: "unknown",
          percent: null,
          window: null,
          resets_at: null,
        },
        vendor_percent: null,
      } as const;
      for (const over of [{ lifted: true }, { room: true }, { now: after }]) {
        for (const signedOut of [false, true])
          expect(
            ownStartLine(facts({ stop, ...over, known: false, signedOut })),
          ).toEqual(only);
        expect(ownStartLine(facts({ stop, ...over, plan: [unread] }))).toEqual(
          only,
        );
      }
    },
  );

  test.each(kinds)(
    "%s: no word of a start after the reset while another bound may refuse it",
    (gate, words) => {
      const later = "2026-12-10T19:00:00.000Z";
      const stop = { ...shareStop, gate, limit_percent: 80, resets_at: later };
      const only = { line: text.boundStopped[words](80), signIn: false };
      const ceiling: RoleGate = {
        kind: "ceiling",
        limit: 90,
        gate: { state: "at", percent: 95, window: null, resets_at: later },
      };
      const planned = (state: "at" | "unknown", limit_percent: number) => ({
        kind: "five_hour_share" as const,
        limit_percent,
        gate: { state, percent: null, window: null, resets_at: null },
        vendor_percent: null,
      });
      // The stop itself still holds, or a ceiling of now does.
      for (const holds of [{}, { gates: [ceiling] }]) {
        for (const signedOut of [false, true])
          expect(
            ownStartLine(facts({ stop, ...holds, known: false, signedOut })),
          ).toEqual(only);
        const unknown = { stop, ...holds, plan: [planned("unknown", 40)] };
        expect(ownStartLine(facts(unknown))).toEqual(only);
        // A sign-out takes the numbers away: that is no bound.
        expect(line({ ...unknown, signedOut: true })).toBe(
          line({ stop, ...holds }),
        );
        expect(line({ stop, ...holds })).toContain(text.startAfterReset);
        expect(line({ stop, ...holds, plan: [planned("at", 0)] })).toBe(
          text.nothingStarts.share,
        );
      }
      expect(ownStartLine(facts({ stop, gates: [unknownCeiling] }))).toEqual(
        only,
      );
    },
  );

  test("a bound that no reset ends keeps its line while another is not known", () => {
    for (const [gate, words] of kinds) {
      const undated = {
        ...shareStop,
        gate,
        limit_percent: 80,
        resets_at: null,
      };
      const own = ownStartLine(facts({ stop: undated }));
      expect(own?.change).toBe(words);
      expect(ownStartLine(facts({ stop: undated, known: false }))).toEqual(own);
      if (words === "overflow") continue;
      const nothing = { ...undated, limit_percent: 0 };
      expect(ownStartLine(facts({ stop: nothing, known: false }))).toEqual({
        line: text.nothingStarts[words],
        signIn: false,
        change: words,
      });
    }
  });

  test("a bound that is lower now is named before the reset of the old one", () => {
    const later = "2026-12-10T19:00:00.000Z";
    const stop = {
      ...shareStop,
      gate: "ceiling",
      limit_percent: 90,
      resets_at: later,
    } as const;
    const ceiling = (limit: number, resets_at: string | null): RoleGate => ({
      kind: "ceiling",
      limit,
      gate: { state: "at", percent: 95, window: null, resets_at },
    });
    expect(line({ stop, gates: [ceiling(50, later)] })).toBe(
      `${text.ceilingReached(50, later)}. ${text.startAfterReset}`,
    );
    expect(ownStartLine(facts({ stop, gates: [ceiling(0, null)] }))).toEqual({
      line: text.nothingStarts.ceiling,
      signIn: false,
      change: "ceiling",
    });
    // Another bound of nothing holds after the reset too, and so does a later one.
    const share = (limit: number, resets_at: string | null) => ({
      kind: "five_hour_share" as const,
      limit_percent: limit,
      gate: { state: "at" as const, percent: 95, window: null, resets_at },
      vendor_percent: null,
    });
    expect(line({ stop, plan: [share(0, null)] })).toBe(
      text.nothingStarts.share,
    );
    const last = "2026-12-10T21:00:00.000Z";
    for (const gates of [[], [ceiling(90, later)]])
      expect(line({ stop, gates, plan: [share(40, last)] })).toBe(
        `${text.shareReached(40, last)}. ${text.startAfterReset}`,
      );
    expect(line({ stop, plan: [share(40, reset)] })).toBe(
      `${text.ceilingReached(90, later)}. ${text.startAfterReset}`,
    );
  });

  test("a signed-out account asks for the sign-in before the start", () => {
    const signIn = { line: text.signInAndStart, signIn: true };
    const vendor = { ...shareStop, gate: "vendor_limit" as const };
    for (const over of [
      { now: after },
      { lifted: true },
      { now: after, gates: [unknownCeiling] },
      { now: after, stop: vendor },
    ])
      expect(ownStartLine(facts({ ...over, signedOut: true }))).toEqual(signIn);
    // The bound still holds: the sign-in alone would not start the agent.
    expect(ownStartLine(facts({ signedOut: true }))).toEqual({
      line: `${text.shareReached(50, reset)}. ${text.startAfterReset}`,
      signIn: false,
    });
    expect(ownStartLine(facts({ stop: vendor, signedOut: true }))).toBeNull();
  });
});
