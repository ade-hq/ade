import type {
  Common_TaskKind,
  Common_UsageOutcomesAvailable,
} from "../ipc/wire.generated";
import type { ModelRow } from "../usage/usage-source";

const kinds: readonly Common_TaskKind[] = [
  "implementation",
  "critical",
  "design",
  "research",
  "routine",
];

export function demoModelOutcomes(
  models: readonly ModelRow[],
  worst: boolean,
): { models: ModelRow[]; outcomes: Common_UsageOutcomesAvailable } {
  let credited = 0;
  const rows = models.map((model, index) => {
    if (model.model === null) return model;
    const closed = index % 3 === 2 ? 9 : worst ? 123_456 + index : 10 + index;
    const known = Math.floor((closed * (index % 3 === 1 ? 70 : 90)) / 100);
    const passed = Math.floor((known * (index % 3 === 0 ? 90 : 75)) / 100);
    const tasks: NonNullable<ModelRow["tasks"]> = {
      closed,
      known_first_review: known,
      passed_first_review: passed,
      sent_back: known - passed,
      reopened: Math.floor(closed / 5),
      regressions: Math.floor(closed / 10),
      counted_tokens_per_task: index % 3 === 1 ? null : model.counted_tokens,
      rating:
        closed < 10
          ? "too_few"
          : known * 100 < closed * 80
            ? "low_coverage"
            : "shown",
    };
    credited += closed;
    return {
      ...model,
      tasks,
      task_kinds: [
        {
          ...tasks,
          kind: kinds[Math.floor(index / 3) % kinds.length] ?? "implementation",
        },
      ],
    };
  });
  const mixed = credited ? 2 : 0;
  const unattributed = credited ? 1 : 0;
  return {
    models: rows,
    outcomes: {
      state: "available",
      closed: credited + mixed + unattributed,
      mixed,
      unattributed,
      min_tasks: 10,
      min_coverage_percent: 80,
    },
  };
}
