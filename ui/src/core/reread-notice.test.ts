// ADE-570: which compactions a role's header tells of, and when they were.
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Common_ControlRole } from "../ipc/wire.generated";
import { catalogs, strings } from "../strings";
import { rereadNotice } from "./reread-notice";

const at = (day: number, hours: number, minutes: number) =>
  new Date(2026, 11, day, hours, minutes).toISOString();
const today = at(24, 14, 20);

beforeEach(() => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date(2026, 11, 24, 18, 0));
});
afterEach(() => vi.useRealTimers());

const role = (
  compaction: Common_ControlRole["compaction"],
  idle_compaction = true,
): Common_ControlRole => ({
  set: "lead",
  started_by: { kind: "owner" },
  keep: null,
  launch: null,
  idle_compaction,
  compaction,
});

test("files that did not come back, or came back in part, are told of", () => {
  const { rereadMissed, rereadPartial, compactionSettings } =
    strings.control.role;
  for (const reread of ["missed", "unavailable"] as const)
    expect(rereadNotice(role({ reread, observed_at: today }))).toBe(
      rereadMissed(today),
    );
  expect(rereadNotice(role({ reread: "partial", observed_at: today }))).toBe(
    rereadPartial(today, compactionSettings),
  );
});

test("nothing is told of whole files, of no compaction, or with rereading off", () => {
  expect(rereadNotice(undefined)).toBeUndefined();
  expect(rereadNotice(role(undefined))).toBeUndefined();
  expect(rereadNotice(role({ context_used_percent: 40 }))).toBeUndefined();
  expect(
    rereadNotice(role({ reread: "prepared", observed_at: today })),
  ).toBeUndefined();
  expect(
    rereadNotice(role({ reread: "missed", observed_at: today }, false)),
  ).toBeUndefined();
});

test("the line begins with the time, and with the day when it was not today", () => {
  const ru = catalogs.ru.control.role;
  const en = catalogs.en.control.role;
  expect(ru.rereadMissed(today)).toMatch(/^В 14:20 после сжатия контекста /);
  expect(en.rereadMissed(today)).toMatch(/^At 14:20, after its context was /);
  const before = at(23, 23, 50);
  expect(ru.rereadPartial(before, "")).toMatch(
    /^23 дек\., 23:50 после сжатия контекста /,
  );
  expect(en.rereadPartial(before, "")).toMatch(
    /^Dec 23, 23:50, after its context was /,
  );
});
