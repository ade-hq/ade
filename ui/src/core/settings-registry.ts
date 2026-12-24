import registry from "../../../crates/ade-core/src/settings/registry.json";
import { language } from "../strings";

export const settingsRegistry = registry;
export const pickPolicySetting = "pick_policy";

/**
 * The cleanup mode that this build cannot do yet, with the words for it. The
 * core refuses the mode by the same entry of the registry (core-ipc 4.4.9).
 * Once the entry is gone, the mode can be chosen and the days are shown.
 */
export const cleanupNotYet = registry.find(
  (entry) => entry.id === "worktree_cleanup",
)?.not_yet;

export function settingText(
  id: string,
  field: "label" | "description",
): string {
  const setting = settingsRegistry.find((entry) => entry.id === id);
  if (!setting) throw new Error(`Unknown setting ${id}`);
  return setting[field][language()];
}

export function settingsSummary(section: string): string {
  return settingsRegistry
    .filter((entry) => entry.section === section && entry.summary)
    .map((entry) => entry.summary?.[language()])
    .join(", ");
}
