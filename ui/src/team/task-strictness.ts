// The own step of a task (docs/contracts/strictness.md 3 and 4): where the
// step that counts comes from, what each choice of its picker gives, and the
// line about the checks of the branch the task is merged into.
import type {
  Common_StrictnessStep,
  Common_TaskCiChecks,
  Common_TaskStrictnessChoice,
  Common_TaskStrictnessPicker,
  Common_TaskSummary,
} from "../ipc/wire.generated";
import type { DropdownOption } from "../shell/Dropdown";
import { strings } from "../strings";

const text = strings.team.task.strictness;
const { steps } = strings.control.waiting.strictness;

export type StepSource = NonNullable<Common_TaskStrictnessChoice["source"]>;
export type NamedStep = Exclude<Common_StrictnessStep, "own">;
/** `inherit`: the task holds no step of its own. */
export type PickerChoice = NamedStep | "inherit";

/** What a task page and a list row know of the task's step. */
export interface TaskStrictness {
  /** The step that counts; absent when none does. */
  counts?: { step: Common_StrictnessStep; source: StepSource };
  /** The checks that only the branch the task is merged into asks for. */
  destinationChecks?: Common_TaskCiChecks;
  /** Read with the whole task, and only while it is open. */
  picker?: Common_TaskStrictnessPicker;
}

export function taskStrictness(
  summary: Common_TaskSummary,
  picker?: Common_TaskStrictnessPicker,
): TaskStrictness | undefined {
  const held = summary.strictness;
  if (!held && !picker) return undefined;
  return {
    counts: held ? { step: held.step, source: held.source } : undefined,
    destinationChecks: summary.destination_checks,
    picker,
  };
}

export const stepLabel = (step: Common_StrictnessStep): string => steps[step];

export const sourceLine = (source: StepSource): string => text.source[source];

/** The chip of a list row: only a step saved for the task itself. */
export function ownStepChip(
  held: TaskStrictness | null | undefined,
): { label: string; hint: string } | null {
  const counts = held?.counts;
  return counts?.source === "task"
    ? { label: steps[counts.step], hint: text.source.task }
    : null;
}

/** The checks by name: CI for all of a commit, else the ones the project names. */
export function checksNamed(checks: Common_TaskCiChecks): string | null {
  if ("required" in checks)
    return checks.required.map(({ check }) => check).join(", ");
  return checks.mode === "all" ? text.ci : null;
}

/** Null while the branch adds no checks to those of the step. */
export function destinationLine(
  branch: string | undefined,
  checks: Common_TaskCiChecks | undefined,
): string | null {
  const named = checks && checksNamed(checks);
  return branch && named ? text.destination(branch, named) : null;
}

/** Agents there stop asking about money and data. */
export const losesData = (choice: Common_TaskStrictnessChoice): boolean =>
  choice.counts === "draft" || choice.counts === "fast";

/** One line about a choice, from what it gives this task. */
export function choiceLine(choice: Common_TaskStrictnessChoice): string {
  const values = choice.values;
  if (!values) return text.noStep;
  const review =
    values.review === "none"
      ? text.review.none
      : text.review[values.review](text.rounds(choice.rounds));
  const ci = choice.checks.mode === "none" ? text.noCi : text.waitsCi;
  return [text.tests[values.tests], review, ci].join(" ");
}

const inheritLabel = (choice: Common_TaskStrictnessChoice): string =>
  text.inherited(
    text.inherit[
      choice.source && choice.source !== "task" ? choice.source : "project"
    ],
    choice.counts ? steps[choice.counts] : text.none,
  );

export const choiceLabel = (choice: Common_TaskStrictnessChoice): string =>
  choice.step === null ? inheritLabel(choice) : steps[choice.step];

export const choiceOf = (
  picker: Common_TaskStrictnessPicker,
  picked: PickerChoice,
): Common_TaskStrictnessChoice | undefined =>
  picker.choices.find(({ step }) => (step ?? "inherit") === picked);

/** Inheritance first; the warning stands over the two steps it is about. */
export function choiceOptions(
  picker: Common_TaskStrictnessPicker,
  /** Why a step that needs a second maker cannot be chosen. */
  oneMaker: string,
): DropdownOption<PickerChoice>[] {
  return picker.choices.flatMap((choice): DropdownOption<PickerChoice>[] => {
    const line = choiceLine(choice);
    if (choice.step === null)
      return [{ value: "inherit", label: inheritLabel(choice), hint: line }];
    if (choice.step === "own") return [];
    const why = choice.unavailable ? oneMaker : null;
    return [
      {
        value: choice.step,
        label: steps[choice.step],
        group:
          choice.step === "draft" || choice.step === "fast"
            ? strings.overview.strictness.loose
            : undefined,
        hint: why ? `${line}\n${why}.` : line,
        disabled: why !== null,
      },
    ];
  });
}
