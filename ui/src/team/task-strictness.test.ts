// The own step of a task on its page and in the list (strictness.md 3 and 4).
// A person who sets a small fix to Fast must still see that `main` waits for
// its checks, and must not be offered a step the project cannot hold.
import { describe, expect, test } from "vitest";
import type {
  Common_StrictnessValues,
  Common_TaskCiChecks,
  Common_TaskStrictnessChoice,
  Common_TaskStrictnessPicker,
  Common_TaskSummary,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  checksNamed,
  choiceLabel,
  choiceLine,
  choiceOf,
  choiceOptions,
  destinationLine,
  losesData,
  ownStepChip,
  sourceLine,
  taskStrictness,
} from "./task-strictness";

const text = strings.team.task.strictness;
const { steps } = strings.control.waiting.strictness;
const all: Common_TaskCiChecks = { mode: "all" };
const none: Common_TaskCiChecks = { mode: "none" };
const named: Common_TaskCiChecks = {
  mode: "required",
  required: [{ check: "gate" }, { check: "quick" }],
};

const values = {
  draft: { tests: "none", review: "none", rounds: 1, care: "go", ci: "skip" },
  fast: {
    tests: "none",
    review: "session",
    rounds: 1,
    care: "look",
    ci: "skip",
  },
  usual: {
    tests: "own_change",
    review: "session",
    rounds: 2,
    care: "ask",
    ci: "project",
  },
  careful: {
    tests: "own_change",
    review: "vendor",
    rounds: 2,
    care: "plan",
    ci: "all",
  },
} satisfies Record<string, Common_StrictnessValues>;

/** A task for `main`, which waits for every check, in a project at Usual with one maker. */
const picker: Common_TaskStrictnessPicker = {
  destination: "main",
  choices: [
    {
      step: null,
      counts: "usual",
      source: "project",
      values: values.usual,
      rounds: 2,
      checks: all,
    },
    {
      step: "draft",
      counts: "draft",
      source: "task",
      values: values.draft,
      rounds: 1,
      checks: all,
      destination_checks: all,
    },
    {
      step: "fast",
      counts: "fast",
      source: "task",
      values: values.fast,
      rounds: 1,
      checks: all,
      destination_checks: all,
    },
    {
      step: "usual",
      counts: "usual",
      source: "task",
      values: values.usual,
      rounds: 2,
      checks: all,
    },
    {
      step: "careful",
      counts: "careful",
      source: "task",
      values: values.careful,
      rounds: 2,
      checks: all,
      unavailable: "one_maker",
    },
  ],
};

const choice = (step: Common_TaskStrictnessChoice["step"]) => {
  const found = picker.choices.find((choice) => choice.step === step);
  if (!found) throw new Error("no such choice");
  return found;
};

describe("the step of a task", () => {
  test("the chip of a list row stands only for a step saved for the task", () => {
    const held = (source: "task" | "parent" | "branch" | "project" | "mixed") =>
      ownStepChip({ counts: { step: "fast", source } });
    expect(held("task")).toEqual({
      label: steps.fast,
      hint: text.source.task,
    });
    for (const source of ["parent", "branch", "project", "mixed"] as const)
      expect(held(source), source).toBeNull();
    expect(ownStepChip(undefined)).toBeNull();
    expect(ownStepChip({})).toBeNull();
  });

  test("the page and the row read the same step and source from the task", () => {
    const summary = {
      strictness: {
        step: "fast",
        source: "parent",
        values: values.fast,
        by: { kind: "owner" },
        at: "2026-12-12T03:10:00.000Z",
      },
      destination_checks: all,
    } as Common_TaskSummary;
    const row = taskStrictness(summary);
    const page = taskStrictness(summary, picker);
    expect(row?.counts).toEqual({ step: "fast", source: "parent" });
    expect(page?.counts).toEqual(row?.counts);
    expect(page?.destinationChecks).toEqual(all);
    expect(page?.picker).toBe(picker);
    expect(sourceLine("parent")).toBe(text.source.parent);
    // A task that no step counts for, in the list: nothing to show.
    expect(taskStrictness({} as Common_TaskSummary)).toBeUndefined();
  });

  test("the line about the branch stands only where the branch adds checks", () => {
    expect(destinationLine("main", all)).toBe(
      text.destination("main", text.ci),
    );
    expect(destinationLine("main", named)).toBe(
      text.destination("main", "gate, quick"),
    );
    // It names only the checks there are.
    expect(checksNamed(named)).toBe("gate, quick");
    expect(checksNamed(all)).toBe(text.ci);
    expect(checksNamed(none)).toBeNull();
    expect(destinationLine("main", undefined)).toBeNull();
    expect(destinationLine("main", none)).toBeNull();
    expect(destinationLine(undefined, all)).toBeNull();
  });
});

describe("the picker of a task's step", () => {
  const options = choiceOptions(picker, strings.core.oneMaker.refused);

  test("inheritance comes first, then the steps by their names", () => {
    expect(options.map(({ value }) => value)).toEqual([
      "inherit",
      "draft",
      "fast",
      "usual",
      "careful",
    ]);
    expect(options[0]?.label).toBe(
      text.inherited(text.inherit.project, steps.usual),
    );
    expect(choiceLabel(choice("fast"))).toBe(steps.fast);
    expect(choiceOf(picker, "inherit")).toBe(choice(null));
    expect(choiceOf(picker, "careful")).toBe(choice("careful"));
  });

  test("the lost-data line stands over Draft and Fast and over nothing else", () => {
    const grouped = options.filter(({ group }) => group !== undefined);
    expect(grouped.map(({ value }) => value)).toEqual(["draft", "fast"]);
    for (const { group } of grouped)
      expect(group).toBe(strings.overview.strictness.loose);
    expect(losesData(choice("draft"))).toBe(true);
    expect(losesData(choice("fast"))).toBe(true);
    expect(losesData(choice("usual"))).toBe(false);
    // Inheritance warns by the step it gives.
    expect(losesData(choice(null))).toBe(false);
    expect(losesData({ ...choice(null), counts: "fast" })).toBe(true);
  });

  test("a step the project cannot hold is closed with its reason", () => {
    const closed = options.filter(({ disabled }) => disabled);
    expect(closed.map(({ value }) => value)).toEqual(["careful"]);
    expect(closed[0]?.hint).toContain(strings.core.oneMaker.refused);
    // With a second maker it opens, and says only what it gives.
    const open = choiceOptions(
      {
        ...picker,
        choices: picker.choices.map((choice) => ({
          ...choice,
          unavailable: undefined,
        })),
      },
      strings.core.oneMaker.refused,
    );
    expect(open.some(({ disabled }) => disabled)).toBe(false);
    expect(open[4]?.hint).toBe(choiceLine(choice("careful")));
  });

  test("each choice says what it gives by the settings of the task", () => {
    // Fast skips CI itself, and `main` still waits for it.
    expect(choiceLine(choice("fast"))).toBe(
      [text.tests.none, text.review.session(text.rounds(1)), text.waitsCi].join(
        " ",
      ),
    );
    expect(choiceLine(choice("draft"))).toBe(
      [text.tests.none, text.review.none, text.waitsCi].join(" "),
    );
    expect(choiceLine(choice("careful"))).toBe(
      [
        text.tests.own_change,
        text.review.vendor(text.rounds(2)),
        text.waitsCi,
      ].join(" "),
    );
    // On a branch without checks the same step waits for none.
    expect(choiceLine({ ...choice("fast"), checks: none })).toBe(
      [text.tests.none, text.review.session(text.rounds(1)), text.noCi].join(
        " ",
      ),
    );
    expect(options[2]?.hint).toBe(choiceLine(choice("fast")));
    // A project without a step gives the task none.
    expect(choiceLine({ step: null, rounds: 2, checks: none } as const)).toBe(
      text.noStep,
    );
  });
});
