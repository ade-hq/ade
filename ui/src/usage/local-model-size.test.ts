import { expect, test } from "vitest";
import { formatLocalModelSize } from "./local-model-size";

test("Local models use the same decimal byte units in both languages", () => {
  expect(formatLocalModelSize(0, "en")).toBe("0\u00a0B");
  expect(formatLocalModelSize(1500, "en")).toBe("1.5\u00a0KB");
  expect(formatLocalModelSize(1500, "ru")).toBe("1,5\u00a0КБ");
  expect(formatLocalModelSize(28_895_798, "ru")).toBe("28,9\u00a0МБ");
  expect(formatLocalModelSize(19432574774, "en")).toBe("19.4\u00a0GB");
  expect(formatLocalModelSize(19432574774, "ru")).toBe("19,4\u00a0ГБ");
});
