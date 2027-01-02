import { expect, test } from "vitest";
import { previewStripRoom } from "./limit-preview";

test("four working paired quota rows need stacked resets unless an idle row is folded", () => {
  const four = { count: 4, active: 4, windows: [2, 2, 2, 2] };
  expect(previewStripRoom(four)).toBe("narrow");
  expect(previewStripRoom({ ...four, windows: [...four.windows, 0] })).toBe(
    "wide",
  );
});

test("three working paired rows with status-only idle rows keep the narrow strip", () => {
  const inventory = { count: 3, active: 3, windows: [2, 2, 2, 0] };
  expect(previewStripRoom(inventory)).toBe("narrow");
});
