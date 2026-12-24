// ADE-522: the words of docs/contracts/tasks.md 9.2 for each stop.
import { flush } from "solid-js";
import { afterAll, expect, test } from "vitest";
import { catalogs, languages, setLanguage, strings } from "../strings";
import {
  stopLine,
  stopTone,
  stopWords,
  stoppedOf,
  type HolderStop,
} from "./stop";
import type { Task } from "./team-source";

const now = Date.parse("2026-12-24T09:30:00.000Z");
const until = "2026-12-24T12:00:00.000Z";

const stop = (
  reason: HolderStop["reason"],
  more: Partial<HolderStop> = {},
): HolderStop => ({ reason, evidence: "adapter_state", ...more });

/** A reason of a core that is newer than this window. */
const newer = { reason: "moved_to_the_moon", evidence: "a_new_kind" };

type Case = [HolderStop | null, { ru: string; en: string }, review?: boolean];
const cases = (time: string): Case[] => [
  [
    stop("turn_ended", { evidence: "turn_report" }),
    {
      ru: "ход закончен, задача не сдана",
      en: "turn ended, the task is not handed in",
    },
  ],
  [
    stop("turn_ended", { evidence: "quiet", since: "2026-12-24T09:17:20Z" }),
    {
      ru: "не подаёт признаков работы уже 12 мин",
      en: "no sign of work for 12 min",
    },
  ],
  [
    // A record from before `since`: its own time is the latest it can be.
    stop("turn_ended", { evidence: "quiet", at: "2026-12-24T09:29:40Z" }),
    {
      ru: "не подаёт признаков работы уже 1 мин",
      en: "no sign of work for 1 min",
    },
  ],
  [
    stop("exited"),
    {
      ru: "агент завершился, задача не сдана",
      en: "the agent has exited, the task is not handed in",
    },
  ],
  [
    stop("exited", { goes_on: true }),
    {
      ru: "агент завершился, adehq запустит его снова",
      en: "the agent has exited, adehq will start it again",
    },
  ],
  [
    stop("needs_answer"),
    { ru: "ждёт вашего ответа", en: "waits for your answer" },
  ],
  [
    stop("needs_approval"),
    { ru: "ждёт вашего разрешения", en: "waits for your permission" },
  ],
  [
    stop("at_limit", { until }),
    { ru: `лимит исчерпан до ${time}`, en: `limit used up until ${time}` },
  ],
  [
    stop("at_limit", { until, goes_on: true }),
    {
      ru: `лимит исчерпан, продолжит сам после ${time}`,
      en: `limit used up, goes on by itself after ${time}`,
    },
  ],
  [stop("at_limit"), { ru: "лимит исчерпан", en: "limit used up" }],
  [
    stop("at_limit", { goes_on: true }),
    { ru: "лимит исчерпан", en: "limit used up" },
  ],
  [
    stop("limit_reset"),
    {
      ru: "лимит сброшен, но агент не продолжил",
      en: "the limit has reset, but the agent did not go on",
    },
  ],
  [
    stop("no_account"),
    {
      ru: "лимит исчерпан, другого аккаунта нет",
      en: "limit used up, no other account",
    },
  ],
  [
    stop("no_account", { until }),
    {
      ru: `нет свободного аккаунта до ${time}`,
      en: `no free account until ${time}`,
    },
  ],
  [
    stop("resumed_idle"),
    {
      ru: "сессия возобновлена, но агент не продолжил",
      en: "session resumed, but the agent did not go on",
    },
  ],
  [
    stop("start_unconfirmed"),
    { ru: "запуск не подтверждён", en: "start not confirmed" },
  ],
  [
    stop("signed_out"),
    {
      ru: "нужно снова войти в аккаунт",
      en: "the account needs a new sign-in",
    },
  ],
  [
    stop("turn_failed"),
    {
      ru: "ответ прервался из-за ошибки",
      en: "the answer broke off with an error",
    },
  ],
  [
    stop("refused"),
    {
      ru: "модель отказалась отвечать из-за содержания запроса",
      en: "the model refused to answer because of the request's content",
    },
  ],
  [
    stop("refused"),
    {
      ru: "ревью не закончено: модель отказалась отвечать из-за содержания",
      en: "review not finished: the model refused to answer because of the content",
    },
    true,
  ],
  [
    newer as unknown as HolderStop,
    { ru: "агент остановился", en: "agent stopped working" },
  ],
  [null, { ru: "агент остановился", en: "agent stopped working" }],
];

afterAll(() => setLanguage("en"));

for (const language of languages)
  test(`each stop has its own words, ${language}`, () => {
    setLanguage(language);
    flush();
    const time = catalogs[language].team.at(until);
    for (const [why, words, review] of cases(time))
      expect(stopWords(why, now, review), JSON.stringify(why)).toBe(
        words[language],
      );
  });

test("who decides about a refused request is named only when it is a role", () => {
  expect(catalogs.ru.team.stop.refusedNote("Лид")).toBe(
    "adehq не повторяет такой запрос. Что делать дальше, решает Лид.",
  );
  expect(catalogs.en.team.stop.refusedNote("Lead")).toBe(
    "adehq does not repeat such a request. Lead decides what to do next.",
  );
  expect(catalogs.ru.team.stop.refusedNote(null)).toBe(
    "adehq не повторяет такой запрос.",
  );
  expect(catalogs.en.team.stop.refusedNote(null)).toBe(
    "adehq does not repeat such a request.",
  );
});

test("a line carries the time of the stop, and a silent agent its minutes", () => {
  setLanguage("en");
  flush();
  const line = (why: HolderStop | null) => stopLine({ at: "09:20", why }, now);
  expect(line(stop("signed_out"))).toBe(
    `${strings.team.stop.signedOut} · 09:20`,
  );
  expect(line(null)).toBe("agent stopped working · 09:20");
  expect(
    line(
      stop("turn_ended", { evidence: "quiet", since: "2026-12-24T09:15:00Z" }),
    ),
  ).toBe("no sign of work for 15 min");
});

test("a stop without a known reason is still a stop", () => {
  const task = (more: Partial<Task>) => more as Task;
  expect(stoppedOf(task({ holderEnded: null }))).toBeNull();
  expect(stoppedOf(task({ holderEnded: "09:20" }))).toEqual({
    at: "09:20",
    why: null,
  });
});

test("only a stop that somebody must act on is red (ADE-615)", () => {
  const amber = cases("12:00").filter(([why]) => stopTone(why) === "warn");
  expect(amber.map(([, words]) => words.ru)).toEqual([
    "не подаёт признаков работы уже 12 мин",
    "не подаёт признаков работы уже 1 мин",
    "агент завершился, adehq запустит его снова",
    "лимит исчерпан, продолжит сам после 12:00",
    // It goes on by itself, the core only does not know when.
    "лимит исчерпан",
  ]);
  // A hold's end alone starts nobody: red until the core says it goes on.
  expect(stopTone(stop("no_account", { until }))).toBe("danger");
  expect(stopTone(stop("no_account", { until, goes_on: true }))).toBe("warn");
  expect(stopTone(null)).toBe("danger");
});
