// The one line of an agent's tab about how it came to its account (docs/contracts/pick.md, "What
// the agent's tab says"): a switch that failed, the slowdown that sent it here, or the last switch.
// Under it stands the line about another model, when ADE went on with one by itself.
import { modelName } from "../clients/model-name";
import type { Result } from "../ipc/wire";
import { strings } from "../strings";

const text = strings.accounts.plan;
type Shown = Pick<Result<"account.plan.preview">, "active" | "outcome">;
type Name = (accountId: string) => string;

/** Why the agent is not on the account the plan would have taken, while that still holds. */
function slowdownLine(
  { active, outcome }: Shown,
  name: Name,
  now: number,
): string | undefined {
  const slowed = active?.slowed_from;
  if (!active || !slowed || slowed.account_id === active.account_id)
    return undefined;
  // The agent left another account last, so the switch is what the person sees.
  if (outcome && outcome.from_account_id !== slowed.account_id)
    return undefined;
  const until = slowed.until ?? undefined;
  if (until && Date.parse(until) <= now) return undefined;
  return slowed.reason === "claude_reserve"
    ? text.claudeReserve
    : text.slowedFrom(name(active.account_id), name(slowed.account_id), until);
}

function failedLine({
  failure,
  transition,
}: NonNullable<Shown["outcome"]>): string {
  const role = strings.terminal.role;
  if (failure === "rolled_back") return role.moveRolledBack;
  if (failure === "old_lost") return role.moveOldLost;
  return transition === "handover" ? text.handoverFailed : role.moveFailed;
}

export function switchLine(
  shown: Shown,
  name: Name,
  now: number,
  /** A blocked move stands in the tab, and its list names each slowed account. */
  blocked: boolean,
): string | undefined {
  const { outcome } = shown;
  if (outcome && !outcome.done) return failedLine(outcome);
  const slowed = blocked ? undefined : slowdownLine(shown, name, now);
  if (slowed || !outcome) return slowed;
  if (outcome.early_return) return text.returnedEarly;
  const [to, from] = [outcome.to_account_id, outcome.from_account_id].map(
    (id) => (id ? name(id) : text.unavailable),
  ) as [string, string];
  return outcome.share_percent === null
    ? text.switched(to, from)
    : text.switchedShare(to, from, outcome.share_percent);
}

/** The model that ADE went on with by itself, and why it left the old one, when the core knows. */
export function modelLine({
  outcome,
}: Pick<Shown, "outcome">): string | undefined {
  const model = outcome?.done ? outcome.model : undefined;
  if (!model) return undefined;
  // A newer core can have a reason without words here. The models are said without it.
  const reason = model.reason && text.modelReasons[model.reason];
  return text.modelChanged(modelName(model.from), modelName(model.to), reason);
}
