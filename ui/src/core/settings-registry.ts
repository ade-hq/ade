import registry from "../../../crates/ade-core/src/settings/registry.json";
import { language } from "../strings";

export const settingsRegistry = registry;
export const pickPolicySetting = "pick_policy";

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
