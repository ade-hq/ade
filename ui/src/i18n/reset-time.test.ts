// ADE-549: «в» and "at" stand before a time of today and never before a date,
// in every sentence that names a reset.
import { afterAll, beforeAll, expect, test, vi } from "vitest";
import { catalogs, languages } from "../strings";

const now = Date.parse("2026-12-24T09:30:00.000Z");
const today = "2026-12-24T12:00:00.000Z";
const later = "2026-12-26T12:00:00.000Z";

beforeAll(() => {
  vi.useFakeTimers({ toFake: ["Date"], now });
});
afterAll(() => {
  vi.useRealTimers();
});

for (const language of languages)
  test(`each sentence with a reset, ${language}`, () => {
    const { accounts, team, terminal } = catalogs[language];
    const { gate } = accounts;
    const sentences: ((iso: string) => string)[] = [
      (iso) => gate.ceilingReached(90, iso),
      (iso) => gate.shareReached(50, iso),
      (iso) => gate.overflowExceeded(80, iso),
      (iso) => gate.vendorLimitReached(iso),
      (iso) => terminal.role.limitLine("A", iso),
      // These get the moment ready.
      (iso) => team.stop.resetsAt("A", team.at(iso)),
      (iso) => team.limitUntil(team.at(iso)),
      (iso) => team.agent.hint.limit("A", team.at(iso)),
      (iso) => team.confirm.account.exhausted(team.at(iso)),
      (iso) => team.roleForm.spent(team.at(iso)),
      (iso) => team.roleForm.reset(team.at(iso)),
      (iso) => team.roleForm.noRoom("A", team.at(iso)),
    ];
    const [word, time, date] =
      language === "ru"
        ? ["сброса? ", "в \\d{2}:\\d{2}", "26\\sдек\\., \\d{2}:\\d{2}"]
        : ["resets ", "at \\d{2}:\\d{2}", "Dec\\s26, \\d{2}:\\d{2}"];
    for (const say of sentences) {
      expect(say(today)).toMatch(new RegExp(word + time));
      expect(say(later)).toMatch(new RegExp(word + date));
    }
  });

// ADE-1004: people come back to a held agent the next morning, so its mark names the day.
test("the mark of a held agent names the day of the stop unless it is today", () => {
  const yesterday = "2026-12-23T12:00:00.000Z";
  const { ru, en } = catalogs;
  expect(ru.terminal.role.stoppedAt(today)).toMatch(
    /^Остановлен в \d{2}:\d{2}$/,
  );
  expect(ru.terminal.role.stoppedAt(yesterday)).toMatch(
    /^Остановлен 23\sдек\., \d{2}:\d{2}$/,
  );
  expect(en.terminal.role.stoppedAt(today)).toMatch(/^Stopped at \d{2}:\d{2}$/);
  expect(en.terminal.role.stoppedAt(yesterday)).toMatch(
    /^Stopped Dec\s23, \d{2}:\d{2}$/,
  );
});
