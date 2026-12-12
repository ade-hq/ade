// What «Ждёт вас» reads from an approval (control.md 5.3): which ones still
// wait, in what order, and which card offers the second button of 5.4.
import type { Common_ControlApproval } from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.control.waiting;

/** Pending approvals, the newest first; of one project when it is named. */
export function pendingApprovals(
  approvals: readonly Common_ControlApproval[],
  projectId?: string,
): Common_ControlApproval[] {
  return approvals
    .filter(
      (approval) =>
        approval.state === "pending" &&
        (projectId === undefined || approval.project_id === projectId),
    )
    .sort(
      (a, b) =>
        (a.created_at < b.created_at
          ? 1
          : a.created_at > b.created_at
            ? -1
            : 0) || (a.id < b.id ? -1 : 1),
    );
}

/**
 * The consent «Разрешать в этом проекте» gives (control.md 5.4): only for
 * `overage_account`, in the approval's project, for the account it resolved.
 */
export function overageConsent(
  approval: Common_ControlApproval,
): { projectId: string; accountId: string } | null {
  const accountId = approval.subject.terms.account_id;
  if (
    !approval.reasons.includes("overage_account") ||
    !approval.project_id ||
    !accountId
  )
    return null;
  return { projectId: approval.project_id, accountId };
}

/** Whole minutes since an approval came, shown as «5 мин. назад». */
export function minutesSince(iso: string, now: number = Date.now()): number {
  return Math.max(0, Math.floor((now - new Date(iso).getTime()) / 60_000));
}

/** Who asks: the role, the named session, or the command line. */
export function approvalWho(approval: Common_ControlApproval): string {
  const { requester } = approval;
  if (requester.kind === "role") return requester.title;
  return requester.session ? text.session(requester.session) : text.cli;
}

/** What for, in the owner's words; an operation without words keeps its name. */
export function approvalWhat(approval: Common_ControlApproval): string {
  const { subject } = approval;
  const role = subject.role_title ?? subject.role_key ?? text.agent;
  return text.what[approval.op]?.(role) ?? approval.op;
}

export function approvalWhy(approval: Common_ControlApproval): string {
  return text.why(approval.reasons.map((reason) => text.reasons[reason]));
}
