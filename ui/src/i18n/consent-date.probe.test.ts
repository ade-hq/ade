import { expect, it } from "vitest";
import { catalogs } from "../strings";

it.each([
  {
    locale: "ru" as const,
    active: "Разрешено с\u00a027\u00a0дек., 13:08",
    inactive: "Было разрешено с\u00a027\u00a0дек., 13:08",
  },
  {
    locale: "en" as const,
    active: "Allowed since\u00a0Dec\u00a027, 13:08",
    inactive: "Was allowed from\u00a0Dec\u00a027, 13:08",
  },
])(
  "ADE-938 keeps the $locale consent date together",
  ({ locale, active, inactive }) => {
    const since = catalogs[locale].control.consents.since;
    const time = "2026-12-27T13:08:00Z";
    expect(
      [since(time, true), since(time, false)],
      "consent date uses both no-break spaces",
    ).toEqual([active, inactive]);
  },
);
