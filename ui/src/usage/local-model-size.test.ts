import { expect, test } from "vitest";
import { formatDecimalSize, formatVramSize } from "./local-model-size";

test("Local models use the same decimal byte units in both languages", () => {
  expect(formatDecimalSize(0, "en")).toBe("0\u00a0B");
  expect(formatDecimalSize(1500, "en")).toBe("1.5\u00a0KB");
  expect(formatDecimalSize(1500, "ru")).toBe("1,5\u00a0КБ");
  expect(formatDecimalSize(28_895_798, "ru")).toBe("28,9\u00a0МБ");
  expect(formatDecimalSize(19432574774, "en")).toBe("19.4\u00a0GB");
  expect(formatDecimalSize(19432574774, "ru")).toBe("19,4\u00a0ГБ");
});

test("Local models display VRAM in GiB with vendor unit labels", () => {
  const gib = 1024 ** 3;
  expect(formatVramSize(8 * gib, "en")).toBe("8\u00a0GB");
  expect(formatVramSize(8 * gib, "ru")).toBe("8\u00a0ГБ");
  expect(formatVramSize(24 * gib, "en")).toBe("24\u00a0GB");
  expect(formatVramSize(24 * gib, "ru")).toBe("24\u00a0ГБ");
  const free = Math.round(5.4 * gib);
  expect(formatVramSize(free, "en")).toBe("5.4\u00a0GB");
  expect(formatVramSize(free, "ru")).toBe("5,4\u00a0ГБ");
  expect(formatVramSize(Math.round(5.44 * gib), "en")).toBe("5.4\u00a0GB");
  expect(formatVramSize(Math.round(5.46 * gib), "ru")).toBe("5,5\u00a0ГБ");
});
