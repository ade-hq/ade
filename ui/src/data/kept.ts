// The last answer to a read, kept for the session by whoever asked: a screen
// shows it at once on its next visit and asks again in the background
// (stale-while-revalidate). The owner is a connection's account actions or
// another object that lives as long as the connection does, so a new
// connection starts with nothing kept.

export interface Kept<V> {
  read(owner: object, key: string): V | undefined;
  write(owner: object, key: string, value: V): void;
}

export function createKept<V>(): Kept<V> {
  const byOwner = new WeakMap<object, Map<string, V>>();
  return {
    read: (owner, key) => byOwner.get(owner)?.get(key),
    write(owner, key, value) {
      let known = byOwner.get(owner);
      if (!known) {
        known = new Map();
        byOwner.set(owner, known);
      }
      known.set(key, value);
    },
  };
}
