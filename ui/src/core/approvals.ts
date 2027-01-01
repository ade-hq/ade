// What «Ждёт вас» reads from an approval (control.md 5.3): which ones still
// wait, in what order, and which card offers the second button of 5.4.
import { lastSegment } from "../format";
import type { ControlAccount } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import type {
  Common_ControlApproval,
  Common_strictness_get_result,
} from "../ipc/wire.generated";
import { needsMaker } from "../overview/strictness";
import { strings } from "../strings";
import { checksNamed, sourceLine } from "../team/task-strictness";
import { lacksMaker, type ErrorTexts } from "./errors";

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
 * `overage_account`, in the approval's project, for the account it resolved. It
 * says nothing of who pays, so where nobody knows that it would end no question.
 */
export function overageConsent(
  approval: Common_ControlApproval,
): { projectId: string; accountId: string } | null {
  const accountId = approval.subject.terms.account_id;
  if (
    !approval.reasons.includes("overage_account") ||
    approval.reasons.includes("payer_unknown") ||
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

/** The step a PM proposes for a branch or a task, in words (strictness.md 4). */
export function proposedStep(approval: Common_ControlApproval): {
  branch: string;
  now: string;
  next: string;
  /** Agents there stop asking about money and data. */
  loose: boolean;
  /** The task whose own step it is, with the checks its merge still waits for. */
  task?: { key: string; checks: string };
} | null {
  const proposed = approval.subject.terms.strictness;
  if (!proposed) return null;
  const { steps, none, asProject } = text.strictness;
  const { branch, from, before, step, after, task } = proposed;
  if (task) {
    const told = (counts: typeof after, source: typeof task.after_source) =>
      counts
        ? source
          ? `${steps[counts]} · ${sourceLine(source)}`
          : steps[counts]
        : none;
    return {
      branch,
      now: told(before, task.before_source),
      next: told(after, task.after_source),
      loose: after === "draft" || after === "fast",
      task: {
        key: task.key,
        checks: checksNamed(task.checks) ?? text.strictness.task.noChecks,
      },
    };
  }
  const project = (counts: typeof after) =>
    asProject(counts ? steps[counts] : none);
  return {
    branch,
    now: from ? steps[from] : before ? project(before) : none,
    next: step ? steps[step] : project(after),
    loose: after === "draft" || after === "fast",
  };
}

/**
 * The agents of a `role.reap` by title: the core lists them by key in the
 * request's text, and a key without a live role stays a key.
 */
export function reapNames(
  listed: string,
  roleTitle: (key: string) => string,
): string[] {
  return listed.split(", ").map(roleTitle);
}

/** A promotion carries a core-written notice instead of a quoted first task. */
export function standingRolePromotion(approval: Common_ControlApproval): {
  role: string;
  task?: string;
} | null {
  const { subject } = approval;
  if (
    approval.op !== "agent.start" ||
    !approval.reasons.includes("standing_role") ||
    subject.terms.set !== "lead" ||
    subject.text_truncated !== undefined
  )
    return null;
  const [notice, task] = subject.text?.split("\n") ?? [];
  if (notice !== "Promote this role to lead.") return null;
  return {
    role: subject.role_title ?? subject.role_key ?? text.agent,
    task: task?.startsWith("Task: ") ? task.slice("Task: ".length) : undefined,
  };
}

/**
 * What for, in the owner's words; an operation without words keeps its name.
 * `roleTitle` names the agents of a `role.reap`, which the core lists by key
 * in the request's text; without it they stay keys.
 */
export function approvalWhat(
  approval: Common_ControlApproval,
  roleTitle: (key: string) => string = (key) => key,
): string {
  const { subject } = approval;
  const promotion = standingRolePromotion(approval);
  if (promotion) return text.promotion.what(promotion.role);
  const proposed = proposedStep(approval);
  if (proposed?.task)
    return text.strictness.task.what(proposed.task.key, proposed.next);
  if (proposed) return text.strictness.what(proposed.branch, proposed.next);
  // A start keeps its own words: the press starts an agent too.
  if (subject.same_maker && approval.op !== "agent.start")
    return text.sameMaker.what(subject.same_maker.key);
  // Two deletions are told apart by their folder; an older core names none.
  if (approval.op === "worktree.remove" && subject.worktree_path)
    return text.removeFolder(lastSegment(subject.worktree_path));
  if (approval.op === "role.reap" && subject.text) {
    const names = reapNames(subject.text, roleTitle);
    return text.reapNamed(
      names.slice(0, 2).join(", "),
      Math.max(names.length - 2, 0),
    );
  }
  const role = subject.role_title ?? subject.role_key ?? text.agent;
  return text.what[approval.op]?.(role) ?? approval.op;
}

export function approvalWhy(approval: Common_ControlApproval): string {
  // What hides the payer is a sentence of its own.
  const others = approval.reasons.filter(
    (reason) => reason !== "payer_unknown",
  );
  const why = text.why(
    others.map((reason) =>
      reason === "strictness" && approval.subject.same_maker
        ? text.sameMaker.why
        : reason === "standing_role" && standingRolePromotion(approval)
          ? text.tags.standing_role
          : text.reasons[reason],
    ),
  );
  if (!approval.reasons.includes("payer_unknown")) return why;
  const payer = approval.subject.terms.paid_elsewhere ?? { kind: "way" };
  const sentence =
    approval.subject.terms.client === "antigravity" &&
    payer.kind === "way" &&
    payer.path === "~/.gemini/config/config.json"
      ? strings.core.antigravityRoute.warning
      : strings.waiting.payer.unknown(payer);
  return why ? `${why}. ${sentence}` : sentence;
}

/** What is said when the branch's step changed while its proposal waited (strictness.md 4). */
export function proposalWithdrawn(
  approval: Common_ControlApproval,
  cause: unknown,
): string | null {
  const proposed = proposedStep(approval);
  return proposed &&
    cause instanceof CoreError &&
    cause.code === "approval_invalid" &&
    cause.payload.details.reason === "terms_changed"
    ? proposed.task
      ? text.strictness.task.withdrawn(proposed.task.key)
      : text.strictness.withdrawn(proposed.branch)
    : null;
}

/**
 * Why a yes to this card is closed before the press (strictness.md 4): the
 * named step proposed for a task asks for a review by another maker, and the
 * project's steps as last read have models of one. The words are the
 * picker's. null: open. A step taken away, a step of a branch and a reading
 * that has not come stay open, and the core decides at the press.
 */
export function taskStepClosed(
  approval: Common_ControlApproval,
  read: Pick<Common_strictness_get_result, "makers"> | undefined,
): string | null {
  const proposed = approval.subject.terms.strictness;
  if (!proposed?.task || !read) return null;
  return proposed.step === "careful" || proposed.step === "maximum"
    ? needsMaker({ makers: read.makers, alone: false })
    : null;
}

/**
 * The project cannot hold the step proposed for a task now, so the core
 * refused the yes and the request still waits (strictness.md 4).
 */
export const taskStepUnavailable = (
  approval: Common_ControlApproval,
  cause: unknown,
): boolean =>
  approval.subject.terms.strictness?.task !== undefined &&
  cause instanceof CoreError &&
  lacksMaker(cause.code, cause.payload.details);

/**
 * control.md 6.2: `conflict` is an approval no longer pending. A step that the
 * project cannot hold now is refused too, and its request still waits.
 */
export const decisionText: ErrorTexts = (code, details) =>
  code === "conflict" && !lacksMaker(code, details) ? text.gone : undefined;

/** The reasons in the closed row: short, since the opened row says them whole. */
export function approvalTags(approval: Common_ControlApproval): string[] {
  return approval.reasons.map((reason) => text.tags[reason]);
}

/**
 * The account as the window knows it now, where its billing or its spending
 * past the plan is no longer what the card shows (control.md 5.2 and 5.4);
 * null while the terms still hold or the account is not known.
 */
export function changedAccount(
  approval: Common_ControlApproval,
  account: ControlAccount | undefined,
): ControlAccount | null {
  const { terms } = approval.subject;
  if (!account) return null;
  const kind = terms.account_kind ?? account.kind;
  const overage = terms.overage ?? account.overage;
  return kind !== account.kind || overage !== account.overage ? account : null;
}
