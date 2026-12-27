import { expect, test } from "vitest";
import { catalogs } from "../strings";
import { quotaRemaining } from "./quota";

test.each([
  ["en", "1% left", "less than 1% left", "Limit reached"],
  ["ru", "осталось 1\u00a0%", "осталось меньше 1\u00a0%", "Лимит исчерпан"],
] as const)(
  "distinguishes a tiny remainder from exhaustion in %s",
  (locale, one, tiny, spent) => {
    const { quota } = catalogs[locale];

    expect(quota.left(quotaRemaining(99))).toBe(one);
    expect(quota.left(quotaRemaining(99.6))).toBe(tiny);
    expect(quota.left(quotaRemaining(100))).toBe(spent);
    expect(quota.left(quotaRemaining(70, true))).toBe(spent);
  },
);

test.each([
  [
    "en",
    "week",
    "This project used 17% of the account's weekly limit",
    "24% used against the project's 30% limit (week)",
  ],
  [
    "ru",
    "неделя",
    "Этот проект израсходовал 17\u00a0% недельного лимита аккаунта",
    "Израсходовано 24\u00a0% при пределе проекта 30\u00a0% (неделя)",
  ],
] as const)(
  "keeps project spending visible with and without a cap in %s",
  (locale, week, uncapped, capped) => {
    const { quota } = catalogs[locale];

    expect(quota.projectUsed(17, null, week, true)).toBe(uncapped);
    expect(quota.projectUsed(24, 30, week, true)).toBe(capped);
  },
);
