// ADE-522: the words of docs/contracts/tasks.md 9.2 for each stop.
import { flush } from "solid-js";
import { afterAll, beforeAll, expect, test, vi } from "vitest";
import { catalogs, languages, setLanguage, strings } from "../strings";
import {
  holderMark,
  stopLine,
  stopTone,
  stopWords,
  stoppedOf,
  warningWords,
  type HolderStop,
  type HolderWarning,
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
      ru: `лимит исчерпан до ${time}`,
      en: `limit used up until ${time}`,
    },
  ],
  [
    stop("at_limit", { until, wait_over: true }),
    {
      ru: `ожидался сброс лимита (${time}), агент не продолжил`,
      en: `the limit was due to reset (${time}), the agent did not go on`,
    },
  ],
  [
    stop("at_limit", { until, goes_on: true, wait_over: true }),
    {
      ru: `ожидался сброс лимита (${time}), агент не продолжил`,
      en: `the limit was due to reset (${time}), the agent did not go on`,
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

// A time of today has other words than a date, so the day of the run is fixed.
beforeAll(() => {
  vi.useFakeTimers({ toFake: ["Date"], now });
});
afterAll(() => {
  vi.useRealTimers();
  setLanguage("en");
});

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
    // Until the reset nobody has to act, whoever goes on after it.
    "лимит исчерпан до 12:00",
    "лимит исчерпан до 12:00",
    // adehq goes on with it, the core only does not know when.
    "лимит исчерпан",
  ]);
  // A hold's end alone starts nobody: red until the core says it goes on.
  expect(stopTone(stop("no_account", { until }))).toBe("danger");
  expect(stopTone(stop("no_account", { until, goes_on: true }))).toBe("warn");
  expect(stopTone(null)).toBe("danger");
});

/** The stops that adehq makes itself, and what follows `no_account` (ADE-603, ADE-617). */
const ownStops = (time: string): [HolderStop, { ru: string; en: string }][] => [
  [
    stop("gate_stop", { gate: "ceiling" }),
    { ru: "достигнут потолок подписки", en: "subscription ceiling reached" },
  ],
  [
    stop("gate_stop", { gate: "ceiling", until }),
    {
      ru: `достигнут потолок подписки, сброс в ${time}`,
      en: `subscription ceiling reached, resets at ${time}`,
    },
  ],
  [
    stop("gate_stop", { gate: "five_hour_share", until, goes_on: true }),
    {
      ru: `проект исчерпал свой предел на аккаунте, продолжит сам после ${time}`,
      en: `the project used up its limit on the account, goes on by itself after ${time}`,
    },
  ],
  [
    stop("gate_stop", { gate: "project_share", goes_on: true }),
    {
      ru: "проект исчерпал свой предел на аккаунте, продолжит сам после сброса",
      en: "the project used up its limit on the account, goes on by itself after the reset",
    },
  ],
  [
    stop("gate_stop", { gate: "overflow_maximum", until }),
    {
      ru: `превышен порог резервного аккаунта, сброс в ${time}`,
      en: `overflow account over its maximum, resets at ${time}`,
    },
  ],
  [
    stop("gate_stop", { gate: "moon_phase" as never }),
    { ru: "агент остановился", en: "agent stopped working" },
  ],
  [stop("gate_stop"), { ru: "агент остановился", en: "agent stopped working" }],
  [
    stop("account_removed"),
    {
      ru: "аккаунт убран из плана проекта",
      en: "its account was taken out of the project's plan",
    },
  ],
  [
    stop("no_account", { until, goes_on: true }),
    {
      ru: `нет свободного аккаунта, adehq попробует снова после ${time}`,
      en: `no free account, adehq will try again after ${time}`,
    },
  ],
  [
    stop("no_account", { goes_on: true }),
    {
      ru: "нет свободного аккаунта, adehq попробует снова",
      en: "no free account, adehq will try again",
    },
  ],
  [
    stop("no_account", { wait_over: true }),
    {
      ru: "пауза закончилась, запустите агента снова",
      en: "the wait is over, start the agent again",
    },
  ],
];

for (const language of languages)
  test(`a stop that adehq made says why and what follows, ${language}`, () => {
    setLanguage(language);
    flush();
    const time = catalogs[language].team.at(until);
    for (const [why, words] of ownStops(time)) {
      expect(stopWords(why, now), JSON.stringify(why)).toBe(words[language]);
      expect(stopTone(why), JSON.stringify(why)).toBe(
        why.goes_on ? "warn" : "danger",
      );
    }
  });

/** Where the person stopped the agent themselves (ADE-754). */
const byPerson: [HolderStop, { ru: string; en: string }][] = [
  [
    stop("stopped_by_person", { evidence: "process_exit" }),
    { ru: "остановлен вами", en: "stopped by you" },
  ],
  [
    stop("stopped_by_person", { evidence: "process_exit", at_limit: true }),
    {
      ru: "остановлен вами, лимит был исчерпан",
      en: "stopped by you, the limit was used up",
    },
  ],
];

for (const language of languages)
  test(`the person's own stop says so and asks nothing of them, ${language}`, () => {
    setLanguage(language);
    flush();
    for (const [why, words] of byPerson) {
      expect(stopWords(why, now), JSON.stringify(why)).toBe(words[language]);
      expect(stopTone(why), JSON.stringify(why)).toBe("warn");
    }
  });

/** What looks wrong about a holder that runs (ADE-524). */
const warning = (
  kind: HolderWarning["kind"],
  more: Partial<HolderWarning> = {},
): HolderWarning => ({
  kind,
  since: "2026-12-24T08:55:30Z",
  at: "2026-12-24T09:25:30Z",
  ...more,
});
const warnings: [HolderWarning, { ru: string; en: string }][] = [
  [
    warning("silent"),
    {
      ru: "не подаёт признаков работы уже 34 мин",
      en: "no sign of work for 34 min",
    },
  ],
  [
    // A long command is called a command, and its own time counts.
    warning("silent", { command_since: "2026-12-24T08:37:10Z" }),
    {
      ru: "одна команда идёт уже 52 мин",
      en: "one command has been running for 52 min",
    },
  ],
  [
    warning("repeating", { count: 20 }),
    {
      ru: "повторяет одно и то же действие",
      en: "keeps repeating the same action",
    },
  ],
  [
    warning("refusals", { count: 3 }),
    {
      ru: "снова просит то, что ему не разрешено",
      en: "keeps asking for what it is not allowed to do",
    },
  ],
];

for (const language of languages)
  test(`each warning has its own words and nobody has to act yet, ${language}`, () => {
    setLanguage(language);
    flush();
    for (const [why, words] of warnings) {
      expect(warningWords(why, now), JSON.stringify(why)).toBe(words[language]);
      expect(holderMark(null, why, now)).toEqual({
        words: words[language],
        tone: "warn",
      });
    }
  });

test("a stop hides the warning, and an unknown warning shows nothing", () => {
  setLanguage("en");
  flush();
  const stopped = { at: "09:20", why: stop("signed_out") };
  expect(holderMark(stopped, warning("refusals"), now)).toEqual({
    words: `${strings.team.stop.signedOut} · 09:20`,
    tone: "danger",
  });
  const newer = { ...warning("silent"), kind: "sings" };
  expect(holderMark(null, newer as unknown as HolderWarning, now)).toBeNull();
  expect(holderMark(null, null, now)).toBeNull();
});

test("a reset on another day is named by its date alone (ADE-549)", () => {
  const other = "2026-12-26T12:00:00.000Z";
  const words = {
    ru: "достигнут потолок подписки, сброс ",
    en: "subscription ceiling reached, resets ",
  } as const;
  for (const language of languages) {
    setLanguage(language);
    flush();
    const day = strings.team.at(other);
    expect(day).toContain("26");
    expect(
      stopWords(stop("gate_stop", { gate: "ceiling", until: other }), now),
    ).toBe(words[language] + day);
  }
});

test("behind words with a time the line says what the second one is (ADE-549)", () => {
  const since = {
    ru: ["лимит исчерпан до ", ", стоит с 09:20"],
    en: ["limit used up until ", ", stopped since 09:20"],
  } as const;
  for (const language of languages) {
    setLanguage(language);
    flush();
    const line = (more: Partial<HolderStop>) =>
      stopLine({ at: "09:20", why: stop("at_limit", more) }, now);
    const [before, after] = since[language];
    expect(line({ until })).toBe(`${before}${strings.team.at(until)}${after}`);
    expect(line({})).toBe(`${strings.team.stop.limit} · 09:20`);
    // The core knows the reset, but these words do not name it.
    expect(
      stopLine({ at: "09:20", why: stop("limit_reset", { until }) }, now),
    ).toBe(`${strings.team.stop.limitReset} · 09:20`);
  }
});

test("a day keeps its number beside its month (ADE-549)", () => {
  const other = "2020-12-24T12:00:00.000Z";
  expect(catalogs.ru.team.at(other)).toMatch(/^24\u00a0дек\., \d{2}:\d{2}$/);
  expect(catalogs.en.team.at(other)).toMatch(/^Dec\u00a024, \d{2}:\d{2}$/);
});
