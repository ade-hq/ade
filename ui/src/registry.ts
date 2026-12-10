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
  /**
   * Ids an earlier release saved, by the id that replaced them. A saved
   * layout is read through this, so its order and hidden entries survive the
   * rename. Several old ids may share one new id: it is hidden only when all
   * of them were.
   */
  renamed?: Readonly<Record<string, Entry["id"]>>;
}

function savedIds(saved: object, key: "order" | "hidden"): unknown[] {
  const value: unknown = Reflect.get(saved, key);
  return Array.isArray(value) ? value : [];
}

/** The saved order and hidden ids, with renamed ids read as their new ones. */
function translateSaved(
  saved: object,
  renamed: Readonly<Record<string, string>>,
): { order: unknown[]; hidden: unknown[] } {
  const order = savedIds(saved, "order").map((id) =>
    typeof id === "string" ? (renamed[id] ?? id) : id,
  );
  const hiddenSaved = savedIds(saved, "hidden");
  const hidden = hiddenSaved.filter(
    (id) => typeof id !== "string" || !Object.hasOwn(renamed, id),
  );
  for (const target of new Set(Object.values(renamed))) {
    const sources = Object.keys(renamed).filter((id) => renamed[id] === target);
    if (sources.every((id) => hiddenSaved.includes(id))) hidden.push(target);
  }
  return { order, hidden };
}

export function resolveRegistry<Entry extends RegistryEntry>(
  registry: Registry<Entry>,
  saved: unknown,
): Entry[] {
  const defaults = [...registry.entries].sort((a, b) => a.order - b.order);
  if (!saved || typeof saved !== "object") return defaults;
  const { order: listed, hidden } = translateSaved(
    saved,
    registry.renamed ?? {},
  );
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
