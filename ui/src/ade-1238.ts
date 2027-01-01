// ADE-1238, the measurement branch only, never for main. What the measuring
// case switches off in the page, and the time the page spent building the two
// blocks it asks about. A page that nobody measures builds everything.
type Probe = {
  /** The rows of the Worktree tab are built only while the tab is shown. */
  lazyRows?: boolean;
  /** The options of a dropdown are built only while it is open. */
  lazyOptions?: boolean;
  rowsMs: number;
  rows: number;
  optionsMs: number;
  options: number;
};

const holder = globalThis as { ADE_1238?: Probe };

export const probe: Probe = (holder.ADE_1238 ??= {
  rowsMs: 0,
  rows: 0,
  optionsMs: 0,
  options: 0,
});

/** Builds one row or option and counts the time of its building. */
export function timed<T>(kind: "rows" | "options", build: () => T): T {
  const began = performance.now();
  try {
    return build();
  } finally {
    probe[`${kind}Ms`] += performance.now() - began;
    probe[kind]++;
  }
}
