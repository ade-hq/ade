import { createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import type { ModelsPlacement } from "./layout";
import { watchModelsPlacement, type ModelsPreview } from "./models-placement";

function observe(steps: readonly ModelsPreview[]) {
  const placements: ModelsPlacement[] = [];
  const { dispose, setPreview } = createRoot((dispose) => {
    const [preview, setPreview] = createSignal<ModelsPreview>();
    watchModelsPlacement(
      () => "project",
      preview,
      (_, place) => placements.push(place),
    );
    return { dispose, setPreview };
  });
  try {
    flush();
    for (const step of steps) {
      setPreview(step);
      flush();
    }
  } finally {
    dispose();
  }
  return placements;
}

test("Models moves once when three status rows get their first limit windows", () => {
  expect(
    observe([
      { count: 3, fitsModels: false },
      { count: 3, fitsModels: true },
      { count: 3, fitsModels: true },
      { count: 3, fitsModels: false },
    ]),
  ).toEqual(["below", "beside"]);
});

test("Models keeps its place when returning terminals meet a cached answer", () => {
  expect(
    observe([
      { count: 3, fitsModels: true },
      undefined,
      { count: 1, fitsModels: false, cached: true },
      { count: 3, fitsModels: true },
    ]),
  ).toEqual(["below", "beside"]);
});

test("a change in the row count alone does not publish the same Models placement", () => {
  expect(
    observe([
      { count: 1, fitsModels: false },
      { count: 2, fitsModels: false },
    ]),
  ).toEqual(["below"]);
});

test("a failed first reading holds Models below until the folded row count changes", () => {
  expect(
    observe([
      "failed",
      { count: 3, fitsModels: false },
      { count: 3, fitsModels: true },
      { count: 4, fitsModels: true },
    ]),
  ).toEqual(["below", "beside"]);
});
