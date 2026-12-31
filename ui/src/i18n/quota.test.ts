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
    "5 hours, Sonnet",
    "24% of the week is taken out of the 30% set for this project.",
    "24% of the limit (5h, Sonnet) is taken out of the 30% set for this project.",
    "Work outside adehq counts too.",
  ],
  [
    "ru",
    "неделя",
    "5 часов, Sonnet",
    "Занято 24\u00a0% недели из 30\u00a0%, отведённых проекту.",
    "Занято 24\u00a0% лимита (5 ч, Sonnet) из 30\u00a0%, отведённых проекту.",
    "Работа вне adehq тоже считается.",
  ],
] as const)(
  "explains the configured share and omits the attribution when uncapped in %s",
  (locale, week, scoped, capped, short, outside) => {
    const { quota, accounts } = catalogs[locale];
    const { plan, gate } = accounts;

    expect(quota.projectUsed(17, null, week)).toBeNull();
    expect(plan.use(week, 17, null)).toBeNull();
    expect(gate.used(17, null, week)).toBeNull();
    expect(quota.projectUsed(24, 30, week)).toBe(capped + " " + outside);
    expect(plan.use(scoped, 24, 30)).toBe(short + " " + outside);
    expect(gate.used(24, 30, week)).toBe(capped);
  },
);
