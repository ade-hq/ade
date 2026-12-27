import { createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import type { ModelsPlacement } from "./layout";
import {
  previewSpendRoom,
  watchModelsPlacement,
  type LimitsInventory,
  type ModelsPreview,
} from "./models-placement";

function placesFor(readings: readonly (readonly number[])[]) {
  let models: ModelsPlacement = "below";
  const opening = {};
  const { dispose, setPreview, inventory } = createRoot((dispose) => {
    const [preview, setPreview] =
      createSignal<ModelsPreview<LimitsInventory>>();
    const inventory = watchModelsPlacement(
      () => "project",
      preview,
      (_, place) => {
        models = place;
      },
    );
    return { dispose, setPreview, inventory };
  });

  try {
    return readings.map((windows) => {
      setPreview({
        opening,
        count: 3,
        fitsModels: windows.slice(0, 3).some((count) => count > 0),
        inventory: { count: 3, active: 3, windows },
      });
      flush();
      const kept = inventory();
      return { models, expense: kept && previewSpendRoom(kept, false) };
    });
  } finally {
    dispose();
  }
}

test("late quota windows never move Expense after Models has moved", () => {
  const [statuses, first, second, third] = placesFor([
    [0, 0, 0, 2],
    [2, 0, 0, 2],
    [2, 2, 0, 2],
    [2, 2, 2, 2],
  ]);

  expect(statuses).toEqual({ models: "below", expense: undefined });
  expect(first).toEqual({ models: "beside", expense: undefined });
  expect(second).toEqual(first);
  expect(third).toEqual(first);
});

test("Models beside the limits does not wait for a row without numbers", () => {
  const [statuses, quota, same] = placesFor([
    [0, 0, 0, 2],
    [2, 2, 0, 2],
    [2, 2, 0, 2],
  ]);

  expect(statuses?.models).toBe("below");
  expect(quota).toEqual({ models: "beside", expense: undefined });
  expect(same).toEqual(quota);
});

test("Expense and Models can move together and stay when a reading disappears", () => {
  const [statuses, numbers, lost, restored] = placesFor([
    [0, 0, 0, 2],
    [2, 2, 2, 2],
    [2, 2, 0, 2],
    [2, 2, 2, 2],
  ]);

  expect(statuses).toEqual({ models: "below", expense: undefined });
  expect(numbers).toEqual({ models: "beside", expense: "narrow" });
  expect(lost).toEqual(numbers);
  expect(restored).toEqual(numbers);
});

test("four working paired quota rows need stacked resets unless an idle row is folded", () => {
  const four = { count: 4, active: 4, windows: [2, 2, 2, 2] };
  expect(previewSpendRoom(four, false)).toBe("narrow");
  expect(
    previewSpendRoom({ ...four, windows: [...four.windows, 0] }, false),
  ).toBe("wide");
});
