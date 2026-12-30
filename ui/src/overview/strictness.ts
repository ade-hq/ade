// What the row «Строгость» says (docs/contracts/strictness.md 2 to 5): the
// steps with their descriptions, which of them cannot be chosen and why, and
// the one line of the closed row.
import type { ErrorTexts } from "../core/errors";
import { CoreError } from "../ipc/client";
import type {
  Common_AdapterBinding,
  Common_AdapterRole,
  Common_AccountClient,
  Common_Strictness,
  Common_StrictnessPlace,
  Common_StrictnessStep,
  Common_Terminal,
  Common_strictness_get_result,
} from "../ipc/wire.generated";
import type { DropdownOption } from "../shell/Dropdown";
import { shownRoleTitle } from "../team/role-titles";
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

/** The header says what is wrong, where the project step applies, and who chose it. */
export function strictnessSummary(
  read: Common_strictness_get_result,
  alone = false,
  hasGit = true,
): string {
  const warning = lostPlaces(read, alone).length ? text.lostShort : undefined;
  const scope =
    !alone && hasGit
      ? text.branchScope(
          read.places.filter(({ branch }) => branch !== null).length,
        )
      : undefined;
  const project = projectPlace(read);
  const choice = project
    ? whoChose(project.strictness, true)
    : text.notChosenText;
  return [warning, scope, choice].filter(Boolean).join(" · ");
}

type NoticeRole = Pick<Common_AdapterRole, "id" | "title" | "client"> &
  Partial<Pick<Common_AdapterRole, "state" | "removed_at" | "legacy_title">>;

type NoticeBinding = Pick<
  Common_AdapterBinding,
  "role_id" | "client" | "state" | "notes"
> & {
  session: Pick<Common_AdapterBinding["session"], "id" | "verification">;
};

interface NoticeTerminal {
  state: Common_Terminal["state"];
  agent?: NoticeBinding;
}

function claudeDeliveryBlocked({ session, notes }: NoticeBinding) {
  return (
    session.verification === "unverified" ||
    notes.includes("hooks_disabled") ||
    notes.includes("unsupported_version")
  );
}

/** The binding can prove prompt delivery for interactive Claude Code. Codex prompt-hook trust is not exposed here. */
function hearsWithPrompt(agent: NoticeBinding) {
  return (
    agent.client === "claude_code" &&
    Boolean(agent.session.id) &&
    agent.session.verification === "verified" &&
    !agent.notes.includes("managed_dialogue") &&
    !claudeDeliveryBlocked(agent)
  );
}

const needsRestart: ReadonlySet<Common_AccountClient> = new Set([
  "qwen_code",
  "open_code2",
  "antigravity",
]);

/** Names agents whose pending change matters in the opened card. */
export function unreadLine(
  unread: readonly string[],
  roles: readonly NoticeRole[],
  alone: boolean,
  terminals: readonly NoticeTerminal[] = [],
): string | null {
  const working: string[] = [];
  const waiting: string[] = [];
  for (const id of unread) {
    const role = roles.find((role) => role.id === id);
    if (!role || role.removed_at) continue;
    const tab = terminals.find((tab) => tab.agent?.role_id === id);
    if (tab && tab.state !== "running" && tab.state !== "starting") continue;
    const agent = tab?.agent;
    const state = agent?.state ?? role.state;
    if (state === "ended") continue;
    const client = agent?.client ?? role.client;
    const claudeNeedsRestart =
      agent?.client === "claude_code" && claudeDeliveryBlocked(agent);
    const title = shownRoleTitle(role);
    if (alone && (needsRestart.has(client) || claudeNeedsRestart)) {
      return state === "never_started" ? null : text.changeAfterRestart(title);
    }
    if (state === "running" || state === "waiting_approval") {
      working.push(title);
    } else if (
      state !== "waiting_input" ||
      tab?.state !== "running" ||
      !agent ||
      !hearsWithPrompt(agent)
    ) {
      waiting.push(title);
    }
  }
  const lines = [];
  if (working.length)
    lines.push(text.changeAfterTurn(working.join(", "), working.length));
  if (waiting.length)
    lines.push(text.changeWhenWorking(waiting.join(", "), waiting.length));
  return lines.length ? lines.join(" ") : null;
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
