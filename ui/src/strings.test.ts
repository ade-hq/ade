// Counts and times go through Intl in the strings module (ADE-11 base, lead
// decision 42): Russian plural forms and the local calendar and clock.
import { describe, expect, test } from "vitest";
import { catalogs, systemLanguage } from "./strings";

const strings = catalogs.ru;

const at = (days: number, hours: number, minutes: number) => {
  const date = new Date(2026, 11, 8, 12, 0);
  date.setDate(date.getDate() - days);
  date.setHours(hours, minutes, 0, 0);
  return date.toISOString();
};
const now = new Date(2026, 11, 8, 12, 0);

test("live RAM and disk capacities use localized binary GiB", () => {
  const bytesPerGiB = 1_073_741_824;
  expect(
    catalogs.en.overview.load.capacityValue(
      1.5 * bytesPerGiB,
      16 * bytesPerGiB,
    ),
  ).toBe("1.5 / 16 GiB");
  expect(
    strings.overview.load.capacityValue(7.5 * bytesPerGiB, 8 * bytesPerGiB),
  ).toBe("7,5 / 8 ГиБ");
});

test("a run's start reads as a day and a local time", () => {
  expect(strings.overview.when(at(0, 14, 20), now)).toBe("Сегодня, 14:20");
  expect(strings.overview.when(at(1, 11, 5), now)).toBe("Вчера, 11:05");
  expect(strings.overview.when(at(3, 7, 3), now)).toBe("3 дня назад, 07:03");
  expect(strings.overview.when(at(5, 7, 3), now)).toBe("5 дней назад, 07:03");
});

test("«ago» follows the plural forms", () => {
  expect(strings.overview.ago(0)).toBe("только что");
  expect(strings.overview.ago(5)).toMatch(/^5 мин\.? назад$/);
  expect(strings.overview.ago(3 * 24 * 60)).toBe("3 дня назад");
  expect(strings.overview.ago(21 * 24 * 60)).toBe("21 день назад");
});

test("counts take the noun's plural form", () => {
  expect(strings.overview.spend.tokens(1)).toBe("1 токен");
  expect(strings.overview.spend.tokens(3)).toBe("3 токена");
  expect(strings.overview.spend.tokens(5)).toBe("5 токенов");
  expect(strings.overview.ci.moreLive(1)).toBe("ещё 1 идёт");
  expect(strings.overview.ci.moreLive(7)).toBe("ещё 7 идут");
  expect(strings.projects.runningTerminals(21)).toBe("21 терминал работает");
});

test("unread mail takes the form of its number", () => {
  const ru = strings.terminal.role;
  expect([1, 2, 5, 21].map(ru.unreadMailCount)).toEqual([
    "1 непрочитанное",
    "2 непрочитанных",
    "5 непрочитанных",
    "21 непрочитанное",
  ]);
  expect([1, 2, 5, 21].map(ru.unreadMailLabel)).toEqual([
    "1 непрочитанное сообщение",
    "2 непрочитанных сообщения",
    "5 непрочитанных сообщений",
    "21 непрочитанное сообщение",
  ]);
  const en = catalogs.en.terminal.role;
  expect([1, 2].map(en.unreadMailCount)).toEqual(["1 unread", "2 unread"]);
  expect([1, 2].map(en.unreadMailLabel)).toEqual([
    "1 unread message",
    "2 unread messages",
  ]);
});

test("Russian and English have the same catalog keys and leaf types", () => {
  const keys = (value: object, path = ""): string[] =>
    Object.entries(value).flatMap(([key, entry]: [string, unknown]) =>
      typeof entry === "object" && entry !== null
        ? keys(entry, `${path}${key}.`)
        : [`${path}${key}: ${typeof entry}`],
    );

  expect(keys(catalogs.en).sort()).toEqual(keys(catalogs.ru).sort());
});

function copyMatching(catalog: object, pattern: RegExp, path = ""): string[] {
  return Object.entries(catalog).flatMap(([key, entry]: [string, unknown]) => {
    const name = `${path}${key}`;
    if (typeof entry === "object" && entry !== null) {
      return copyMatching(entry, pattern, `${name}.`);
    }
    // Formatter source includes the copy in every branch without inventing inputs.
    const copy = typeof entry === "function" ? entry.toString() : entry;
    return typeof copy === "string" && pattern.test(copy) ? [name] : [];
  });
}

test("Russian session copy uses «сессия» throughout", () => {
  expect(copyMatching(catalogs.ru, /сеанс/iu)).toEqual([]);
});

test("English and Russian copy use the current product name", () => {
  expect({
    en: copyMatching(catalogs.en, /\bADE\b/u),
    ru: copyMatching(catalogs.ru, /\bADE\b/u),
  }).toEqual({ en: [], ru: [] });
});

test("regional settings select Russian or English and fall back to English", () => {
  expect(systemLanguage("ru-RU")).toBe("ru");
  expect(systemLanguage("en-GB")).toBe("en");
  expect(systemLanguage("th-TH")).toBe("en");
  expect(catalogs.en.overview.spend.tokens(1)).toBe("1 token");
  expect(catalogs.en.overview.spend.tokens(3)).toBe("3 tokens");
});

// ADE-1075: the words that the PM took, letter by letter.
describe("an agent that adehq stopped at a bound of the person's", () => {
  test("ru", () => {
    const { gate } = catalogs.ru.accounts;
    expect([
      `${gate.ceilingReached(90, null)}. ${gate.raiseAndStart.ceiling}`,
      `${gate.shareReached(40, null)}. ${gate.raiseAndStart.share}`,
      `${gate.overflowExceeded(80, null)}. ${gate.raiseAndStart.overflow}`,
      gate.nothingStarts.ceiling,
      gate.nothingStarts.share,
      gate.boundStopped.ceiling(90),
      gate.boundStopped.share(40),
      gate.boundStopped.overflow(80),
      gate.boundTimePassed.ceiling(90),
      gate.boundTimePassed.share(40),
      gate.boundTimePassed.overflow(80),
      gate.boundHasRoom.ceiling(90),
      gate.boundHasRoom.share(40),
      gate.boundHasRoom.overflow(80),
      gate.boundLifted.ceiling(90),
      gate.boundLifted.share(40),
      gate.boundLifted.overflow(80),
      gate.signInAndStart,
      gate.changeBound.ceiling,
      gate.changeBound.share,
      gate.changeBound.overflow,
    ]).toEqual([
      "Потолок 90\u00a0% достигнут. adehq сам не продолжит: поднимите или уберите потолок и запустите агента.",
      "Предел проекта 40\u00a0% исчерпан. adehq сам не продолжит: увеличьте или уберите предел и запустите агента.",
      "Порог 80\u00a0% для резервного списка превышен. adehq сам не продолжит: поднимите или уберите порог и запустите агента.",
      "Потолок 0\u00a0%: агенты на этом аккаунте не запускаются. Поднимите или уберите потолок и запустите агента.",
      "Предел проекта 0\u00a0%: агенты проекта на этом аккаунте не запускаются. Увеличьте или уберите предел и запустите агента.",
      "Агент остановлен на потолке 90\u00a0%. adehq сам не продолжит.",
      "Агент остановлен на пределе проекта 40\u00a0%. adehq сам не продолжит.",
      "Агент остановлен на пороге 80\u00a0% для резервного списка. adehq сам не продолжит.",
      "Агент остановлен на потолке 90\u00a0%, время сброса прошло. Запустите агента сами.",
      "Агент остановлен на пределе проекта 40\u00a0%, время сброса прошло. Запустите агента сами.",
      "Агент остановлен на пороге 80\u00a0% для резервного списка, время сброса прошло. Запустите агента сами.",
      "Расход снова ниже потолка 90\u00a0%. Запустите агента сами.",
      "Расход снова ниже предела проекта 40\u00a0%. Запустите агента сами.",
      "Расход снова не выше порога 80\u00a0% для резервного списка. Запустите агента сами.",
      "Потолок 90\u00a0%, на котором остановлен агент, больше не действует. Запустите агента сами.",
      "Предел проекта 40\u00a0%, на котором остановлен агент, больше не действует. Запустите агента сами.",
      "Порог 80\u00a0% для резервного списка, на котором остановлен агент, больше не действует. Запустите агента сами.",
      "Войдите в аккаунт снова и запустите агента сами.",
      "Изменить потолок",
      "Изменить предел",
      "Изменить порог",
    ]);
  });

  test("en", () => {
    const { gate } = catalogs.en.accounts;
    expect([
      `${gate.ceilingReached(90, null)}. ${gate.raiseAndStart.ceiling}`,
      `${gate.shareReached(40, null)}. ${gate.raiseAndStart.share}`,
      `${gate.overflowExceeded(80, null)}. ${gate.raiseAndStart.overflow}`,
      gate.nothingStarts.ceiling,
      gate.nothingStarts.share,
      gate.boundStopped.ceiling(90),
      gate.boundStopped.share(40),
      gate.boundStopped.overflow(80),
      gate.boundTimePassed.ceiling(90),
      gate.boundTimePassed.share(40),
      gate.boundTimePassed.overflow(80),
      gate.boundHasRoom.ceiling(90),
      gate.boundHasRoom.share(40),
      gate.boundHasRoom.overflow(80),
      gate.boundLifted.ceiling(90),
      gate.boundLifted.share(40),
      gate.boundLifted.overflow(80),
      gate.signInAndStart,
      gate.changeBound.ceiling,
      gate.changeBound.share,
      gate.changeBound.overflow,
    ]).toEqual([
      "90% ceiling reached. adehq will not go on by itself: raise or remove the ceiling and start the agent.",
      "Project limit 40% used up. adehq will not go on by itself: raise or remove the limit and start the agent.",
      "80% overflow maximum exceeded. adehq will not go on by itself: raise or remove the maximum and start the agent.",
      "0% ceiling: agents do not start on this account. Raise or remove the ceiling and start the agent.",
      "Project limit 0%: this project's agents do not start on this account. Raise or remove the limit and start the agent.",
      "The agent stopped at the 90% ceiling. adehq will not go on by itself.",
      "The agent stopped at the project limit of 40%. adehq will not go on by itself.",
      "The agent stopped at the 80% overflow maximum. adehq will not go on by itself.",
      "The agent stopped at the 90% ceiling, and the reset time has passed. Start the agent yourself.",
      "The agent stopped at the project limit of 40%, and the reset time has passed. Start the agent yourself.",
      "The agent stopped at the 80% overflow maximum, and the reset time has passed. Start the agent yourself.",
      "Use is below the 90% ceiling again. Start the agent yourself.",
      "Use is below the project limit of 40% again. Start the agent yourself.",
      "Use is no longer above the 80% overflow maximum. Start the agent yourself.",
      "The 90% ceiling that stopped the agent no longer applies. Start the agent yourself.",
      "The project limit of 40% that stopped the agent no longer applies. Start the agent yourself.",
      "The 80% overflow maximum that stopped the agent no longer applies. Start the agent yourself.",
      "Sign in to the account again and start the agent yourself.",
      "Change the ceiling",
      "Change the limit",
      "Change the maximum",
    ]);
  });
});
