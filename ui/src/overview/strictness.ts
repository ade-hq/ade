// What the row «Строгость» says (docs/contracts/strictness.md 2 to 5): the
// steps with their descriptions, which of them cannot be chosen and why, and
// the one line of the closed row.
import type { ErrorTexts } from "../core/errors";
import { CoreError } from "../ipc/client";
import type {
  Common_AccountClient,
  Common_Strictness,
  Common_StrictnessPlace,
  Common_StrictnessStep,
  Common_strictness_get_result,
} from "../ipc/wire.generated";
import type { DropdownOption } from "../shell/Dropdown";
import { strings } from "../strings";

const text = strings.overview.strictness;
const { steps, what } = strings.control.waiting.strictness;

export type NamedStep = Exclude<Common_StrictnessStep, "own">;

const namedSteps: readonly NamedStep[] = [
  "draft",
  "fast",
  "usual",
  "careful",
  "maximum",
];

/** What a list of steps goes by beside the step itself. */
export interface StepFacts {
  makers: Common_strictness_get_result["makers"];
  /** The project has one agent, so nobody reviews its work. */
  alone: boolean;
}

/** `""`: nothing is chosen yet. `project`: a branch goes by the project's. */
export type StepChoice = Common_StrictnessStep | "project" | "";

export const stepName = (step: Common_StrictnessStep | undefined): string =>
  step ? steps[step] : text.notChosen;

export function describeStep(
  step: Common_StrictnessStep,
  facts: StepFacts,
  length: "short" | "long",
): string {
  if (facts.alone) return text.alone[step];
  const words = text[length];
  return step === "usual" && facts.makers.length < 2
    ? words.usualOneMaker
    : words[step];
}

/** Why no step with a review by another maker can be chosen here; null when one can. */
export function needsMaker(facts: StepFacts): string | null {
  if (facts.makers.length > 1) return null;
  const reason = facts.alone
    ? text.needsMakerAlone
    : strings.core.oneMaker.refused;
  const [only] = facts.makers;
  return only
    ? `${reason}.\n${text.onlyMaker(strings.team.task.maker[only])}`
    : `${reason}.`;
}

/** The warning stands over the steps it is about, so it is read before the press. */
export function stepOptions(
  current: Common_StrictnessStep | undefined,
  facts: StepFacts,
  /** For a branch: the project's step, which the first choice goes back to. */
  project?: { step: Common_StrictnessStep | undefined },
): DropdownOption<StepChoice>[] {
  const missing = needsMaker(facts);
  const options: DropdownOption<StepChoice>[] = namedSteps.map((step) => {
    const why =
      step === "maximum" ? text.soon : step === "careful" ? missing : null;
    const described = describeStep(step, facts, "short");
    return {
      value: step,
      label: steps[step],
      group: step === "draft" || step === "fast" ? text.loose : undefined,
      hint: why ? `${described}\n${why}` : described,
      disabled: why !== null,
    };
  });
  if (current === "own")
    options.push({
      value: "own",
      label: steps.own,
      hint: describeStep("own", facts, "short"),
    });
  if (project)
    options.unshift({
      value: "project",
      label: text.asProject(stepName(project.step)),
    });
  if (!current)
    options.unshift({
      value: "",
      label: project ? text.choose : text.notChosen,
      disabled: true,
    });
  return options;
}

export const projectPlace = (
  read: Common_strictness_get_result,
): Common_StrictnessPlace | undefined =>
  read.places.find(({ branch }) => branch === null);

/**
 * The places whose tasks nobody can review now, so none is merged. A project
 * with one agent has neither a review nor a merge, so none there.
 */
export const lostPlaces = (
  read: Common_strictness_get_result,
  alone = false,
): Common_StrictnessPlace[] =>
  alone ? [] : read.places.filter((place) => place.one_maker);

/** A place's step, for a line that names the project already. */
export const placeStep = ({
  branch,
  strictness,
}: Common_StrictnessPlace): string => {
  const step = stepName(strictness.step);
  return branch === null ? step : what(branch, step);
};

export function whoChose(
  { by, at }: Common_Strictness,
  brief = false,
): string | undefined {
  if (by.kind === "owner")
    return brief ? text.chosenShort(at) : text.chosen(at);
  if (by.kind === "core") return brief ? text.fromStartShort : text.fromStart;
  return undefined;
}

/** The closed row has one line: what is wrong first, who chose it last. */
export function strictnessSummary(
  read: Common_strictness_get_result,
  alone = false,
): string {
  if (lostPlaces(read, alone).length) return text.lostShort;
  const unread = read.unread?.length ?? 0;
  if (unread) return text.unreadShort(unread);
  const branches = read.places.filter(({ branch }) => branch !== null).length;
  if (branches) return text.ownBranches(branches);
  const project = projectPlace(read);
  if (!project) return text.notChosenText;
  return whoChose(project.strictness, true) ?? "";
}

/** How many roles the line of the opened row names. */
const namedRoles = 3;

/** Clients that bring the one agent of a project nothing before it starts again (5). */
const hearsAtStart: ReadonlySet<Common_AccountClient> = new Set([
  "qwen_code",
  "open_code2",
  "antigravity",
]);

/** Who works by the step from before the change; null when everybody has heard. */
export function unreadLine(
  unread: readonly string[],
  roles: readonly {
    id: string;
    title: string;
    client: Common_AccountClient;
  }[],
  alone: boolean,
): string | null {
  if (!unread.length) return null;
  const known = unread.flatMap(
    (id) => roles.find((role) => role.id === id) ?? [],
  );
  if (alone && known[0] && hearsAtStart.has(known[0].client))
    return text.unreadAgent;
  const names = known.slice(0, namedRoles).map(({ title }) => title);
  const rest = unread.length - names.length;
  const said = names.join(", ");
  const who = !said
    ? strings.number(rest)
    : rest
      ? text.unreadMore(said, rest)
      : said;
  return text.unread(who, unread.length);
}

const lacksBranch: (...refusal: Parameters<ErrorTexts>) => boolean = (
  code,
  details,
) => code === "not_found" && details.kind === "branch";

/**
 * The branch is gone. The core takes its step away when it is asked for the
 * steps (strictness.md 3), so whoever shows them reads them again, and says
 * the refusal only where the branch is still listed.
 */
export const isBranchGone = (cause: unknown) =>
  cause instanceof CoreError && lacksBranch(cause.code, cause.payload.details);

/**
 * What a refused press on a branch's step says (tasks.md 7.5). Only a name
 * that the person typed is theirs to check.
 */
export const branchRefusal =
  (branch: string | null, typed = false): ErrorTexts =>
  (code, details) => {
    if (branch === null) return undefined;
    if (lacksBranch(code, details))
      return typed ? text.noTypedBranch(branch) : text.noBranch(branch);
    if (code === "unavailable" && details.dependency === "git")
      return text.gitSilent(branch);
    return undefined;
  };
