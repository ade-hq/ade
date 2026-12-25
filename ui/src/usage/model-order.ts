// The order of the reviewed catalogue on this computer (local-models.md,
// Catalogue and hardware fit). Models whose overall estimate is a fit or a
// tight fit come first; the others follow. Each group keeps the catalogue
// order, which puts the reviewed favourites first. An unknown estimate never
// counts as enough memory (local-engines.md 2.2), so it stays with the models
// that do not fit. The recommendation is the first model that fits with room
// to spare: the estimate assumes 4,096 tokens and an agent needs more, so a
// tight fit is never recommended. The collapsed catalogue reaches down to the
// recommended model, so tight fits above it never hide it.
import type {
  Local_models_memory_fit as MemoryFit,
  Local_models_reviewed_fit as ReviewedFit,
} from "../ipc/wire.generated";

/** The overall estimates that promise a start on this computer. */
const fitting: ReadonlySet<MemoryFit> = new Set<MemoryFit>(["fits", "tight"]);

export type ModelOrder<Model> = {
  /** Every model once: those that fit first, each group in catalogue order. */
  models: Model[];
  /** How many models at the head of `models` fit, tightly or with room. */
  fitting: number;
  /** The first model that fits with room to spare, absent when none does. */
  first: Model | undefined;
};

/** Orders `models` by `fit`, the `reviewed_fit` map of the snapshot keyed by model name. */
export function orderModels<Model extends { name: string }>(
  models: readonly Model[],
  fit: Readonly<Record<string, ReviewedFit>> | undefined,
): ModelOrder<Model> {
  const estimate = (model: Model) => fit?.[model.name]?.fit;
  const fits = (model: Model) => {
    const verdict = estimate(model);
    return verdict !== undefined && fitting.has(verdict);
  };
  const head = models.filter(fits);
  const rest = models.filter((model) => !fits(model));
  return {
    models: [...head, ...rest],
    fitting: head.length,
    first: head.find((model) => estimate(model) === "fits"),
  };
}

/** How many models the collapsed catalogue shows when nothing pushes it longer. */
const featuredModels = 3;

/** The length of the collapsed catalogue: down to the recommended model, at least `featuredModels`. */
export function collapsedLength<Model>(order: ModelOrder<Model>): number {
  const recommended =
    order.first === undefined ? 0 : order.models.indexOf(order.first) + 1;
  return Math.max(featuredModels, recommended - 1);
}
