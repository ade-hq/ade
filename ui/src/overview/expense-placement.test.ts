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

test("opening status-only idle rows keeps Expense beside three working rows", () => {
  const inventory = { count: 3, active: 3, windows: [2, 2, 2, 0] };
  expect(previewSpendRoom(inventory, false)).toBe("narrow");
  expect(previewSpendRoom(inventory, true)).toBe("narrow");
});

test("opening the limits list never reduces the room for Expense", () => {
  const inventories: LimitsInventory[] = [
    { count: 2, active: 2, windows: [2, 2, 0] },
    { count: 3, active: 3, windows: [2, 2, 2, 0, 0] },
    { count: 3, active: 3, windows: [2, 2, 1, 2, 2] },
    { count: 4, active: 4, windows: [2, 2, 2, 2, 0] },
    { count: 5, active: 5, windows: [2, 2, 2, 2, 2, 0] },
  ];
  const order = [undefined, "narrow", "wide"] as const;
  for (const inventory of inventories) {
    const folded = order.indexOf(previewSpendRoom(inventory, false));
    const opened = order.indexOf(previewSpendRoom(inventory, true));
    expect(opened, JSON.stringify(inventory)).toBeGreaterThanOrEqual(folded);
  }
});

test("opening two working rows makes room for Models and Expense from the held answer", () => {
  let models: ModelsPlacement = "below";
  const opening = {};
  const nextOpening = {};
  const { dispose, setPreview, setExpanded, inventory } = createRoot(
    (dispose) => {
      const [preview, setPreview] =
        createSignal<ModelsPreview<LimitsInventory>>();
      const [expanded, setExpanded] = createSignal(false);
      const inventory = watchModelsPlacement(
        () => "project",
        preview,
        (_, place) => {
          models = place;
        },
        expanded,
      );
      return { dispose, setPreview, setExpanded, inventory };
    },
  );
  const two = { count: 2, active: 2, windows: [2, 2, 2, 1, 2, 1, 0, 0] };
  const answer = { count: 2, fitsModels: false, inventory: two, opening };
  try {
    setPreview(answer);
    flush();
    expect(models).toBe("below");

    setPreview({ ...answer, cached: true, opening: nextOpening });
    setExpanded(true);
    flush();
    expect(models).toBe("beside");
    const kept = inventory();
    expect(kept && previewSpendRoom(kept, true)).toBe("wide");

    setPreview({ ...answer, opening: nextOpening });
    flush();
    expect(models).toBe("beside");

    setExpanded(false);
    flush();
    expect(models).toBe("below");
  } finally {
    dispose();
  }
});
