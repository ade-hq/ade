import registry from "../../../crates/ade-core/src/settings/registry.json";
import { language } from "../strings";

export const settingsRegistry = registry;
export const pickPolicySetting = "pick_policy";

/**
 * What stands under the automatic cleanup where the core does not take it: it
 * needs to know which programs work in a folder (core-ipc 4.4.9).
 */
export const cleanupElsewhere = registry.find(
  (entry) => entry.id === "worktree_cleanup",
)?.not_yet?.reason;

/**
 * Whether this core takes the automatic cleanup, by its answer for the
 * computer's mode. One without the setting's own description offers nothing.
 */
export function takesAutomaticCleanup(answer: { setting?: unknown }): boolean {
  const { allowed } = (answer.setting ?? {}) as { allowed?: unknown };
  return Array.isArray(allowed) && allowed.includes("automatic");
}

export function settingText(
  id: string,
  field: "label" | "description" | "effect",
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
