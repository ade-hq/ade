import { expect, test } from "vitest";
import type {
  Local_models_memory_fit as MemoryFit,
  Local_models_reviewed_fit as ReviewedFit,
} from "../ipc/wire.generated";
import { collapsedLength, orderModels } from "./model-order";

const catalogue = [
  { name: "Qwen4-35B-A3B" },
  { name: "Qwen3.8-27B" },
  { name: "Inkling-2-Mini" },
  { name: "Gemma 4 E4B" },
  { name: "Gemma 4 12B" },
];

function estimates(
  fits: Record<string, MemoryFit>,
): Record<string, ReviewedFit> {
  return Object.fromEntries(
    Object.entries(fits).map(([name, fit]) => [
      name,
      { fit, placements: [fit] },
    ]),
  );
}

function names(models: readonly { name: string }[]) {
  return models.map((model) => model.name);
}

test("models that fit come first and each group keeps the catalogue order", () => {
  const order = orderModels(
    catalogue,
    estimates({
      "Qwen4-35B-A3B": "insufficient",
      "Qwen3.8-27B": "unknown",
      "Inkling-2-Mini": "fits",
      "Gemma 4 E4B": "insufficient",
      "Gemma 4 12B": "fits",
    }),
  );
  expect(names(order.models)).toEqual([
    "Inkling-2-Mini",
    "Gemma 4 12B",
    "Qwen4-35B-A3B",
    "Qwen3.8-27B",
    "Gemma 4 E4B",
  ]);
  expect(order.first?.name).toBe("Inkling-2-Mini");
});

test("a tight fit keeps its catalogue place among the fits, and the recommendation goes to the first fit with room", () => {
  const order = orderModels(
    catalogue,
    estimates({
      "Qwen4-35B-A3B": "unknown",
      "Qwen3.8-27B": "tight",
      "Inkling-2-Mini": "insufficient",
      "Gemma 4 E4B": "fits",
      "Gemma 4 12B": "tight",
    }),
  );
  expect(names(order.models)).toEqual([
    "Qwen3.8-27B",
    "Gemma 4 E4B",
    "Gemma 4 12B",
    "Qwen4-35B-A3B",
    "Inkling-2-Mini",
  ]);
  expect(order.first?.name).toBe("Gemma 4 E4B");
});

test("only tight fits keep their place at the head and leave no recommendation", () => {
  const order = orderModels(
    catalogue,
    estimates({
      "Qwen4-35B-A3B": "insufficient",
      "Qwen3.8-27B": "tight",
      "Inkling-2-Mini": "unknown",
      "Gemma 4 E4B": "tight",
      "Gemma 4 12B": "insufficient",
    }),
  );
  expect(names(order.models)).toEqual([
    "Qwen3.8-27B",
    "Gemma 4 E4B",
    "Qwen4-35B-A3B",
    "Inkling-2-Mini",
    "Gemma 4 12B",
  ]);
  expect(order.fitting).toBe(2);
  expect(order.first).toBeUndefined();
});

test("unknown never counts as enough memory, so nothing fitting leaves no first choice", () => {
  const order = orderModels(
    catalogue,
    estimates({
      "Qwen4-35B-A3B": "unknown",
      "Qwen3.8-27B": "unknown",
      "Inkling-2-Mini": "unknown",
      "Gemma 4 E4B": "insufficient",
      "Gemma 4 12B": "insufficient",
    }),
  );
  expect(names(order.models)).toEqual(names(catalogue));
  expect(order.first).toBeUndefined();
  const none = orderModels(catalogue, undefined);
  expect(names(none.models)).toEqual(names(catalogue));
  expect(none.first).toBeUndefined();
});

test("a model without an estimate stays with the models that do not fit", () => {
  const order = orderModels(catalogue, estimates({ "Gemma 4 12B": "fits" }));
  expect(names(order.models)).toEqual([
    "Gemma 4 12B",
    "Qwen4-35B-A3B",
    "Qwen3.8-27B",
    "Inkling-2-Mini",
    "Gemma 4 E4B",
  ]);
  expect(order.first?.name).toBe("Gemma 4 12B");
});

test("the order returns the same model objects, each once, and leaves the input alone", () => {
  const input = [...catalogue];
  const order = orderModels(
    input,
    estimates({ "Qwen4-35B-A3B": "fits", "Gemma 4 E4B": "tight" }),
  );
  expect(order.models).toHaveLength(catalogue.length);
  expect(new Set(order.models)).toEqual(new Set(catalogue));
  expect(order.first).toBe(catalogue[0]);
  expect(input).toEqual(catalogue);
});

test("the collapsed catalogue reaches down to the recommended model, at least three", () => {
  const belowTight = orderModels(
    catalogue,
    estimates({
      "Qwen4-35B-A3B": "tight",
      "Qwen3.8-27B": "tight",
      "Inkling-2-Mini": "tight",
      "Gemma 4 E4B": "insufficient",
      "Gemma 4 12B": "fits",
    }),
  );
  expect(belowTight.first?.name).toBe("Gemma 4 12B");
  expect(collapsedLength(belowTight)).toBe(4);
  const near = orderModels(
    catalogue,
    estimates({ "Qwen4-35B-A3B": "tight", "Qwen3.8-27B": "fits" }),
  );
  expect(collapsedLength(near)).toBe(3);
  expect(collapsedLength(orderModels(catalogue, undefined))).toBe(3);
});
