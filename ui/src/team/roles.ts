// Standing roles the owner adds by hand (ADE-10m): the
// role form's defaults and checks and the forecast it shows before «Да». The
// project's «Агенты» tab and the new-project wizard use this one module, so
// both ask the same and count the same.
import { shownRoleTitle } from "./role-titles";
import { strings } from "../strings";
import { isExhausted } from "./session";
import { roleAreaNames } from "./team-source";
import type {
  Account,
  Agent,
  ClientId,
  RoleArea,
  RoleOptions,
  StandingCost,
  StandingReason,
  StandingRole,
} from "./team-source";

/** The longest role name; the role's folder is named after it. */
export const maxRoleName = 40;
export const maxInstruction = 1000;

/** What the form holds; the role's name is the area's unless it is «Другая». */
export interface RoleDraft {
  area: RoleArea;
  /** The owner's own name, used for «Другая» only. */
  customName: string;
  client: ClientId;
  model: string;
  effort?: string;
  account: string | null;
  reason: StandingReason | null;
  instruction: string;
}

/** A role the form adds, once its checks pass. */
export interface RoleChoice {
  area: RoleArea;
  name: string;
  client: ClientId;
  model: string;
  effort?: string;
  account: string;
  reason: StandingReason;
  instruction: string;
}

/**
 * Week share already promised on each account, beyond its use now: the roles
 * planned in the wizard before this one. Empty on a project, whose accounts
 * already count their running roles.
 */
export type Planned = ReadonlyMap<string, number>;
export const nothingPlanned: Planned = new Map();

export function roleName(
  draft: Pick<RoleDraft, "area" | "customName">,
): string {
  return draft.area === "other"
    ? draft.customName.trim()
    : roleAreaNames[draft.area];
}

const clientOrder: readonly ClientId[] = [
  "claude",
  "codex",
  "antigravity",
  "qwen",
];

/**
 * The model a standing role gets unless the owner picks another: Claude Opus
 * first, otherwise the first model of the first client that offers one.
 */
export function standingModel(
  options: Pick<RoleOptions, "models">,
): { client: ClientId; model: string } | null {
  const opus = options.models.claude.find((model) => /^Opus\b/.test(model));
  if (opus) return { client: "claude", model: opus };
  for (const client of clientOrder) {
    const model = options.models[client][0];
    if (model) return { client, model };
  }
  return null;
}

function weekUsed(account: Account, planned: Planned): number {
  return account.week + (planned.get(account.name) ?? 0);
}

/**
 * The client's account with the most of its week left after what is
 * planned; a spent account only when every one is spent.
 */
export function roomiestAccount(
  options: Pick<RoleOptions, "accounts">,
  client: ClientId,
  planned: Planned,
): string | null {
  const own = options.accounts.filter((account) => account.client === client);
  const open = own.filter((account) => !isExhausted(account));
  const pool = open.length > 0 ? open : own;
  const best = [...pool].sort(
    (a, b) => weekUsed(a, planned) - weekUsed(b, planned),
  )[0];
  return best?.name ?? null;
}

export type Room = "ok" | "tight" | "none" | "unknown";

export interface Forecast {
  account: Account | null;
  cost: StandingCost | null;
  /** Week use of the account with the roles planned before this one. */
  before: number | null;
  /** The same with this role; null while its cost is unknown. */
  after: number | null;
  /**
   * "none": the account is spent or the role would run its week out, so
   * nothing would start; "tight": 80 % of the week or more after the role.
   */
  room: Room;
}

export function costOf(
  options: Pick<RoleOptions, "costs">,
  client: ClientId,
  model: string,
): StandingCost | null {
  return (
    options.costs.find(
      (cost) => cost.client === client && cost.model === model,
    ) ?? null
  );
}

export function forecast(
  options: RoleOptions,
  draft: Pick<RoleDraft, "client" | "model" | "account">,
  planned: Planned,
): Forecast {
  const account =
    options.accounts.find(
      (item) => item.name === draft.account && item.client === draft.client,
    ) ?? null;
  const cost = costOf(options, draft.client, draft.model);
  if (!account)
    return { account, cost, before: null, after: null, room: "none" };
  const before = weekUsed(account, planned);
  const after = cost ? before + cost.weekShare : null;
  const room: Room =
    isExhausted(account) || before >= 100 || (after !== null && after > 100)
      ? "none"
      : after === null
        ? "unknown"
        : after >= 80
          ? "tight"
          : "ok";
  return { account, cost, before, after, room };
}

export type NameProblem = "empty" | "long" | "taken" | "paused";

export interface RoleMember extends Pick<Agent, "name" | "state"> {
  standing?: Pick<StandingRole, "area">;
}

/** Built-in roles have stable areas. Custom names still compare as text. */
export function nameProblem(
  name: string,
  team: readonly RoleMember[],
  area: RoleArea = "other",
): NameProblem | null {
  const trimmed = name.trim();
  if (!trimmed) return "empty";
  if ([...trimmed].length > maxRoleName) return "long";
  const key = trimmed.toLocaleLowerCase(strings.locale);
  const shownKey = shownRoleTitle(trimmed).toLocaleLowerCase(strings.locale);
  const same = team.find((agent) => {
    const existingArea = agent.standing?.area;
    if (area !== "other" && existingArea && existingArea !== "other") {
      return existingArea === area;
    }
    const saved = agent.name.trim();
    return (
      saved.toLocaleLowerCase(strings.locale) === key ||
      shownRoleTitle(saved).toLocaleLowerCase(strings.locale) === shownKey
    );
  });
  if (!same) return null;
  return same.state === "paused" ? "paused" : "taken";
}

export interface FormErrors {
  name: NameProblem | null;
  reason: boolean;
  account: boolean;
}

export function formErrors(
  draft: RoleDraft,
  options: RoleOptions,
  team: readonly RoleMember[],
  planned: Planned,
): FormErrors {
  return {
    name: nameProblem(roleName(draft), team, draft.area),
    reason: draft.reason === null,
    account: forecast(options, draft, planned).room === "none",
  };
}

export function hasErrors(errors: FormErrors): boolean {
  return errors.name !== null || errors.reason || errors.account;
}

/** The form as it opens: the first area, the standing model, the roomiest account. */
export function emptyDraft(options: RoleOptions, planned: Planned): RoleDraft {
  const model = standingModel(options);
  const client = model?.client ?? "claude";
  return {
    area: "design",
    customName: "",
    client,
    model: model?.model ?? "",
    account: roomiestAccount(options, client, planned),
    reason: null,
    instruction: "",
  };
}

/** The checked role, or null while a check fails. */
export function toChoice(
  draft: RoleDraft,
  options: RoleOptions,
  team: readonly RoleMember[],
  planned: Planned,
): RoleChoice | null {
  if (hasErrors(formErrors(draft, options, team, planned))) return null;
  if (draft.reason === null || draft.account === null) return null;
  return {
    area: draft.area,
    name: roleName(draft),
    client: draft.client,
    model: draft.model,
    ...(draft.effort ? { effort: draft.effort } : {}),
    account: draft.account,
    reason: draft.reason,
    instruction: draft.instruction.trim().slice(0, maxInstruction),
  };
}

/** Week share each account gets from the given roles, for the next form. */
export function plannedShares(
  options: Pick<RoleOptions, "costs">,
  roles: readonly Pick<RoleChoice, "client" | "model" | "account">[],
): Planned {
  const shares = new Map<string, number>();
  for (const role of roles) {
    const cost = costOf(options, role.client, role.model);
    if (cost)
      shares.set(
        role.account,
        (shares.get(role.account) ?? 0) + cost.weekShare,
      );
  }
  return shares;
}
