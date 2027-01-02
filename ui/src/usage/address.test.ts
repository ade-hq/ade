// The address of «Лимиты» and «Ресурсы» (docs/contracts/usage.md 6.1).
import { expect, test } from "vitest";
import {
  dimensionsIn,
  dropUsageParams,
  moveLegacySpend,
  readUsagePlace,
  setUsageLanding,
  writeUsagePlace,
  type UsagePlace,
} from "./address";

const defaults: UsagePlace = {
  part: "spend",
  scope: null,
  period: "7d",
  by: null,
};

test("an address without parameters is the default view", () => {
  expect(readUsagePlace("?section=resources")).toEqual(defaults);
});

test("a legacy Spend address keeps its scope and month and the Resources rail opens Models", () => {
  const saved = new URL(
    "http://localhost/?section=resources&scope=lotus&period=2026-11&by=matrix",
  );
  expect(moveLegacySpend(saved)).toBe(true);
  expect(saved.search).toBe(
    "?section=limits&scope=lotus&period=2026-11&by=matrix",
  );

  const rail = new URL(
    "http://localhost/?section=resources&scope=lotus&period=2026-11",
  );
  setUsageLanding(rail, "resources");
  expect(rail.search).toBe("?section=resources&view=models");
  expect(moveLegacySpend(rail)).toBe(false);
});

test("a value the view does not know falls back to its default", () => {
  expect(readUsagePlace("?view=rating&period=1y&by=day&scope=")).toEqual(
    defaults,
  );
});

test("what is written is read back, and defaults stay out of the address", () => {
  const place: UsagePlace = {
    part: "models",
    scope: "01a254bc-f780-7001-8001-000000000001",
    period: "30d",
    by: "role",
  };
  const url = new URL("http://localhost/?section=resources&data=worst");
  writeUsagePlace(url, place);
  expect(readUsagePlace(url.search)).toEqual(place);
  expect(url.searchParams.get("data")).toBe("worst");
  writeUsagePlace(url, defaults);
  expect(url.search).toBe("?section=resources&data=worst");
});

test("another section drops every usage parameter and no other", () => {
  const url = new URL(
    "http://localhost/?section=agents&view=models&scope=a&period=24h&by=role&data=demo",
  );
  dropUsageParams(url);
  expect(url.search).toBe("?section=agents&data=demo");
});

test("a scope offers no split by project and opens on its own default", () => {
  expect(dimensionsIn(null, false)).toEqual({
    offered: ["project", "account", "model", "role"],
    initial: "project",
  });
  expect(dimensionsIn("a", false)).toEqual({
    offered: ["account", "model", "role"],
    initial: "role",
  });
  expect(dimensionsIn("a", true).initial).toBe("model");
});
