import type { Common_account_model_options_result } from "../ipc/wire.generated";
import { modelName } from "./model-name";

type Entry = Common_account_model_options_result["models"][number];

/** The entry that stands for `model`: by its own name, or by the version behind it. */
export function modelEntry(
  models: readonly Entry[],
  model: string | null | undefined,
): Entry | undefined {
  if (!model) return;
  return (
    models.find((entry) => entry.id === model) ??
    models.find((entry) => entry.resolved_id === model)
  );
}

/** The version tells more than the name that starts it, which follows the newest one. */
export function entryName(entry: Entry): string {
  const version = entry.resolved_id;
  if (version && modelName(version) !== version) return modelName(version);
  return entry.display_name ?? modelName(entry.id);
}

/** What the row of the default names: the version, where the list knows it. */
export function defaultName(models: readonly Entry[], model: string): string {
  return modelName(modelEntry(models, model)?.resolved_id ?? model);
}
