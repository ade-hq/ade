// Counts and times go through Intl in the strings module (ADE-11 base, lead
// decision 42): Russian plural forms and the local calendar and clock.
import { expect, test } from "vitest";
import { catalogs, systemLanguage } from "./strings";

const strings = catalogs.ru;

test("the role's API-key status names the affected account", () => {
  const ru = catalogs.ru.accounts.plan;
  const en = catalogs.en.accounts.plan;
  expect(ru.blocked("Разработчик 2", ru.apiKeyOnAccount("Willow"))).toBe(
    "Разработчик 2: на «Willow» ключ API, оплата по использованию",
  );
  expect(en.blocked("Developer 2", en.apiKeyOnAccount("Willow"))).toBe(
    "Developer 2: “Willow” uses an API key, pay per use",
  );
});

test("the role's sign-in status names the account to sign in to", () => {
  const ru = catalogs.ru.accounts.plan;
  const en = catalogs.en.accounts.plan;
  expect(ru.blocked("Разработчик 2", ru.signInToAccount("Willow"))).toBe(
    "Разработчик 2: нужно войти в «Willow»",
  );
  expect(en.blocked("Developer 2", en.signInToAccount("Willow"))).toBe(
    "Developer 2: sign in to “Willow”",
  );
});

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
