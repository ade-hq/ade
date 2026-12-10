// The last answer to a read, kept for the session by whoever asked: a screen
// shows it at once on its next visit and asks again in the background
// (stale-while-revalidate). An answer is kept with the stamp it was read
// under (the accounts list and the project's revision, which change with every
// accounts event and every new connection's snapshot); it is shown again only
// while the stamp is the same, so a registry or default change is never shown
// stale. The owner is an object that lives as long as the source does.

export interface Kept<V> {
  read(owner: object, key: string, stamp: readonly unknown[]): V | undefined;
  write(owner: object, key: string, stamp: readonly unknown[], value: V): void;
}

/** The stamps are the same when each part is the same value or object. */
export function sameStamp(
  a: readonly unknown[],
  b: readonly unknown[],
): boolean {
  return a.length === b.length && a.every((part, i) => Object.is(part, b[i]));
}

export function createKept<V>(): Kept<V> {
  const byOwner = new WeakMap<
    object,
    Map<string, { stamp: readonly unknown[]; value: V }>
  >();
  return {
    read(owner, key, stamp) {
      const kept = byOwner.get(owner)?.get(key);
      return kept && sameStamp(kept.stamp, stamp) ? kept.value : undefined;
    },
    write(owner, key, stamp, value) {
      let known = byOwner.get(owner);
      if (!known) {
        known = new Map();
        byOwner.set(owner, known);
      }
      known.set(key, { stamp, value });
    },
  };
}
