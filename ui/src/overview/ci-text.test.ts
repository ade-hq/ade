// ADE-439: the words beside the run that stands for the project's CI.
import { expect, test } from "vitest";
import { catalogs } from "../strings";

test("the number of runs in the same state takes its plural form", () => {
  const ru = catalogs.ru.overview.ci;
  const en = catalogs.en.overview.ci;
  expect([1, 2, 5, 21].map(ru.sameState)).toEqual([
    "ещё 1 прогон в этом состоянии",
    "ещё 2 прогона в этом состоянии",
    "ещё 5 прогонов в этом состоянии",
    "ещё 21 прогон в этом состоянии",
  ]);
  expect([1, 2].map(en.sameState)).toEqual([
    "1 more run in this state",
    "2 more runs in this state",
  ]);
  expect([ru.more(1), en.more(1)]).toEqual(["ещё 1", "1 more"]);
});
