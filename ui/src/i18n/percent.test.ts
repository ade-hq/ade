// ADE-718: every percentage reads one way, «50 %» with a no-break space or "50%".
import { expect, it } from "vitest";
import { catalogs } from "../strings";

const said = (language: "ru" | "en") => {
  const text = catalogs[language];
  const { gate, plan, importRouter } = text.accounts;
  return [
    text.percentOf(50),
    text.terminal.look.size(50),
    text.terminal.look.percent(50, false),
    text.overview.load.processCpu(5000),
    text.localModels.gpuSplit(1, 50),
    text.usage.limits.forecast.pace(50, 30),
    gate.ceilingReached(50, null),
    gate.ceilingUnknown(50),
    gate.ceilingUsed(50, 50),
    gate.shareReached(50, null),
    gate.shareUnknown(50),
    gate.overflowExceeded(50, null),
    gate.used(50, 50, "5h"),
    gate.used(50, 50),
    text.quota.projectUsed(50, 50, null),
    plan.total(50),
    plan.use("", 50, 50),
    importRouter.ceilingHint(50),
    importRouter.zeroCeiling,
    importRouter.rules.accountReserveHelp(50),
  ];
};

it.each([
  ["ru", /\d\u00a0%/g],
  ["en", /\d%/g],
] as const)("writes each percentage one way in %s", (language, form) => {
  for (const line of said(language))
    expect([line, line!.match(form)?.length]).toEqual([
      line,
      line!.split("%").length - 1,
    ]);
});

it("keeps the decimals where they matter", () => {
  expect(catalogs.ru.overview.load.processCpu(1234)).toBe("12,34\u00a0%");
  expect(catalogs.en.overview.load.processCpu(1234)).toBe("12.34%");
  expect(catalogs.ru.usage.limits.forecast.pace(1.234, 30)).toContain(
    "1,23\u00a0%",
  );
  expect(catalogs.en.usage.limits.forecast.pace(1.234, 30)).toContain("1.23%");
});
