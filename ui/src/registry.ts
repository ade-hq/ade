// Built-ins and saved layouts use stable ids. Increment a registry version
// when its stored layout contract changes.
export interface RegistryEntry {
  id: string;
  titleKey: string;
  order: number;
  hideable: boolean;
}

export interface Registry<Entry extends RegistryEntry> {
  version: number;
  entries: readonly Entry[];
}

export function resolveRegistry<Entry extends RegistryEntry>(
  registry: Registry<Entry>,
  saved: unknown,
): Entry[] {
  const defaults = [...registry.entries].sort((a, b) => a.order - b.order);
  if (!saved || typeof saved !== "object") return defaults;
  const listed =
    "order" in saved && Array.isArray(saved.order) ? saved.order : [];
  const hidden =
    "hidden" in saved && Array.isArray(saved.hidden) ? saved.hidden : [];
  const entries = new Map<string, Entry>(
    defaults.map((entry) => [entry.id, entry]),
  );
  const ordered = new Set<Entry>();
  for (const id of listed) {
    if (typeof id !== "string") continue;
    const entry = entries.get(id);
    if (entry) ordered.add(entry);
  }

  const result = [...ordered];
  // Match the overview layout: put a new entry after its default predecessor.
  defaults.forEach((entry, index) => {
    if (ordered.has(entry)) return;
    const previous = defaults[index - 1];
    result.splice(previous ? result.indexOf(previous) + 1 : 0, 0, entry);
  });
  return result.filter(
    (entry) => !entry.hideable || !hidden.includes(entry.id),
  );
}

export function readRegistry<Entry extends RegistryEntry>(
  name: string,
  registry: Registry<Entry>,
): Entry[] {
  let saved: unknown;
  try {
    const raw = localStorage.getItem(`ade.ui.${name}.v${registry.version}`);
    if (raw) saved = JSON.parse(raw);
  } catch {
    // Storage can be unavailable in the webview or browser.
  }
  return resolveRegistry(registry, saved);
}
