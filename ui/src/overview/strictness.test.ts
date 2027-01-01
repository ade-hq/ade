// What the row «Строгость» says (strictness.md 2 to 5): which steps can be
// chosen, what stands above the loose ones, and what comes first in the one
// line of the closed row.
import { describe, expect, test } from "vitest";
import type {
  Common_AccountClient,
  Common_StrictnessPlace,
  Common_StrictnessStep,
  Common_strictness_get_result,
} from "../ipc/wire.generated";
import { CoreError } from "../ipc/client";
import { describeError } from "../core/errors";
import { strings } from "../strings";
import {
  branchRefusal,
  describeStep,
  lostPlaces,
  placeStep,
  stepOptions,
  strictnessSummary,
  unreadLine,
  type StepFacts,
} from "./strictness";

const text = strings.overview.strictness;
const { steps } = strings.control.waiting.strictness;

const two: StepFacts = { makers: ["anthropic", "openai"], alone: false };
const one: StepFacts = { makers: ["anthropic"], alone: false };

const place = (
  branch: string | null,
  step: Common_StrictnessStep,
  by: "owner" | "core" = "owner",
  one_maker = false,
): Common_StrictnessPlace => ({
  branch,
  strictness: { step, by: { kind: by }, at: "2026-12-24T15:48:00.000Z" },
  one_maker,
});

describe("the list of steps", () => {
  const open = (options: ReturnType<typeof stepOptions>) =>
    options.filter(({ disabled }) => !disabled).map(({ value }) => value);

  test("the warning stands over Draft and Fast and over no other", () => {
    const warned = stepOptions("usual", two)
      .filter(({ group }) => group === text.loose)
      .map(({ value }) => value);
    expect(warned).toEqual(["draft", "fast"]);
  });

  // Event: a person with two accounts of one provider chooses Careful, and no
  // merge passes any more.
  test("with models of one provider Careful and Maximum are closed and say why", () => {
    expect(open(stepOptions("usual", two))).toEqual([
      "draft",
      "fast",
      "usual",
      "careful",
      "maximum",
    ]);
    const options = stepOptions("usual", one);
    expect(open(options)).toEqual(["draft", "fast", "usual"]);
    const hint = (step: Common_StrictnessStep) =>
      options.find(({ value }) => value === step)?.hint;
    expect(hint("careful")).toContain(strings.core.oneMaker.refused);
    expect(hint("careful")).toContain(text.onlyMaker("Anthropic"));
    expect(hint("maximum")).toContain(strings.core.oneMaker.refused);
    expect(hint("maximum")).toContain(text.onlyMaker("Anthropic"));
    expect(hint("usual")).toBe(text.short.usualOneMaker);
  });

  test("a branch can go back to the project's step, and own settings show only where they stand", () => {
    const branch = stepOptions(undefined, two, { step: "usual" });
    expect(branch.slice(0, 2)).toMatchObject([
      { value: "", label: text.choose, disabled: true },
      { value: "project", label: text.asProject(steps.usual) },
    ]);
    const values = (step: Common_StrictnessStep) =>
      stepOptions(step, two).map(({ value }) => value);
    expect(values("usual")).not.toContain("own");
    expect(values("own")).toContain("own");
  });

  test("a project with one agent is told of no reviewer", () => {
    const alone = { ...two, alone: true };
    for (const step of ["draft", "fast", "usual", "careful"] as const)
      expect(describeStep(step, alone, "long")).toBe(text.alone[step]);
  });
});

describe("the closed row", () => {
  const read = (
    places: Common_StrictnessPlace[],
    unread?: string[],
  ): Common_strictness_get_result => ({
    places,
    makers: ["anthropic"],
    ...(unread ? { unread } : {}),
  });

  test("what is wrong comes before who chose", () => {
    const lost = place("try", "careful", "owner", true);
    const project = place(null, "usual", "core");
    expect(strictnessSummary(read([project, lost], ["a"]))).toBe(
      `${text.lostShort} · ${text.branchScope(1)} · ${text.fromStartShort}`,
    );
    expect(
      strictnessSummary(read([project, place("try", "draft")], ["a", "b"])),
    ).toBe(`${text.branchScope(1)} · ${text.fromStartShort}`);
    expect(strictnessSummary(read([project, place("try", "draft")]))).toBe(
      `${text.branchScope(1)} · ${text.fromStartShort}`,
    );
    expect(strictnessSummary(read([project]))).toBe(
      `${text.branchScope(0)} · ${text.fromStartShort}`,
    );
    expect(strictnessSummary(read([]))).toBe(
      `${text.branchScope(0)} · ${text.notChosenText}`,
    );
    expect(
      strictnessSummary(read([project, place("try", "draft")]), false, false),
    ).toBe(text.fromStartShort);
  });
});

describe("a place whose second provider is gone", () => {
  const read: Common_strictness_get_result = {
    places: [
      place(null, "careful", "owner", true),
      place("try", "careful", "owner", true),
      place("shop", "usual"),
    ],
    makers: ["anthropic"],
  };

  test("it is named with its branch, and none in a project with one agent", () => {
    expect(lostPlaces(read).map(placeStep)).toEqual([
      steps.careful,
      strings.control.waiting.strictness.what("try", steps.careful),
    ]);
    // Nothing is reviewed or merged there, so nothing has stopped.
    expect(lostPlaces(read, true)).toEqual([]);
    const project = read.places[0]!;
    expect(strictnessSummary(read, true)).toBe(
      text.chosenShort(project.strictness.at),
    );
  });
});

describe("who has not heard of a change", () => {
  const role = (
    id: string,
    title: string,
    client: Common_AccountClient = "claude_code",
  ) => ({ id, title, client });
  const team = [role("a", "Lead"), role("b", "Dev"), role("c", "Review")];

  test("three roles are named and the others counted", () => {
    expect(unreadLine([], team, false)).toBeNull();
    expect(unreadLine(["a"], team, false)).toBe(
      text.changeWhenWorking("Lead", 1),
    );
    expect(unreadLine(["a", "b", "c", "gone"], team, false)).toBe(
      text.changeWhenWorking("Lead, Dev, Review", 3),
    );
  });

  // Event: the person presses Draft in a project with one agent on OpenCode,
  // and nothing wakes it (strictness.md 5).
  test("the one agent of a client that is told nothing is the person's to tell", () => {
    for (const client of ["qwen_code", "open_code2", "antigravity"] as const) {
      const agent = [role("a", "Agent", client)];
      expect(unreadLine(["a"], agent, true)).toBe(
        text.changeAfterRestart("Agent"),
      );
      // In a team it hears after its turn.
      expect(unreadLine(["a"], agent, false)).toBe(
        text.changeWhenWorking("Agent", 1),
      );
    }
    expect(unreadLine(["a"], [role("a", "Agent", "codex")], true)).toBe(
      text.changeWhenWorking("Agent", 1),
    );
  });
});

test("a refused branch is named, and a silent Git is no missing branch", () => {
  const refused = (code: string, details: Record<string, unknown>) =>
    describeError(
      new CoreError({
        code: code as "not_found",
        message: "The core's words",
        retryable: false,
        admitted: false,
        details,
      }),
      false,
      branchRefusal("try"),
    ).text;
  expect(refused("not_found", { kind: "branch", id: "try" })).toBe(
    text.noBranch("try"),
  );
  expect(refused("unavailable", { dependency: "git" })).toBe(
    text.gitSilent("try"),
  );
  // Beside a listed branch nobody typed a name that could be checked.
  const said = (typed: boolean) =>
    branchRefusal("try", typed)("not_found", { kind: "branch" });
  expect(said(false)).toBe(text.noBranch("try"));
  expect(said(true)).toBe(text.noTypedBranch("try"));
  expect(refused("not_found", { kind: "project" })).not.toBe(
    text.noBranch("try"),
  );
});
