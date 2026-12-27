type Mode = "plain" | "late-terminal" | "double-limits";

export type PlanTrace = {
  mode: Mode;
  events: Record<string, unknown>[];
  caller?: { reader: string; why: string };
  releaseTerminal?: () => void;
};

export function planTrace() {
  return (
    globalThis as typeof globalThis & {
      __adePlanTrace?: PlanTrace;
    }
  ).__adePlanTrace;
}

export function recordPlan(
  event: string,
  fields: Record<string, unknown> = {},
) {
  planTrace()?.events.push({
    at: Math.round(performance.now()),
    event,
    tab: document
      .querySelector('.project-tabs [aria-selected="true"]')
      ?.textContent?.trim(),
    ...fields,
  });
}

export function fromPlanReader<T>(
  reader: string,
  why: string,
  read: () => T,
): T {
  const trace = planTrace();
  if (!trace) return read();
  const previous = trace.caller;
  trace.caller = { reader, why };
  try {
    return read();
  } finally {
    trace.caller = previous;
  }
}
