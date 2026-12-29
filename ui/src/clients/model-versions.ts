import type {
  Common_AccountClient,
  Common_AccountModelOption,
} from "../ipc/wire.generated";
import { clientEfforts } from "./model-entry";
import { modelFamily } from "./model-name";

const versionOrder = new Intl.Collator("en", { numeric: true });
const claudeReleaseId = (id: string) =>
  id.replace(/^(claude-[a-z]+-\d+(?:-\d{1,2})?)-\d{8}(?=\[1m\]$|$)/, "$1");

export function encodedModelEffort(model: string) {
  const level = clientEfforts.antigravity.find((name) =>
    model.endsWith("-" + name),
  );
  return level ? { level, base: model.slice(0, -level.length - 1) } : undefined;
}

export function modelVersionFamily(
  client: Common_AccountClient | undefined,
  id: string,
) {
  const base =
    client === "antigravity" ? (encodedModelEffort(id)?.base ?? id) : id;
  const family = modelFamily(base);
  return family && base.endsWith("[1m]") ? family + "[1m]" : family;
}

/** Claude's native list can advertise a family ID and the exact ID it starts. */
export function catalogueVersions(
  entries: readonly Common_AccountModelOption[],
  client: Common_AccountClient | undefined,
) {
  if (client !== "claude_code") return entries;
  const exact = new Set(entries.map((entry) => entry.id));
  return entries.flatMap((entry) => {
    const id = entry.resolved_id;
    if (!id || exact.has(id)) return [entry];
    exact.add(id);
    return [
      entry,
      {
        id,
        efforts: entry.efforts,
        output_micros_per_mtok: entry.output_micros_per_mtok,
      },
    ];
  });
}

export function compareVersions(left: string, right: string) {
  const leftRelease = claudeReleaseId(left);
  const rightRelease = claudeReleaseId(right);
  return (
    versionOrder.compare(leftRelease, rightRelease) ||
    Number(right !== rightRelease) - Number(left !== leftRelease) ||
    versionOrder.compare(left, right)
  );
}

export function newerModel(
  models: readonly Common_AccountModelOption[],
  client: Common_AccountClient,
  saved: string,
) {
  const family = modelVersionFamily(client, saved);
  if (!family || !/\d/.test(saved.replace("[1m]", ""))) return;
  const encoded =
    client === "antigravity" ? encodedModelEffort(saved) : undefined;
  return models
    .filter(
      (entry) =>
        (!entry.resolved_id || entry.resolved_id === entry.id) &&
        modelVersionFamily(client, entry.id) === family &&
        (!encoded || encodedModelEffort(entry.id)?.level === encoded.level) &&
        versionOrder.compare(
          claudeReleaseId(entry.id),
          claudeReleaseId(saved),
        ) > 0,
    )
    .sort((a, b) => compareVersions(b.id, a.id))[0];
}
