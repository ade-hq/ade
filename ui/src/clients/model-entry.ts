import type {
  Common_AccountClient,
  Common_account_model_options_result,
} from "../ipc/wire.generated";
import { modelFamily, modelName } from "./model-name";

type Entry = Common_account_model_options_result["models"][number];

export const clientEfforts: Record<Common_AccountClient, readonly string[]> = {
  claude_code: ["low", "medium", "high", "xhigh", "max", "ultracode"],
  codex: ["low", "medium", "high", "xhigh", "max", "ultra"],
  qwen_code: ["low", "medium", "high", "xhigh", "max"],
  antigravity: ["none", "low", "medium", "high", "xhigh", "max"],
  open_code2: [],
};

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

/** Prefer an exact capability, then the same family, then the program's own levels. */
export function modelEfforts(
  models: readonly Entry[],
  model: string | null | undefined,
  general: readonly string[] | undefined,
  client: Common_AccountClient | undefined,
): readonly string[] {
  const exact = modelEntry(models, model);
  if (exact?.efforts) return exact.efforts;
  const family = model && modelFamily(model);
  if (!exact && family) {
    const levels = models.find(
      (entry) =>
        modelFamily(entry.resolved_id ?? entry.id) === family &&
        entry.efforts?.length,
    )?.efforts;
    if (levels) return levels;
  }
  const fallback = client ? clientEfforts[client] : undefined;
  if (model && !exact && fallback) return fallback;
  if (general?.length) return general;
  return fallback ?? [];
}
