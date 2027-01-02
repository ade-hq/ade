// The task journal on the wire (tasks.md 7.6) as the team views draw it
// (S3-T6). The board reads summaries; a task opened on screen adds its whole
// record, its mail, its journal and the merge check. Nothing here asks the
// core: `core-team-source.ts` reads and calls these with what it got.
import type {
  Common_TaskActor,
  Common_TaskCiReceipt,
  Common_TaskCiRequirement,
  Common_TaskClose,
  Common_TaskDetail,
  Common_TaskEvent,
  Common_TaskHolder,
  Common_TaskMail,
  Common_TaskMergeCheck,
  Common_TaskMergeCheckItem,
  Common_TaskMergeReceipt,
  Common_TaskPolicy,
  Common_TaskPurpose,
  Common_TaskSubject,
  Common_TaskSummary,
  Common_mail_result,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { raisedToOwner, waitsForOwnerSince } from "../waiting/raised";
import type {
  AnswerKept,
  CheckAttempt,
  CheckItem,
  CheckStatus,
  Checks,
  TaskCheckStatus,
  CloseRecord,
  Coverage,
  FindingRecord,
  FixCheck,
  Handoff,
  Merge,
  MergeItem,
  MergePolicy,
  OwnerQuestion,
  Party,
  ReviewLog,
  ReviewRound,
  ReviewWithoutAnswer,
  Task,
  TaskMessage,
  TaskStatus,
  TaskStep,
} from "./team-source";

/** The core's id of each task on screen, by its key, and back. */
import { taskStrictness } from "./task-strictness";
export interface TaskKeys {
  key(id: string | null): string | null;
}

/** Who a holder, an actor or a mail address is, as a party on screen. */
export function partyOf(
  who: Common_TaskHolder | Common_TaskActor | { kind: "owner" },
): Party {
  switch (who.kind) {
    case "role":
      return who.role_id;
    case "cli":
      return `cli:${who.session}`;
    case "owner":
      return "owner";
    case "core":
      return "core";
  }
}

/** The core stores an answer that comes too late as a note (tasks.md 3.6). */
export function answerKept({
  message,
  letters_held: held,
}: Common_mail_result): AnswerKept {
  if (message.kind === "note" && message.task_id) return "noted";
  const { kept } = message.delivery;
  return kept ? { kept, held } : "sent";
}

export function shortCommit(commit: string): string {
  return commit.slice(0, 7);
}

function minutesSince(iso: string, now: number): number {
  const at = Date.parse(iso);
  return Number.isFinite(at) ? Math.max(0, Math.floor((now - at) / 60_000)) : 0;
}

const at = (iso: string) => strings.team.at(iso);

const purposeStep: Record<Common_TaskPurpose, TaskStep> = {
  plan: "pm",
  lead: "lead",
  work: "worker",
  review: "review",
};

function statusOf(summary: Common_TaskSummary): TaskStatus {
  if (summary.status !== "closed") return summary.status;
  return summary.outcome === "merged" ? "merged" : "closed";
}

/** A board row: the summary, with the record's parts still to read. */
export function summaryTask(
  summary: Common_TaskSummary,
  keys: TaskKeys,
  now: number = Date.now(),
): Task {
  const status = statusOf(summary);
  return {
    id: summary.key,
    recordId: summary.id,
    parentId: summary.parent_id,
    board: summary.board,
    commentCount: summary.comment_count,
    title: summary.title,
    step: summary.step,
    status,
    holder: summary.holder ? partyOf(summary.holder.holder) : null,
    branch: summary.branch,
    worktreeId: summary.worktree_id,
    updatedMinutes: minutesSince(summary.updated_at, now),
    handoffs: [],
    messages: [],
    review: null,
    checks: null,
    merge: {
      status: status === "merged" ? "merged" : "not_ready",
      note: null,
      commit: null,
    },
    rounds: summary.review
      ? {
          used: summary.review.rounds_used,
          max: summary.review.max_rounds,
          opening: summary.review.opening,
          roundGranted: summary.review.round_granted,
          partPlan: summary.review.parts,
          hold: summary.review.hold,
          verdict: summary.review.verdict,
        }
      : null,
    stackedOn: keys.key(summary.stacked_on),
    partial: true,
    outcome: summary.outcome,
    offers: summary.head ? "commit" : summary.report_id ? "report" : null,
    ci: summary.ci,
    ciReason: summary.ci_reason ?? null,
    ciStanding: summary.ci_standing ?? null,
    strictness: taskStrictness(summary),
    notDone: summary.not_done,
  };
}

/** One line per dispatch, return, recall and new session (tasks.md 9.2). */
export function handoffsOf(
  detail: Common_TaskDetail,
  events: readonly Common_TaskEvent[],
): Handoff[] {
  const byId = new Map(detail.assignments.map((item) => [item.id, item]));
  // Work that comes back lands on the step its receiver holds: a worker's
  // return puts the task on the lead's step, so the path names the worker
  // under «Воркер» and the lead under «Лид».
  const stepOf = (party: Party, before: string, otherwise: TaskStep) => {
    let found: (typeof detail.assignments)[number] | undefined;
    for (const item of detail.assignments)
      if (
        partyOf(item.holder) === party &&
        item.started_at <= before &&
        (!found || item.started_at >= found.started_at)
      )
        found = item;
    return found ? purposeStep[found.purpose] : otherwise;
  };
  const lines: Handoff[] = [];
  for (const event of [...events].sort((a, b) => a.n - b.n)) {
    const assignment = event.data.assignment_id
      ? byId.get(event.data.assignment_id)
      : undefined;
    const time = at(event.at);
    switch (event.kind) {
      case "dispatched":
        if (!assignment) break;
        lines.push({
          at: time,
          from: partyOf(assignment.by),
          to: partyOf(assignment.holder),
          step: purposeStep[assignment.purpose],
          kind: assignment.continues ? "replace" : "assign",
          note: assignment.note ?? "",
          ...(assignment.continues
            ? { cause: assignment.continues.cause }
            : {}),
        });
        break;
      case "returned":
        if (!assignment) break;
        lines.push({
          at: time,
          from: partyOf(assignment.holder),
          to: partyOf(assignment.by),
          step: stepOf(
            partyOf(assignment.by),
            event.at,
            purposeStep[assignment.purpose],
          ),
          kind: "return",
          note: assignment.end?.summary ?? event.data.note ?? "",
        });
        break;
      case "withdrawn":
        if (!assignment) break;
        lines.push({
          at: time,
          from: partyOf(assignment.holder),
          to: partyOf(event.by),
          step: stepOf(
            partyOf(event.by),
            event.at,
            purposeStep[assignment.purpose],
          ),
          kind: "recall",
          note: event.data.note ?? "",
        });
        break;
      case "session_changed": {
        if (!assignment) break;
        const holder = partyOf(assignment.holder);
        lines.push({
          at: time,
          from: holder,
          to: holder,
          step: purposeStep[assignment.purpose],
          kind: "replace",
          note: event.data.note ?? "",
          ...(event.data.cause ? { cause: event.data.cause } : {}),
        });
        break;
      }
      case "reassigned":
        if (!event.data.from || !event.data.to) break;
        lines.push({
          at: time,
          from: partyOf(event.data.from),
          to: partyOf(event.data.to),
          step: detail.step,
          kind: "assign",
          note: event.data.note ?? "",
          ...(event.data.cause ? { cause: event.data.cause } : {}),
        });
        break;
      case "merged":
        lines.push({
          at: time,
          from: partyOf(event.by),
          to: null,
          step: "merge",
          kind: "merge",
          note: event.data.head ? shortCommit(event.data.head) : "",
        });
        break;
      case "closed":
        if (detail.close?.outcome === "merged") break;
        lines.push({
          at: time,
          from: partyOf(event.by),
          to: null,
          step: detail.step,
          kind: "close",
          note: event.data.note ?? "",
        });
        break;
      case "reopened":
      case "regression":
        lines.push({
          at: time,
          from: partyOf(event.by),
          to: detail.holder ? partyOf(detail.holder.holder) : null,
          step: detail.step,
          kind: "reopen",
          note: event.data.note ?? "",
        });
        break;
      default:
        break;
    }
  }
  // A journal that could not be read still has its assignments.
  if (lines.length > 0 || events.length > 0) return lines;
  return [...detail.assignments]
    .sort((a, b) => a.started_at.localeCompare(b.started_at))
    .map((assignment) => ({
      at: at(assignment.started_at),
      from: partyOf(assignment.by),
      to: partyOf(assignment.holder),
      step: purposeStep[assignment.purpose],
      kind: assignment.continues ? "replace" : "assign",
      note: assignment.note ?? "",
      ...(assignment.continues ? { cause: assignment.continues.cause } : {}),
    }));
}

/** A message with its delivery state; a question knows whether it has its answer. */
export function messageOf(
  mail: Common_TaskMail,
  /** The questions that have an answer; a note to one leaves it open. */
  replies: ReadonlySet<string>,
): TaskMessage {
  return {
    id: mail.id,
    at: at(mail.sent_at),
    from: partyOf(mail.from),
    to: partyOf(mail.to),
    text: mail.text,
    kind: mail.kind,
    delivery: {
      state: mail.delivery.state,
      reach: mail.delivery.reach,
      failed: mail.delivery.failed,
      ...(mail.delivery.kept ? { kept: mail.delivery.kept } : {}),
    },
    answered: mail.kind === "question" ? replies.has(mail.id) : undefined,
    ...(raisedToOwner(mail) ? { raisedToOwner: true } : {}),
  };
}

/** The thread of a task, oldest first, from `mail.list` (newest first). */
export function threadOf(mail: readonly Common_TaskMail[]): TaskMessage[] {
  const replies = new Set(
    mail.flatMap((item) =>
      item.reply_to && item.kind === "answer" ? [item.reply_to] : [],
    ),
  );
  return [...mail]
    .sort((a, b) => a.sent_at.localeCompare(b.sent_at))
    .map((item) => messageOf(item, replies));
}

/** A question to the owner without an answer, for «Ждёт вас». */
export function questionOf(
  mail: Common_TaskMail,
  keys: TaskKeys,
  now: number = Date.now(),
): OwnerQuestion {
  return {
    id: mail.id,
    taskId: keys.key(mail.task_id),
    from: partyOf(mail.from),
    text: mail.text,
    at: at(mail.sent_at),
    minutes: minutesSince(waitsForOwnerSince(mail), now),
    ...(raisedToOwner(mail)
      ? {
          unansweredBy: {
            asked: partyOf(mail.to),
            sentAt: mail.sent_at,
            ...(mail.raised?.pm ? { pm: mail.raised.pm } : {}),
          },
        }
      : {}),
  };
}

function subjectHead(subject: Common_TaskSubject): string | null {
  return subject.kind === "commit" ? shortCommit(subject.head) : null;
}

function sameSubject(a: Common_TaskSubject, b: Common_TaskSubject | null) {
  if (!b || a.kind !== b.kind) return false;
  if (a.kind === "commit" && b.kind === "commit")
    return a.head === b.head && a.base === b.base;
  if (a.kind === "report" && b.kind === "report") return a.sha256 === b.sha256;
  return false;
}

/** What the task offers now, as the merge check saw it. */
function offered(
  detail: Common_TaskDetail,
  check: Common_TaskMergeCheck | null,
): Common_TaskSubject | null {
  return (
    check?.members.find((member) => member.task_id === detail.id)?.subject ??
    null
  );
}

/**
 * Whether a receipt covers what the task offers: the merge check names the
 * ones that do and how; without it the head alone decides.
 */
function coverageOf(
  receiptId: string,
  subject: Common_TaskSubject,
  detail: Common_TaskDetail,
  check: Common_TaskMergeCheck | null,
): Coverage {
  const member = check?.members.find((item) => item.task_id === detail.id);
  const covered = member?.covered_by.find(
    (item) => item.receipt_id === receiptId,
  );
  if (covered?.how === "carried")
    return { kind: "carried", commit: subjectHead(subject) ?? "" };
  if (covered || sameSubject(subject, offered(detail, check)))
    return { kind: "same" };
  if (!member && subject.kind === "commit" && subject.head === detail.head)
    return { kind: "same" };
  if (
    !member &&
    subject.kind === "report" &&
    detail.report_id === subject.report_id
  )
    return { kind: "same" };
  return { kind: "stale", commit: subjectHead(subject) };
}

export function reviewLogOf(
  detail: Common_TaskDetail,
  check: Common_TaskMergeCheck | null,
): ReviewLog {
  const reviews: ReviewRound[] = detail.reviews.map((receipt) => ({
    kind: "review",
    id: receipt.id,
    round: receipt.round,
    budgetRound: receipt.budget_round,
    part: receipt.part,
    reviewer: partyOf(receipt.by),
    makers: receipt.vendors,
    verdict: receipt.verdict,
    at: at(receipt.at),
    reportId: receipt.report.kept ? receipt.report.report_id : null,
    coverage: coverageOf(receipt.id, receipt.subject, detail, check),
    sameMaker: receipt.same_maker_id
      ? (detail.same_maker.find((item) => item.id === receipt.same_maker_id)
          ?.why ?? "")
      : null,
    findingIds: receipt.finding_ids,
    unnamed: receipt.files ? receipt.files.unnamed : null,
  }));
  const checks: FixCheck[] = detail.verifications.map((item) => ({
    kind: "verification",
    id: item.id,
    by: partyOf(item.by),
    cause: item.cause,
    at: at(item.at),
    reportId: item.report.kept ? item.report.report_id : null,
    coverage: coverageOf(item.id, item.subject, detail, check),
    outside: item.outside,
    whyBounded: item.why_bounded,
  }));
  const answered = new Set(
    detail.reviews.map((receipt) => receipt.assignment_id),
  );
  const unanswered = detail.assignments.filter(
    (assignment) =>
      assignment.purpose === "review" &&
      assignment.end &&
      !answered.has(assignment.id),
  );
  const lost: ReviewWithoutAnswer[] = unanswered.map((assignment) => ({
    kind: "no_answer",
    id: assignment.id,
    reviewer: partyOf(assignment.holder),
    at: at(assignment.end?.at ?? assignment.started_at),
    scope: assignment.part?.scope,
  }));
  const order = new Map<string, string>([
    ...unanswered.map(
      (item) => [item.id, item.end?.at ?? item.started_at] as const,
    ),
    ...detail.reviews.map((item) => [item.id, item.at] as const),
    ...detail.verifications.map((item) => [item.id, item.at] as const),
  ]);
  const findings: FindingRecord[] = detail.findings.map((finding) => {
    const last = finding.reported.at(-1);
    return {
      id: finding.id,
      text: last?.text ?? "",
      where: last?.where ?? null,
      severities: finding.reported.map((entry) => entry.severity),
      action: finding.action
        ? { action: finding.action.action, ref: finding.action.ref }
        : null,
    };
  });
  return {
    entries: [...reviews, ...checks, ...lost].sort((a, b) =>
      (order.get(a.id) ?? "").localeCompare(order.get(b.id) ?? ""),
    ),
    findings,
    maxRounds: detail.max_review_rounds,
  };
}

function attemptStatus(receipt: Common_TaskCiReceipt): CheckStatus {
  switch (receipt.status) {
    case "completed":
      return receipt.accepted ? "passed" : "failed";
    case "running":
      return "running";
    default:
      return "queued";
  }
}

function runName(receipt: Common_TaskCiReceipt): string {
  return receipt.run ? `#${String(receipt.run.id)}` : "";
}

/** The header of «Проверки»: the core's state of the head (tasks.md 5.3). */
const ciHeader: Record<
  Exclude<Common_TaskSummary["ci"], "none">,
  TaskCheckStatus
> = {
  missing: "missing",
  running: "running",
  passed: "passed",
  failed: "failed",
  unavailable: "unavailable",
};

/**
 * Whether the core counts a receipt for the policy's required jobs, as its
 * deciding evidence does (tasks.md 5.3): only a job the policy names, and a
 * pull-request run only where its requirement lists that event. Null rules
 * are policy `all`, where every receipt counts.
 */
function counted(
  rules: readonly Common_TaskCiRequirement[] | null,
  receipt: Common_TaskCiReceipt,
): boolean {
  if (!rules) return true;
  const rule = rules.find((item) => item.check === receipt.check);
  if (!rule) return false;
  return (
    receipt.run?.event !== "pull_request" ||
    (rule.events?.includes("pull_request") ?? false)
  );
}

function runDetail(receipt: Common_TaskCiReceipt): string {
  return receipt.run ? `${receipt.run.workflow} · ${receipt.run.event}` : "";
}

/**
 * The checks of the head as the core judges them (tasks.md 5.3). The header
 * is the core's own state. With policy `required`, `required` lists each of
 * its jobs by the receipt the core decides by, the newest one it counts, or
 * as `missing` without one. `items` is the history apart from that: every
 * job with a receipt on the head, each with every attempt, the newest first.
 */
export function checksOf(
  detail: Common_TaskDetail,
  rules: readonly Common_TaskCiRequirement[] | null = null,
): Checks | null {
  const head = detail.head;
  if (!head || detail.ci === "none") return null;
  const ofHead = detail.checks
    .filter((receipt) => receipt.head === head)
    .sort(
      (a, b) => b.check_id - a.check_id || b.read_at.localeCompare(a.read_at),
    );
  const required = rules && rules.length > 0 ? rules : null;
  const items: CheckItem[] = [];
  for (const name of new Set(ofHead.map((receipt) => receipt.check))) {
    const attempts = ofHead.filter((receipt) => receipt.check === name);
    const newest = attempts[0];
    if (!newest) continue;
    items.push({
      name,
      status: attemptStatus(newest),
      detail: runDetail(newest),
      attempts: attempts.map((receipt): CheckAttempt => ({
        run: runName(receipt),
        attempt: receipt.run?.attempt ?? 1,
        url: receipt.run?.url ?? null,
        status: attemptStatus(receipt),
        refused: receipt.refused,
        superseded: receipt.superseded_by !== null,
        // A required job's pull-request run the rules do not count.
        ...(required?.some((rule) => rule.check === name) &&
        !counted(required, receipt)
          ? { pullRequest: true }
          : {}),
      })),
    });
  }
  const deciding = required?.map((rule) => ({
    rule,
    receipt: ofHead.find(
      (receipt) => receipt.check === rule.check && counted(required, receipt),
    ),
  }));
  const rows = deciding?.map(({ rule, receipt }): CheckItem =>
    receipt
      ? {
          name: rule.check,
          status: attemptStatus(receipt),
          detail: runDetail(receipt),
        }
      : {
          name: rule.check,
          status: "missing",
          detail: "",
          // Its runs on the head are all pull-request runs the rule leaves
          // out (`counted`), so the row says what the merge needs instead.
          ...(ofHead.some((item) => item.check === rule.check)
            ? { pullRequestOnly: true }
            : {}),
        },
  );
  if (items.length === 0 && !rows) return null;
  // The run named in the header: the newest the core decides by.
  const run = deciding
    ? deciding
        .flatMap(({ receipt }) => (receipt ? [receipt] : []))
        .sort((a, b) => b.check_id - a.check_id)[0]
    : ofHead[0];
  return {
    run: run ? runName(run) : "",
    head: shortCommit(head),
    status: ciHeader[detail.ci],
    ...(rows ? { required: rows } : {}),
    items,
  };
}

const itemOrder: Record<MergeItem["state"], number> = {
  fail: 0,
  pending: 1,
  pass: 2,
  not_required: 3,
};

export function itemOf(item: Common_TaskMergeCheckItem): MergeItem {
  return {
    name: item.name,
    state: item.state,
    reason: item.reason,
    ...(item.evidence.review_hold
      ? { reviewHold: item.evidence.review_hold }
      : {}),
  };
}

/** Whether a merge waited for nothing because the repository has no checks. */
export function withoutChecks(item: {
  name: string;
  reason: string | null;
}): boolean {
  return item.name === "ci_passed" && item.reason === "no_checks";
}

/** Failing items first, then pending, then the rest in the contract's order. */
export function failingFirst(items: readonly MergeItem[]): MergeItem[] {
  return [...items].sort((a, b) => itemOrder[a.state] - itemOrder[b.state]);
}

function membersOf(
  source: Common_TaskMergeCheck | Common_TaskMergeReceipt,
  keys: TaskKeys,
) {
  return source.members.map((member) => ({
    task: keys.key(member.task_id) ?? shortCommit(member.task_id),
    items: failingFirst(member.items.map(itemOf)),
  }));
}

/** «Слияние»: the receipt once merged, else the check read when it opened. */
export function mergeOf(
  detail: Common_TaskDetail,
  check: Common_TaskMergeCheck | null,
  keys: TaskKeys,
): Merge {
  const receipt = detail.merge;
  if (receipt && receipt.state === "merged")
    return {
      status: "merged",
      note: null,
      target: receipt.target,
      commit: receipt.commit ? shortCommit(receipt.commit) : null,
      items: failingFirst(receipt.items.map(itemOf)),
      members: membersOf(receipt, keys),
      approval: receipt.approved_by
        ? {
            by: partyOf(receipt.approved_by),
            at: receipt.approved_at ? at(receipt.approved_at) : "",
          }
        : null,
      method: receipt.method,
      commits: (
        detail.close?.commits ??
        receipt.members.flatMap((member) => member.commits)
      ).map(shortCommit),
    };
  const holding =
    detail.review?.hold ||
    check?.members.some((member) =>
      member.items.some((item) => item.evidence.review_hold),
    );
  const approved = !holding && receipt?.state === "approved" ? receipt : null;
  if (!check)
    return {
      status: "not_ready",
      note: null,
      commit: null,
      approval: approved?.approved_by
        ? {
            by: partyOf(approved.approved_by),
            at: approved.approved_at ? at(approved.approved_at) : "",
          }
        : null,
    };
  return {
    status: check.ready ? "ready" : "not_ready",
    note: null,
    target: check.target,
    commit: null,
    items: failingFirst(check.items.map(itemOf)),
    members: membersOf(check, keys),
    approval: approved?.approved_by
      ? {
          by: partyOf(approved.approved_by),
          at: approved.approved_at ? at(approved.approved_at) : "",
        }
      : null,
  };
}

export function closeOf(
  close: Common_TaskClose | null,
  keys: TaskKeys,
  noChecks = false,
): CloseRecord | null {
  if (!close) return null;
  return {
    outcome: close.outcome,
    at: at(close.at),
    by: partyOf(close.by),
    supersededBy: close.superseded_by
      ? (keys.key(close.superseded_by) ?? shortCommit(close.superseded_by))
      : null,
    note: close.note,
    gate: close.gate?.result ?? null,
    noChecks,
    firstGate: close.first_gate,
    reviews: close.reviews,
    verdict: close.verdict,
    accepted: close.accepted?.by ?? null,
    serious: close.serious,
    findings: close.findings,
    rollback: close.rollback,
    commits: close.commits ? close.commits.map(shortCommit) : null,
    size: close.size,
    // A typed count of dropped findings marks the findings line.
    typed: close.typed.map((field) =>
      field === "dropped" ? ("findings" as const) : field,
    ),
    missing: close.missing,
  };
}

function needsNewRound(
  detail: Common_TaskDetail,
  check: Common_TaskMergeCheck | null,
): boolean {
  const review = detail.review;
  const independenceFailed = check?.members
    .find((member) => member.task_id === detail.id)
    ?.items.some(
      (item) => item.name === "review_independent" && item.state === "fail",
    );
  const approved =
    review?.covers &&
    (review.verdict === "approve" || review.accepted_by === "lead") &&
    !independenceFailed;
  return Boolean(
    review?.opening &&
    (detail.head || detail.report_id) &&
    !review.parts?.can_continue &&
    !approved &&
    !detail.assignments.some(
      (item) => item.purpose === "review" && item.state === "open",
    ),
  );
}

/** The whole record of a task opened on screen. */
export function detailTask(
  detail: Common_TaskDetail,
  parts: {
    events: readonly Common_TaskEvent[];
    olderActivity?: number | null;
    mail: readonly Common_TaskMail[];
    check: Common_TaskMergeCheck | null;
    /** The policy's required jobs; null when every job counts (`all`). */
    required?: readonly Common_TaskCiRequirement[] | null;
  },
  keys: TaskKeys,
  now: number = Date.now(),
): Task {
  const base = summaryTask(detail, keys, now);
  const open = detail.holder
    ? detail.assignments.find(
        (item) => item.id === detail.holder?.assignment_id,
      )
    : undefined;
  // The core reads the commit of a closed task no more, so its receipt says it.
  const mergedWithout =
    detail.merge?.state === "merged" && detail.merge.items.some(withoutChecks);
  return {
    ...base,
    rounds: base.rounds && {
      ...base.rounds,
      needsNewRound: needsNewRound(detail, parts.check),
    },
    ciReason: mergedWithout ? "no_checks" : base.ciReason,
    activity: parts.events,
    queuedDispatches: detail.queued_dispatches,
    strictness: taskStrictness(detail, detail.strictness_picker),
    olderActivity: parts.olderActivity,
    handoffs: handoffsOf(detail, parts.events),
    messages: threadOf(parts.mail),
    reviewLog: reviewLogOf(detail, parts.check),
    checks: checksOf(detail, parts.required ?? null),
    merge: mergeOf(detail, parts.check, keys),
    request: {
      words: detail.words.map((word) => ({
        text: word.text,
        at: word.said_at ? at(word.said_at) : null,
        source: word.source ?? null,
      })),
      body: detail.body,
    },
    close: closeOf(detail.close, keys, mergedWithout),
    holderEnded: open?.worker_ended ? at(open.worker_ended.at) : null,
    holderStop: open?.worker_ended ?? null,
    holderWarning: open?.worker_warning ?? null,
    partial: false,
  };
}

/** The plain choices of «Слияние» in project Settings (tasks.md 5.6). */
export function policyOf(policy: Common_TaskPolicy): MergePolicy {
  return {
    independence: policy.independence,
    maxRounds: policy.max_review_rounds,
    ci:
      policy.ci.mode === "required"
        ? {
            mode: "required",
            checks: policy.ci.required.map((item) => item.check),
          }
        : { mode: policy.ci.mode },
    target: policy.target.branch,
    targetRemote: policy.target.remote,
    requiresPushedHandin: policy.handin.pushed,
  };
}

/**
 * The stored policy with the owner's choices: what the choices do not name
 * (the prefix, the hand-in, a requirement's workflow and runner) stays.
 */
export function withChoices(
  stored: Common_TaskPolicy,
  choices: MergePolicy,
): Common_TaskPolicy {
  const kept =
    stored.ci.mode === "required"
      ? new Map(stored.ci.required.map((item) => [item.check, item]))
      : new Map<string, never>();
  return {
    ...stored,
    independence: choices.independence,
    max_review_rounds: choices.maxRounds,
    ci:
      choices.ci.mode === "required"
        ? {
            mode: "required",
            required: choices.ci.checks.map(
              (check) => kept.get(check) ?? { check },
            ),
          }
        : { mode: choices.ci.mode },
    target: {
      branch: choices.target,
      remote:
        choices.targetRemote === undefined
          ? stored.target.remote
          : choices.targetRemote,
    },
  };
}
