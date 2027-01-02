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
  Common_ProjectCreationFailure,
  Common_ProjectCreationNext,
  Common_ProjectCreationStepName,
  Common_ProjectCreationRef,
  Common_Error,
} from "../ipc/wire.generated";
import {
  labelsOf,
  leftToPerson,
  leftWithStart,
  needsAntigravityChargeAnswer,
  type LeftToPerson,
  type PassedOver,
} from "../accounts/extra-charges";
import { refusedCeiling } from "../accounts/unmeasured";
import { describeError, reasonText } from "../core/errors";
import { byHandText, planRefusal } from "../core/holds";
import { choiceReason } from "../core/launch-account";
import { modelName } from "../clients/model-name";
import { introductions } from "../i18n/introductions/en";
import { strings } from "../strings";
import { firstMessage } from "../team/first-message";
import { roleAreaNames, roleAreas, type RoleArea } from "../team/team-source";
import type { AddedRole, AgentKey, Draft } from "./draft";
import { folderFor } from "./folder";

const text = strings.wizard.core;

/** The single agent's title, as the single-agent start form sets it. */
export function singleTitle(client: Common_AccountClient): string {
  return client === "codex"
    ? strings.accounts.clients.codex
    : roleTitle("agent");
}

const isArea = (key: string): key is RoleArea =>
  (roleAreas as readonly string[]).includes(key);

/**
 * A role's title by its key: the plan's title when the plan is known, else
 * the fixed roles' and the areas' names; an unknown key reads as itself.
 */
export function roleTitle(
  key: string,
  plan?: Pick<Common_ProjectCreatePlan, "roles"> | null,
): string {
  const planned = plan?.roles.find((role) => role.key === key);
  if (planned) return planned.title;
  if (key === "pm") return strings.wizard.agents.pm;
  if (key === "lead") return strings.wizard.agents.development;
  if (key === "agent") return "Agent";
  const area = key.replace(/-\d+$/, "");
  return isArea(area) ? roleAreaNames[area] || key : key;
}

/** The chosen title, falling back to the area for older drafts. */
export function addedTitle(role: Pick<AddedRole, "area" | "name">): string {
  return role.name.trim() || roleAreaNames[role.area];
}

/** Names Windows reserves in every folder, refused as keys on every OS. */
const deviceNames = new Set([
  "con",
  "prn",
  "aux",
  "nul",
  ...[1, 2, 3, 4, 5, 6, 7, 8, 9].flatMap((n) => [`com${n}`, `lpt${n}`]),
]);

/**
 * A key the core takes on every platform (platform `check_slug`): lowercase
 * Latin letters, digits and `-`, 1 to 64 characters, no `-` at either end,
 * and no Windows device name.
 */
export function validKey(key: string): boolean {
  return (
    /^[a-z0-9-]{1,64}$/.test(key) &&
    !key.startsWith("-") &&
    !key.endsWith("-") &&
    !deviceNames.has(key)
  );
}

/**
 * The keys of the added roles (projects.md 1): the area, or for "Other" the
 * folder name of its title, or `role-<n>` when that is empty or no valid key
 * (a title in another script, or `Aux`, a Windows device name); a key
 * already taken in the list gets `-2`, `-3`.
 */
export function addedKeys(added: readonly AddedRole[]): string[] {
  const taken = new Set<string>(["pm", "lead"]);
  return added.map((role, index) => {
    const named = role.area === "other" ? folderFor(role.name) : role.area;
    const base = validKey(named) ? named : `role-${index + 1}`;
    let key = base;
    for (let suffix = 2; taken.has(key); suffix++) key = `${base}-${suffix}`;
    taken.add(key);
    return key;
  });
}

/**
 * The introduction the single agent starts from (projects.md 1.2). Without
 * role control it leaves out the `ade` commands, which such a core refuses.
 */
export function agentIntroduction(control: boolean): string {
  const { agent, agentPlain } = introductions;
  return control ? agent : agentPlain;
}

/** The single agent's introduction; the core refuses a blank one. */
function ownIntroduction(prompt: string | null, control: boolean) {
  const own = (prompt ?? agentIntroduction(control)).trim();
  return own ? { introduction: own } : {};
}

/**
 * The answers as `project.plan` and `project.create` take them (projects.md 1);
 * `control` says whether the core offers role control, `accounts` which
 * accounts there are now, once they are known.
 */
export function draftArgs(
  draft: Draft,
  control: boolean,
  accounts?: readonly Pick<Common_Account, "id">[],
): Common_ProjectCreateDraftArgs {
  // An account removed since it was chosen: its row says "By launch order" again.
  const chosen = (id: string) =>
    id && (!accounts || accounts.some((account) => account.id === id))
      ? { account_id: id }
      : {};
  const role = (key: AgentKey, title: string, start: "now" | "later") => {
    const pick = draft.agents[key];
    const model = pick.model.trim();
    return {
      key,
      title,
      client: pick.client,
      ...(pick.local
        ? { local: pick.local }
        : {
            ...(model ? { model } : {}),
            ...(pick.effort ? { effort: pick.effort } : {}),
            ...chosen(pick.account),
          }),
      start,
      ...(key === "agent"
        ? ownIntroduction(pick.prompt, control)
        : firstMessage(key, pick.prompt, control)),
    };
  };
  const keys = addedKeys(draft.added);
  const firstStart = draft.deferStart ? "later" : "now";
  const added = draft.added.map((choice, index) => {
    const model = choice.pick.model.trim();
    return {
      key: keys[index] ?? `role-${index + 1}`,
      title: addedTitle(choice),
      client: choice.pick.client,
      ...(choice.pick.local
        ? { local: choice.pick.local }
        : {
            ...(model ? { model } : {}),
            ...(choice.pick.effort ? { effort: choice.pick.effort } : {}),
            ...chosen(choice.pick.account),
          }),
      start: "later" as const,
      standing: { area: choice.area, reason: choice.reason },
      ...firstMessage(choice.introduction, choice.pick.prompt, control),
    };
  });
  return {
    name: draft.title.trim(),
    key: draft.folder,
    code:
      draft.code === "new"
        ? { kind: "new" }
        : draft.code === "clone"
          ? { kind: "clone", url: draft.cloneUrl.trim() }
          : { kind: "folder", path: draft.source.trim() },
    agent_mode: draft.mode,
    roles:
      draft.mode === "single"
        ? [role("agent", singleTitle(draft.agents.agent.client), firstStart)]
        : [
            role("pm", strings.wizard.agents.pm, firstStart),
            role("lead", strings.wizard.agents.development, "later"),
            ...added,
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

/** "Claude Code, Claude Opus, Worker" for a role line. */
export function roleDetail(
  role: Common_ProjectCreatePlanRole,
  accounts: readonly Common_Account[],
  showStart = true,
): string {
  const model =
    modelName(role.model ?? "") ||
    (role.client === "open_code2" ? undefined : text.write.modelDefault);
  const line = [
    strings.accounts.clients[role.client],
    ...(role.local
      ? [
          strings.terminal.single.local.source,
          role.local.model,
          role.local.address,
        ]
      : [
          ...(model ? [model] : []),
          role.account_id
            ? accountName(accounts, role.account_id)
            : text.write.accountAtStart,
        ]),
    ...(role.start === "later"
      ? [text.waits]
      : showStart
        ? [text.startsNow]
        : []),
  ].join(", ");
  return [
    line,
    ...(role.standing
      ? [text.standing(text.reasons[role.standing.reason])]
      : []),
    ...(role.prompt_sha256 ? [text.firstPrompt] : []),
  ].join("; ");
}

const shortCommit = (head: string) => head.slice(0, 7);

/**
 * The repository a `folder` plan registers, as the plan approves it
 * (projects.md 2.1): its branch and HEAD, or a detached or unborn HEAD.
 */
export function repositoryLine(plan: Common_ProjectCreatePlan): string | null {
  if (plan.kind !== "folder" || !plan.repository) return null;
  const head = plan.repository.head;
  if (!head)
    return plan.branch
      ? text.repository.unborn(plan.branch)
      : text.repository.empty;
  return plan.branch
    ? text.repository.branch(plan.branch, shortCommit(head))
    : text.repository.detached(shortCommit(head));
}

/**
 * What a changed plan changes against the approved one (projects.md 6): the
 * target and what is there, the repository's branch and HEAD, the identity
 * and each role's account.
 */
export function planChanges(
  before: Common_ProjectCreatePlan,
  after: Common_ProjectCreatePlan,
  accounts: readonly Common_Account[],
): string[] {
  const lines: string[] = [];
  const change = (what: string, from: string, to: string) => {
    if (from !== to) lines.push(text.changes.line(what, from, to));
  };
  change(text.changes.target, before.target.display, after.target.display);
  change(
    text.changes.found,
    text.changes.foundKind[before.found],
    text.changes.foundKind[after.found],
  );
  lines.push(...repositoryChanges(before, after));
  const who = (plan: Common_ProjectCreatePlan) =>
    plan.identity ? `${plan.identity.name} <${plan.identity.email}>` : "";
  change(text.changes.identity, who(before), who(after));
  for (const role of after.roles) {
    const earlier = before.roles.find((item) => item.key === role.key);
    if (!earlier) continue;
    change(
      text.changes.account(role.title),
      earlier.local
        ? roleDetail(earlier, accounts, false)
        : accountName(accounts, earlier.account_id),
      role.local
        ? roleDetail(role, accounts, false)
        : accountName(accounts, role.account_id),
    );
  }
  return lines;
}

/**
 * What moved in an existing repository between two plans: its branch and
 * HEAD (projects.md 7.1). A new repository's own first commit is no change.
 */
export function repositoryChanges(
  before: Common_ProjectCreatePlan,
  after: Common_ProjectCreatePlan,
): string[] {
  if (before.kind !== "folder" && after.kind !== "folder") return [];
  const lines: string[] = [];
  const change = (what: string, from: string, to: string) => {
    if (from !== to) lines.push(text.changes.line(what, from, to));
  };
  change(
    text.changes.branch,
    before.branch ?? text.changes.noBranch,
    after.branch ?? text.changes.noBranch,
  );
  const head = (plan: Common_ProjectCreatePlan) =>
    plan.repository?.head
      ? shortCommit(plan.repository.head)
      : text.changes.noCommit;
  change(text.changes.head, head(before), head(after));
  return lines;
}

/** One write of the plan in words (projects.md 2.1). */
export function writeLine(
  write: Common_ProjectCreateWrite,
  plan: Common_ProjectCreatePlan,
  accounts: readonly Common_Account[],
  showStart = true,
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
          : undefined,
      );
    case "clone":
      return text.write.clone(plan.clone_url, path);
    case "register":
      return plan.kind === "folder"
        ? text.write.registerFolder(path)
        : text.write.register;
    case "role":
      return text.write.role(
        title,
        role ? roleDetail(role, accounts, showStart) : text.launchOrder,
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

export function isGitConfigProblem(
  problem: Common_ProjectCreateProblem,
): boolean {
  return (
    problem.code === "git_failed" &&
    problem.details.reason === "git_config_unreadable"
  );
}

/** Why the accounts that the new project will work on start nobody (projects.md 2.1). */
const listRefusal = ({
  code,
  details,
}: Pick<Common_ProjectCreateProblem, "code" | "details">) =>
  Array.isArray(details.candidates) ? planRefusal(code, details) : undefined;

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null;

/** The accounts that the refusal weighed, each with the first reason against it. */
const passedOver = ({
  details,
}: Pick<Common_ProjectCreateProblem, "details">): PassedOver[] =>
  (Array.isArray(details.candidates) ? (details.candidates as unknown[]) : [])
    .filter(isRecord)
    .map(({ account_id, reasons }) => ({
      account_id,
      reason: Array.isArray(reasons) ? (reasons as unknown[])[0] : undefined,
    }));

/** The accounts that adehq leaves to the person (accounts.md 3.4). */
export const leftProblem = (
  problem: Common_ProjectCreateProblem,
  client: Common_AccountClient,
  accounts: readonly Common_Account[],
): LeftToPerson | undefined =>
  listRefusal(problem)
    ? leftToPerson(passedOver(problem), client, accounts)
    : undefined;

/** The plan can ask for the missing answer in the existing charges dialog. */
export const uncheckedChargeProblem = (
  problem: Common_ProjectCreateProblem,
  client: Common_AccountClient,
  accounts: readonly Common_Account[],
) =>
  Boolean(listRefusal(problem)) &&
  needsAntigravityChargeAnswer(passedOver(problem), client, accounts);

/** A problem of the plan in words (projects.md 2.2 check 3). `role`: the one it is about. */
export function problemText(
  problem: Common_ProjectCreateProblem,
  accounts: readonly Common_Account[] = [],
  role?: Pick<Common_ProjectCreatePlanRole, "title" | "client">,
): string {
  const { code, details } = problem;
  const reason = detailString(details, "reason");
  const refusal = role && listRefusal(problem);
  const left = role && leftProblem(problem, role.client, accounts);
  if (left) return leftWithStart(labelsOf(left));
  if (role && uncheckedChargeProblem(problem, role.client, accounts))
    return strings.accounts.extraCharges.unchecked;
  if (refusal) {
    const line =
      refusal.cause === "limits"
        ? text.problem.listFull(role.title)
        : text.problem.listNone(
            role.title,
            strings.accounts.clients[role.client],
          );
    const byHand = byHandText(details, accounts);
    return byHand ? `${line} ${byHand}` : line;
  }
  if (details.what === "local_role")
    return reasonText(code, details) ?? strings.terminal.single.local.server;
  if (code === "invalid_argument" && problem.pointer === "/key")
    return text.problem.key(reason ?? strings.wizard.name.errors.folder);
  if (code === "invalid_argument" && problem.pointer === "/code/url")
    return text.problem.cloneUrl;
  if (isGitConfigProblem(problem)) {
    const file = detailString(details, "file");
    const line = typeof details.line === "number" ? details.line : undefined;
    return text.problem.gitConfig(file, line);
  }
  if (code === "no_account") {
    if (reason === "no_default") return strings.core.noDefaultAccount;
    const client = detailString(details, "client");
    if (client && client in strings.accounts.clients)
      return text.problem.noAccount(
        strings.accounts.clients[client as Common_AccountClient],
      );
  }
  const ceiling = refusedCeiling(code, details, accounts);
  if (ceiling) return ceiling;
  if (code === "account_unusable" && reason)
    return (
      strings.core.unusable[reason] ?? strings.core.errors.account_unusable!
    );
  const known = strings.core.errors[code] ?? strings.core.unknownError(code);
  const path = detailString(details, "path");
  return path ? `${known}: ${path}` : known;
}

/** What a client lacks before a role can start on it (ADE-664). */
export type SetupNeed = "account" | "sign_in" | "install" | "accounts";

/** The button that solves it in the wizard. */
export function setupLabel(need: SetupNeed): string {
  switch (need) {
    case "account":
      return text.setup.add;
    case "sign_in":
      return strings.accounts.signInButton;
    case "install":
      return strings.accounts.installClient.button;
    case "accounts":
      return text.setup.open;
  }
}

/** Where the wizard sends the owner to fix a problem. */
export type ProblemAction =
  | { kind: "step"; step: "name" | "code" | "agents" }
  /** Solved here: the client's accounts open under the problem. */
  | { kind: "setup"; client: Common_AccountClient; need: SetupNeed }
  /** The step "Agents" with this role's settings open. */
  | { kind: "agent"; role: string }
  | { kind: "open_project"; projectId: string; register: boolean }
  | { kind: "open_as_folder"; path: string };

type PlannedRole = Pick<Common_ProjectCreatePlanRole, "key" | "client">;

/** What the role's client lacks, by the core's refusal (accounts.md 6.4). */
export function setupNeed(
  problem: Pick<Common_ProjectCreateProblem, "code" | "details">,
): SetupNeed | null {
  const reason = detailString(problem.details, "reason");
  switch (problem.code) {
    case "client_not_installed":
      return "install";
    case "no_account":
      return reason === "no_default" ? "accounts" : "account";
    case "account_unusable":
      if (reason === "client_not_installed") return "install";
      if (reason === "signed_out" || reason === "expired") return "sign_in";
      // Your own OpenCode folder starts nothing: only another account does.
      return reason === "own_home" ? "account" : "accounts";
    default:
      return null;
  }
}

/** The role a problem is about: the plan names it by its place in the list. */
export function problemRole<Role extends PlannedRole>(
  problem: Common_ProjectCreateProblem,
  roles: readonly Role[],
): Role | undefined {
  const place = /^\/roles\/(\d+)\//.exec(problem.pointer ?? "")?.[1];
  return place === undefined ? undefined : roles[Number(place)];
}

/** Only problems about starting a role can be resolved by deferring starts. */
export function canDeferStarts(
  plan: Pick<Common_ProjectCreatePlan, "problems" | "roles">,
): boolean {
  return (
    plan.problems.length > 0 &&
    plan.problems.every(
      (problem) =>
        setupNeed(problem) !== null &&
        problem.pointer?.endsWith("/account_id") &&
        problemRole(problem, plan.roles)?.start === "now",
    )
  );
}

/** A role that needs no new account: the accounts are full until then, or one is the person's. */
export interface FullList {
  /** Absent for the project's one agent. */
  title?: string;
  until?: string;
  charged?: true;
}

export function fullList(
  plan: Pick<Common_ProjectCreatePlan, "problems" | "roles">,
  accounts: readonly Common_Account[] = [],
): FullList | null {
  const named = ({ key, title }: { key: string; title: string }) =>
    key === "agent" ? {} : { title };
  for (const problem of plan.problems) {
    const role = problemRole(problem, plan.roles);
    const refusal = listRefusal(problem);
    if (role && leftProblem(problem, role.client, accounts))
      return { ...named(role), charged: true };
    if (role && refusal?.cause === "limits")
      return {
        ...named(role),
        ...(refusal.until ? { until: refusal.until } : {}),
      };
  }
  return null;
}

/** What to do about a start that was put off. */
export function deferHint(full: FullList | null): string {
  if (!full) return text.deferStart.hint;
  return full.charged
    ? text.deferStart.hintCharged(full.title)
    : text.deferStart.hintFull(full.title, full.until);
}

/**
 * The accounts a person can name for a role that the project's own list does
 * not start. One of the list says why it cannot now, a paid one that it is.
 */
export function accountsToName(
  problem: Common_ProjectCreateProblem,
  client: Common_AccountClient,
  accounts: readonly Common_Account[],
): { value: string; label: string; hint?: string }[] {
  if (!listRefusal(problem)) return [];
  const rows = (problem.details.candidates as unknown[]).filter(isRecord);
  const left = leftProblem(problem, client, accounts);
  return accounts
    .filter((account) => account.client === client)
    .map((account) => {
      const row = rows.find((each) => each.account_id === account.id);
      const [reason] = Array.isArray(row?.reasons) ? row.reasons : [];
      const hint = [
        ...(account.kind === "subscription"
          ? []
          : [strings.accounts.kind[account.kind]]),
        ...(left?.charged.includes(account)
          ? [strings.accounts.extraCharges.mark]
          : reason && !left?.token.includes(account)
            ? [choiceReason(reason, row?.until, client)]
            : []),
      ].join(", ");
      return {
        value: account.id,
        label: account.label,
        ...(hint ? { hint } : {}),
      };
    });
}

/** The clients whose accounts or program stop the plan (ADE-664). */
export function clientsToSetUp(
  plan: Pick<Common_ProjectCreatePlan, "problems" | "roles">,
): Common_AccountClient[] {
  const clients = plan.problems.flatMap((problem) => {
    const role = setupNeed(problem) && problemRole(problem, plan.roles);
    return role ? [role.client] : [];
  });
  return [...new Set(clients)];
}

/** An account a start can use as it is: nobody has to sign in any more. */
export const signedIn = (account: Common_Account) =>
  account.sign_in.state === "signed_in" ||
  account.sign_in.state === "configured";

/**
 * Nothing is left to set up for the client: it no longer stops the plan, and
 * each role that starts on it now has an account that is signed in. An
 * account nobody has checked yet starts too, but its sign-in is still open.
 */
export function isSetUp(
  plan: Pick<Common_ProjectCreatePlan, "problems" | "roles">,
  client: Common_AccountClient,
  accounts: readonly Common_Account[],
): boolean {
  return (
    !clientsToSetUp(plan).includes(client) &&
    plan.roles
      .filter((role) => role.client === client && role.start === "now")
      .every((role) =>
        accounts.some(
          (account) => account.id === role.account_id && signedIn(account),
        ),
      )
  );
}

export function problemActions(
  problem: Common_ProjectCreateProblem,
  roles: readonly PlannedRole[],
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
          step:
            problem.pointer === "/code/url"
              ? "code"
              : problem.pointer?.startsWith("/roles")
                ? "agents"
                : "name",
        },
      ];
    case "path_outside_root":
    case "path_not_found":
    case "not_a_repository":
    case "not_main_worktree":
      return [{ kind: "step", step: "code" }];
    case "no_account":
    case "account_unusable":
    case "client_not_installed": {
      const role = problemRole(problem, roles);
      const need = setupNeed(problem);
      return role && need
        ? [
            { kind: "setup", client: role.client, need },
            { kind: "agent", role: role.key },
          ]
        : [{ kind: "step", step: "agents" }];
    }
    default:
      return [];
  }
}

/** The step's name in the progress list (projects.md 8). */
export function stepName(
  step: Common_ProjectCreationStepName,
  mode: "single" | "team",
  kind?: Common_ProjectCreation["kind"],
): string {
  if (step === "start")
    return mode === "single" ? text.steps.startAgent : text.steps.startPm;
  if (step === "repository" && kind === "clone") return text.steps.clone;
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
      state: plan.roles.some((role) => role.start === "now")
        ? "pending"
        : "skipped",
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
  if (failure.step === "repository" && creation.kind === "clone")
    return text.failed.clone;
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
export function failureText(
  error: Common_Error,
  accounts: readonly Common_Account[] = [],
): string {
  const ceiling = refusedCeiling(error.code, error.details, accounts);
  if (ceiling) return ceiling;
  const reason = error.details.reason;
  if (
    (error.code === "git_failed" &&
      (reason === "clone_auth_required" || reason === "clone_timeout")) ||
    (error.code === "timeout" && error.details.phase === "clone")
  )
    return text.cloneInTerminal;
  const unusable =
    error.code === "account_unusable" && typeof reason === "string"
      ? strings.core.unusable[reason]
      : undefined;
  return unusable ?? describeError(error).text;
}

/**
 * The mark of a registered project whose creation is not done (projects.md
 * 7.2): the failed step's line when the creation is known and failed, as
 * "PM" has not started for its start, else the step the project names.
 */
export function unfinishedLine(
  ref: Common_ProjectCreationRef,
  mode: Common_ProjectCreation["agent_mode"],
  creation: Common_ProjectCreation | undefined,
): string {
  const failed = creation?.state === "failed" ? failedLine(creation) : null;
  return failed ?? text.unfinished(stepName(ref.step, mode));
}

/**
 * The buttons a failure offers (projects.md 7.2): the `next` actions the
 * wizard has, and "Retry" after a sign-in or a client install. Those
 * are fixed in Settings, and a continue then re-plans the remaining start.
 */
export function failureActions(
  failure: Common_ProjectCreationFailure,
): Common_ProjectCreationNext[] {
  const shown = failure.next.filter((next) => text.next[next] !== undefined);
  const fixedElsewhere = failure.next.some(
    (next) => next === "sign_in" || next === "install_client",
  );
  return fixedElsewhere && !shown.includes("retry")
    ? [...shown, "retry"]
    : shown;
}

/** The role whose start failed, which "Choose account" changes (projects.md 7.3). */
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
  const step = stepName(current, creation.agent_mode, creation.kind);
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
