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

test.each([
  [
    "en",
    "The letter is waiting: the agent is at its Codex limit. It resets at\u00a013:00.",
    "The letter is waiting: the agent is at its Codex limit. It resets Jan 2 at\u00a013:00.",
  ],
  [
    "ru",
    "Письмо ждёт: агент на лимите Codex, сброс в\u00a013:00.",
    "Письмо ждёт: агент на лимите Codex, сброс 2 янв. в\u00a013:00.",
  ],
] as const)("dates the sender's reset in %s", (language, sameDay, nextYear) => {
  const day = new Date(now);
  day.setHours(13, 0, 0, 0);
  const anotherDay = new Date(day.getFullYear() + 1, 0, 2, 13);
  const { sender } = catalogs[language].waiting.undatedLimit;

  expect(sender("Codex", day.toISOString())).toBe(sameDay);
  expect(sender("Codex", anotherDay.toISOString())).toBe(nextYear);
});
