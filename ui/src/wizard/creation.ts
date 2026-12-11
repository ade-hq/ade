// What the wizard sends and shows on the real core (projects.md 1, 2, 8): the
// answers as `project.plan` arguments, and the plan's writes, problems and a
// creation's steps as the owner reads them.
import type {
  Common_Account,
  Common_AccountClient,
  Common_ProjectCreateDraftArgs,
  Common_ProjectCreatePlan,
  Common_ProjectCreatePlanRole,
  Common_ProjectCreateProblem,
  Common_ProjectCreateWrite,
  Common_ProjectCreation,
  Common_ProjectCreationStep,
  Common_ProjectCreationStepName,
  Common_ProjectCreationRef,
  Common_Error,
} from "../ipc/wire.generated";
import { describeError } from "../core/errors";
import { strings } from "../strings";
import type { AgentKey, Draft } from "./draft";

const text = strings.wizard.core;

/** The single agent's title, as the single-agent start form sets it. */
export function singleTitle(client: Common_AccountClient): string {
  return client === "codex"
    ? strings.accounts.clients.codex
    : strings.terminal.role.title;
}

/** A role's title by its key; an unknown key reads as itself. */
export function roleTitle(key: string): string {
  if (key === "pm") return strings.wizard.agents.pm;
  if (key === "lead") return strings.wizard.agents.development;
  if (key === "agent") return strings.terminal.role.title;
  return key;
}

/** The answers as `project.plan` and `project.create` take them (projects.md 1). */
export function draftArgs(draft: Draft): Common_ProjectCreateDraftArgs {
  const role = (key: AgentKey, title: string, start: "now" | "later") => {
    const pick = draft.agents[key];
    const model = pick.model.trim();
    return {
      key,
      title,
      client: pick.client,
      ...(model ? { model } : {}),
      ...(pick.account ? { account_id: pick.account } : {}),
      start,
    };
  };
  return {
    name: draft.title.trim(),
    key: draft.folder,
    code:
      draft.code === "new"
        ? { kind: "new" }
        : { kind: "folder", path: draft.source.trim() },
    agent_mode: draft.mode,
    roles:
      draft.mode === "single"
        ? [role("agent", singleTitle(draft.agents.agent.client), "now")]
        : [
            role("pm", strings.wizard.agents.pm, "now"),
            role("lead", strings.wizard.agents.development, "later"),
          ],
  };
}

function accountName(
  accounts: readonly Common_Account[],
  id: string | null,
): string {
  if (!id) return text.launchOrder;
  return accounts.find((account) => account.id === id)?.label ?? id;
}

/** «Claude Code, opus, Рабочий» for a role line. */
export function roleDetail(
  role: Common_ProjectCreatePlanRole,
  accounts: readonly Common_Account[],
): string {
  return [
    strings.accounts.clients[role.client],
    role.model ?? text.modelDefault,
    accountName(accounts, role.account_id),
    role.start === "now" ? text.startsNow : text.waits,
  ].join(", ");
}

/** One write of the plan in words (projects.md 2.1). */
export function writeLine(
  write: Common_ProjectCreateWrite,
  plan: Common_ProjectCreatePlan,
  accounts: readonly Common_Account[],
): string {
  const path = write.path ?? plan.target.display;
  const role = plan.roles.find((item) => item.key === write.key);
  const title = role?.title ?? roleTitle(write.key ?? "");
  switch (write.what) {
    case "root":
      return text.write.root(path);
    case "dir":
      return plan.found === "empty_dir"
        ? text.write.takeEmpty(path)
        : text.write.dir(path);
    case "git_init":
      return text.write.git_init;
    case "commit":
      return text.write.commit(
        plan.identity
          ? `${plan.identity.name} <${plan.identity.email}>`
          : "adehq",
      );
    case "register":
      return plan.kind === "folder"
        ? text.write.registerFolder(path)
        : text.write.register;
    case "role":
      return text.write.role(
        title,
        role ? roleDetail(role, accounts) : text.launchOrder,
      );
    case "start":
      return text.write.start(title);
  }
}

function detailString(
  details: Record<string, unknown>,
  name: string,
): string | null {
  const value = details[name];
  return typeof value === "string" ? value : null;
}

/** A problem of the plan in words (projects.md 2.2 check 3). */
export function problemText(problem: Common_ProjectCreateProblem): string {
  const { code, details } = problem;
  const reason = detailString(details, "reason");
  if (code === "invalid_argument" && problem.pointer === "/key")
    return text.problem.key(reason ?? strings.wizard.name.errors.folder);
  if (code === "no_account") {
    const client = detailString(details, "client");
    if (client && client in strings.accounts.clients)
      return text.problem.noAccount(
        strings.accounts.clients[client as Common_AccountClient],
      );
  }
  if (code === "account_unusable" && reason)
    return (
      strings.core.unusable[reason] ?? strings.core.errors.account_unusable!
    );
  const known = strings.core.errors[code] ?? strings.core.unknownError(code);
  const path = detailString(details, "path");
  return path ? `${known}: ${path}` : known;
}

/** Where the wizard sends the owner to fix a problem. */
export type ProblemAction =
  | { kind: "step"; step: "name" | "code" | "agents" }
  | { kind: "open_project"; projectId: string; register: boolean }
  | { kind: "open_as_folder"; path: string };

export function problemActions(
  problem: Common_ProjectCreateProblem,
): ProblemAction[] {
  const { code, details } = problem;
  const projectId = detailString(details, "project_id");
  const path = detailString(details, "path");
  switch (code) {
    case "registered_before":
      return projectId
        ? [{ kind: "open_project", projectId, register: true }]
        : [];
    case "already_exists":
      return projectId
        ? [{ kind: "open_project", projectId, register: false }]
        : [];
    case "folder_not_empty":
      return [
        { kind: "step", step: "name" },
        ...(path ? [{ kind: "open_as_folder" as const, path }] : []),
      ];
    case "project_key_taken":
    case "folder_taken":
    case "creation_in_progress":
      return [{ kind: "step", step: "name" }];
    case "invalid_argument":
      return [
        {
          kind: "step",
          step: problem.pointer?.startsWith("/roles") ? "agents" : "name",
        },
      ];
    case "path_outside_root":
    case "path_not_found":
    case "not_a_repository":
    case "not_main_worktree":
      return [{ kind: "step", step: "code" }];
    case "no_account":
    case "account_unusable":
    case "client_not_installed":
      return [{ kind: "step", step: "agents" }];
    default:
      return [];
  }
}

/** The step's name in the progress list (projects.md 8). */
export function stepName(
  step: Common_ProjectCreationStepName,
  mode: "single" | "team",
): string {
  if (step === "start")
    return mode === "single" ? text.steps.startAgent : text.steps.startPm;
  return text.steps[step];
}

/** The steps before the core's first word on a new creation: all waiting. */
export function plannedSteps(
  plan: Common_ProjectCreatePlan,
): Common_ProjectCreationStep[] {
  const skipped = plan.kind === "folder";
  return [
    { step: "folder", state: skipped ? "skipped" : "pending" },
    { step: "repository", state: skipped ? "skipped" : "pending" },
    { step: "register", state: "pending" },
    {
      step: "roles",
      state: "pending",
      items: plan.roles.map((role) => ({ key: role.key, state: "pending" })),
    },
    {
      step: "start",
      state: "pending",
      items: plan.roles
        .filter((role) => role.start === "now")
        .map((role) => ({ key: role.key, state: "pending" })),
    },
  ];
}

/** The line a failed step shows (projects.md 7.2). */
export function failedLine(creation: Common_ProjectCreation): string | null {
  const failure = creation.failure;
  if (!failure) return null;
  if (failure.step !== "start") return text.failed[failure.step];
  const item = creation.steps
    .find((step) => step.step === "start")
    ?.items?.find((each) => each.state !== "started");
  return text.failed.start(
    roleTitle(item?.key ?? (creation.agent_mode === "single" ? "agent" : "pm")),
  );
}

/**
 * A failed step's error in words (projects.md 7.2): an unusable account names
 * its reason, signed out or expired, as the accounts screens do.
 */
export function failureText(error: Common_Error): string {
  const reason = error.details.reason;
  const unusable =
    error.code === "account_unusable" && typeof reason === "string"
      ? strings.core.unusable[reason]
      : undefined;
  return unusable ?? describeError(error).text;
}

/**
 * The mark of a registered project whose creation is not done (projects.md
 * 7.2): the failed step's line when the creation is known and failed, as
 * «ПМ» не запущен for its start, else the step the project names.
 */
export function unfinishedLine(
  ref: Common_ProjectCreationRef,
  mode: Common_ProjectCreation["agent_mode"],
  creation: Common_ProjectCreation | undefined,
): string {
  const failed = creation?.state === "failed" ? failedLine(creation) : null;
  return failed ?? text.unfinished(stepName(ref.step, mode));
}

/** The role whose start failed, which «Выбрать аккаунт» changes (projects.md 7.3). */
export function failedStart(creation: Common_ProjectCreation): string | null {
  const items =
    creation.steps.find((step) => step.step === "start")?.items ?? [];
  return (
    items.find((item) => item.state === "failed")?.key ??
    items.find((item) => item.state === "pending")?.key ??
    null
  );
}

/** The Projects row's state line for a creation. */
export function creationLine(creation: Common_ProjectCreation): string {
  const current =
    creation.failure?.step ??
    creation.steps.find((step) => step.state === "running")?.step ??
    creation.steps.find((step) => step.state === "pending")?.step ??
    "start";
  const step = stepName(current, creation.agent_mode);
  switch (creation.state) {
    case "failed":
      return text.row.failed(step);
    case "cancelling":
      return text.row.cancelling;
    case "cancelled":
      return text.row.cancelled;
    default:
      return text.row.running(step);
  }
}
