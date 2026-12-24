// What a person entered and has not sent yet, in `sessionStorage`: a phone unloads
// a page in the background, and a page of an older build loads itself again
// (ADE-673, ADE-696). Every key names a version, the project and what the text
// belongs to, so another project or another question does not see it.

export function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function readKept(key: string): Record<string, unknown> | undefined {
  try {
    const saved: unknown = JSON.parse(sessionStorage.getItem(key) ?? "");
    return record(saved) ? saved : undefined;
  } catch {
    return undefined;
  }
}

/** Stores the JSON of an entry; without one the entry goes. */
export function keepEntry(key: string, json: string | undefined) {
  try {
    // First, so that a full storage keeps nothing older than what is entered now.
    sessionStorage.removeItem(key);
    if (json !== undefined) sessionStorage.setItem(key, json);
  } catch {
    // Without storage the text lasts until the page is loaded again.
  }
}

export function keptKeys(prefix: string): string[] {
  try {
    return Object.keys(sessionStorage).filter((key) => key.startsWith(prefix));
  } catch {
    return [];
  }
}
