import { createMemo, createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import { strings } from "../strings";
import { ReadTime } from "./ReadTime";
import type { LimitsAccount } from "./usage-source";

test("the next reading brings its own time, not only its percent", () => {
  const reading = (
    read_at: string,
    used_percent: number,
  ): Pick<LimitsAccount, "reading"> => ({
    reading: {
      state: "fresh",
      source: "claude_usage_control",
      read_at,
      completeness: "complete",
      headline: "seven_day",
      windows: [
        {
          name: "seven_day",
          class: "week",
          used_percent,
          reached: false,
          resets_at: null,
          window_minutes: 10_080,
          state: "current",
          ends_at: null,
          ends_by: "none",
        },
      ],
    },
  });
  const [first, second] = [
    "2026-12-12T05:00:00.000Z",
    "2026-12-15T09:41:00.000Z",
  ] as const;
  const [account, setAccount] = createSignal(reading(first, 12));
  const { said, dispose } = createRoot((dispose) => {
    // Made once and read again, as the cell reads it. `children()` would make
    // it anew for each reading and hide a time that stays old.
    const time: unknown = ReadTime({
      get account() {
        return account();
      },
    });
    return {
      said: createMemo((): unknown =>
        typeof time === "function" ? time() : time,
      ),
      dispose,
    };
  });
  flush();
  expect(said()).toBe(strings.usage.moment(first));
  setAccount(reading(second, 31));
  flush();
  expect(said()).toBe(strings.usage.moment(second));
  dispose();
});
