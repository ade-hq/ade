// The order of the reviewed catalogue on this computer (local-models.md,
// Catalogue and hardware fit). Models whose overall estimate is a fit or a
// tight fit come first and the first of them is the first choice; the others
// follow. Each group keeps the catalogue order, which puts the reviewed
// favourites first. An unknown estimate never counts as enough memory
// (local-engines.md 2.2), so it stays with the models that do not fit.
import type {
  Local_models_memory_fit as MemoryFit,
  Local_models_reviewed_fit as ReviewedFit,
} from "../ipc/wire.generated";

/** The overall estimates that promise a start on this computer. */
const fitting: ReadonlySet<MemoryFit> = new Set<MemoryFit>(["fits", "tight"]);

export type ModelOrder<Model> = {
  /** Every model once: those that fit first, each group in catalogue order. */
  models: Model[];
  /** The first model that fits, absent when no model is known to fit. */
  first: Model | undefined;
};

/** Orders `models` by `fit`, the `reviewed_fit` map of the snapshot keyed by model name. */
export function orderModels<Model extends { name: string }>(
  models: readonly Model[],
  fit: Readonly<Record<string, ReviewedFit>> | undefined,
): ModelOrder<Model> {
  const fits = (model: Model) => {
    const estimate = fit?.[model.name];
    return estimate !== undefined && fitting.has(estimate.fit);
  };
  const first = models.filter(fits);
  const rank = (model: Model) =>
    fit?.[model.name]?.fit === "insufficient" ? 1 : 0;
  const rest = models
    .filter((model) => !fits(model))
    .sort((left, right) => rank(left) - rank(right));
  return { models: [...first, ...rest], first: first[0] };
}
