// A probe, never merged: what the header did before ADE-665. Any error is no answer at all, and the
// answer before it is gone.
export interface PageRead<T> {
  of: string;
  value?: T;
  failed?: unknown;
}

export function createPageRead<T>() {
  return async (
    of: string,
    ask: (() => Promise<T>) | null | undefined,
  ): Promise<PageRead<T>> => {
    if (!ask) return { of };
    try {
      return { of, value: await ask() };
    } catch {
      return { of };
    }
  };
}
