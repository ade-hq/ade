// ADE-1238, the measurement branch only, never for main. What the measuring
// case switches off in the page, and the time the page spent building the two
// blocks it asks about. A page that nobody measures builds everything.
type Probe = {
  /** The rows of the Worktree tab are built only while the tab is shown. */
  lazyRows?: boolean;
  /** The options of a dropdown are built only while it is open. */
  lazyOptions?: boolean;
  /** The repair of ADE-1238: kept objects and lists, rows at first showing. */
  repair?: boolean;
  /** Who is in a folder keeps its object while the people are the same. */
  stableNow?: boolean;
  rowsMs: number;
  rows: number;
  optionsMs: number;
  options: number;
  /** Reads of a project's list of worktrees. */
  listsMs: number;
  lists: number;
  /** Who is in a folder now, asked by a row. */
  peopleMs: number;
  people: number;
  /** One folder's count of unsaved files written for all rows. */
  unsavedMs: number;
  unsaved: number;
};

const holder = globalThis as { ADE_1238?: Probe };

// The measuring case gives its own object before the page, and reads it after.
export const probe: Probe = (holder.ADE_1238 ??= {
  rowsMs: 0,
  rows: 0,
  optionsMs: 0,
  options: 0,
  listsMs: 0,
  lists: 0,
  peopleMs: 0,
  people: 0,
  unsavedMs: 0,
  unsaved: 0,
});

/** Does one piece of the page's work and counts its time. */
export function timed<T>(
  kind: "rows" | "options" | "lists" | "people" | "unsaved",
  build: () => T,
): T {
  const began = performance.now();
  try {
    return build();
  } finally {
    probe[`${kind}Ms`] += performance.now() - began;
    probe[kind]++;
  }
}
