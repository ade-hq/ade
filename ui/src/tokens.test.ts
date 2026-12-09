import { readFileSync } from "node:fs";
import { expect, test } from "vitest";

test("the shared touch-target token is at least 44 CSS pixels", () => {
  const css = readFileSync(new URL("./styles.css", import.meta.url), "utf8");
  const value = css.match(/--touch-target:\s*(\d+)px;/)?.[1];
  expect(Number(value), "shared touch-target token").toBeGreaterThanOrEqual(44);
});
