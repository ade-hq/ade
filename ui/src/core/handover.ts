// S3-H5: what the «Заменить агента» panel and the role tab header show about a
// handover (handover.md 5). Every line comes from the structured fields of
// handover.md 4; nothing here parses prose.
import type {
  Common_AccountClient,
  Common_AdapterHandover,
  Common_AdapterHandoverNoteReason,
  Common_AdapterHandoverPart,
  Common_AdapterHandoverResumeReason,
  Common_AdapterHandoverRunning,
  Common_AdapterHandoverUnavailable,
} from "../ipc/wire.generated";
import { coreDetail, reasonText, type ErrorTexts } from "./errors";
import { moveErrorText } from "./moves";
import { strings } from "../strings";
import { clientNames } from "../terminal/agents";

const text = strings.handover;

export function replacementLabel(
  client: string | null | undefined,
  sandbox: boolean | undefined,
): string {
  if (sandbox) return text.menuSandbox;
  return client === "antigravity" ? text.menuWithoutAccount : text.menu;
}

/** How long «Дождаться паузы» waits for the agent (handover.md 5.1). */
export const WAIT_MS = 600_000;
/** The owner's own words for the incoming agent (handover.md 4.1). */
export const OWNER_NOTE_MAX = 4000;

export function unfinished(handover: Common_AdapterHandover): boolean {
  return (
    handover.phase !== "done" &&
    handover.phase !== "failed" &&
    handover.phase !== "cancelled"
  );
}

/**
 * The newer of two records of a role's handover: a later handover, or a later
 * step of the same one. The live roles, `role.list` and an operation's answer
 * can each arrive first. Within one step `b`, the record that arrived later,
 * wins: a step's fields change while it runs (the note arrives, input is held).
 */
export function newerHandover(
  a: Common_AdapterHandover | undefined,
  b: Common_AdapterHandover | undefined,
): Common_AdapterHandover | undefined {
  if (!a) return b;
  if (!b) return a;
  if (a.id !== b.id) return a.created_at > b.created_at ? a : b;
  if (!unfinished(a) && unfinished(b)) return a;
  if (!unfinished(b) && unfinished(a)) return b;
  return a.phase_started_at > b.phase_started_at ? a : b;
}

/** «7:12» for a span in milliseconds, rounded down to whole seconds. */
export function clock(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  const minutes = Math.floor(seconds / 60);
  return `${minutes}:${String(seconds % 60).padStart(2, "0")}`;
}

/**
 * The step a running handover is in, for the tab header (handover.md 5.3):
 * the step, and its time apart, so only the step is announced.
 */
export function stepLine(
  handover: Common_AdapterHandover,
  now: number,
): { label: string; time?: string } | undefined {
  const started = Date.parse(handover.phase_started_at);
  const deadline = handover.deadline_at
    ? Date.parse(handover.deadline_at)
    : null;
  switch (handover.phase) {
    case "waiting_idle":
      return {
        label: text.step.waiting,
        time:
          deadline === null ? undefined : text.step.left(clock(deadline - now)),
      };
    case "requesting_note":
      return {
        label: text.step.note,
        time:
          deadline === null
            ? clock(now - started)
            : text.step.of(
                clock(Math.min(now, deadline) - started),
                clock(deadline - started),
              ),
      };
    case "stopping":
      return { label: text.step.stopping };
    case "building":
      return { label: text.step.building };
    case "starting":
      return {
        label: text.step.starting(strings.accounts.clients[handover.to.client]),
      };
    default:
      return undefined;
  }
}

/** Why the owner cannot continue the session, in words (handover.md 4.2). */
export function resumeReasons(
  reasons: readonly Common_AdapterHandoverResumeReason[],
  source: Common_AccountClient,
  target: Common_AccountClient,
): string {
  return reasons
    .map((reason) =>
      reason === "other_client"
        ? text.program.otherClient(
            strings.accounts.clients[source],
            strings.accounts.clients[target],
          )
        : text.resumeReasons[reason],
    )
    .join(" ");
}

export function noteReason(
  reason: Common_AdapterHandoverNoteReason | undefined | null,
  client?: Common_AccountClient,
): string {
  if (reason === "client_cannot_confirm_idle" && client)
    return text.program.cannotConfirmIdle(strings.accounts.clients[client]);
  return reason ? text.noteReasons[reason] : text.noteReasons.unknown;
}

function unavailable(
  reason: Common_AdapterHandoverUnavailable | undefined,
  client?: Common_AccountClient,
) {
  if (reason === "unsupported_client" && client)
    return text.program.unsupported(strings.accounts.clients[client]);
  return reason ? text.unavailable[reason] : text.unavailable.unknown;
}

const carried = (part: Common_AdapterHandoverPart | undefined) =>
  part?.state === "included" || part?.state === "cut";

/** One row of «Что получит новый агент» (handover.md 5.2). */
export type PackRow = {
  key: string;
  label: string;
  value: string;
  items?: string[];
};

/**
 * The rows of the pack list, from each part's state, source and detail. `note`
 * says whether the note will be asked for and, if not, why.
 */
export function packRows(
  parts: readonly Common_AdapterHandoverPart[],
  note: { requested: boolean; reason?: string },
  client?: Common_AccountClient,
): PackRow[] {
  const rows: PackRow[] = [];
  const find = <K extends Common_AdapterHandoverPart["kind"]>(kind: K) =>
    parts.find(
      (part): part is Extract<Common_AdapterHandoverPart, { kind: K }> =>
        part.kind === kind,
    );
  const task = find("task");
  if (task) {
    const source = task.source ? text.rows.taskSource[task.source] : undefined;
    const title = task.detail?.title;
    rows.push({
      key: "task",
      label: text.rows.task,
      value: carried(task)
        ? [
            source,
            title ? `«${title}»` : undefined,
            task.state === "cut" ? text.rows.cut : undefined,
          ]
            .filter(Boolean)
            .join(" · ")
        : text.rows.taskMissing,
    });
  }
  const worktree = find("worktree");
  if (worktree) {
    const detail = worktree.detail;
    rows.push({
      key: "worktree",
      label: text.rows.worktree,
      value:
        worktree.state === "unavailable" || !detail
          ? text.rows.unavailable(unavailable(worktree.reason, client))
          : text.rows.branch(detail),
    });
  }
  const transcript = find("transcript");
  const excerpt = !transcript
    ? undefined
    : carried(transcript)
      ? text.rows.excerpt(transcript.detail?.turns ?? 0)
      : transcript.state === "unavailable"
        ? text.rows.noExcerpt(unavailable(transcript.reason, client))
        : text.rows.noExcerpt(text.rows.emptyExcerpt);
  rows.push({
    key: "note",
    label: text.rows.note,
    value: note.requested
      ? text.rows.noteRequested
      : [text.rows.noNote(note.reason ?? text.noteReasons.unknown), excerpt]
          .filter(Boolean)
          .join(" "),
  });
  const instructions = find("instructions");
  if (instructions) {
    const files = instructions.detail?.files ?? [];
    rows.push({
      key: "instructions",
      label: text.rows.instructions,
      value:
        instructions.state === "unavailable"
          ? text.rows.unavailable(unavailable(instructions.reason, client))
          : files.length
            ? text.rows.files(files.length)
            : text.rows.none,
      items: files.map(
        (file) =>
          `${file.path}: ${
            file.state === "listed"
              ? text.rows.listed[file.reason ?? "unknown"]
              : text.rows.fileState[file.state]
          }`,
      ),
    });
  }
  const messages = find("messages");
  if (messages) {
    rows.push({
      key: "messages",
      label: text.rows.messages,
      value:
        messages.state === "unavailable"
          ? messages.reason === "no_mailbox"
            ? text.rows.noMailbox
            : text.rows.unavailable(unavailable(messages.reason, client))
          : text.rows.messageCount(messages.detail?.included ?? 0),
    });
  }
  const sessions = find("sessions");
  if (sessions) {
    rows.push({
      key: "sessions",
      label: text.rows.sessions,
      value: strings.number(sessions.detail?.earlier ?? 0),
    });
  }
  return rows;
}

/**
 * The pack would carry neither a task nor a note nor an excerpt (handover.md
 * 2.1): the owner is asked to write the task.
 */
export function packIsThin(
  parts: readonly Common_AdapterHandoverPart[],
  noteRequested: boolean,
): boolean {
  if (noteRequested || parts.length === 0) return false;
  const task = parts.find((part) => part.kind === "task");
  const transcript = parts.find((part) => part.kind === "transcript");
  return !carried(task) && !carried(transcript);
}

/**
 * The order «Передано» names the parts in: as «Что получит новый агент» lists
 * them, then the owner's text, and the pack's own role and header last.
 */
const passedOrder: Record<Common_AdapterHandoverPart["kind"], number> = {
  task: 0,
  worktree: 1,
  note: 2,
  transcript: 3,
  instructions: 4,
  messages: 5,
  sessions: 6,
  owner_note: 7,
  role: 8,
  header: 9,
};
/** How many parts «Передано» names before «и ещё <n>». */
const PASSED_NAMED = 3;

/** «Передано: задача, состояние ветки, конец разговора и ещё 3 (18 КБ)». */
export function passedLine(handover: Common_AdapterHandover): string {
  const kinds = [
    ...new Set(handover.parts.filter(carried).map((part) => part.kind)),
  ].sort((a, b) => passedOrder[a] - passedOrder[b]);
  return text.result.done(
    kinds.slice(0, PASSED_NAMED).map((kind) => text.result.parts[kind]),
    Math.max(0, kinds.length - PASSED_NAMED),
    text.size(handover.pack_bytes ?? 0),
  );
}

/** Why a done handover passed no note, or nothing when it passed one. */
export function missingNoteLine(
  handover: Common_AdapterHandover,
): string | undefined {
  if (handover.note.state !== "skipped" && handover.note.state !== "failed")
    return undefined;
  const excerpt = carried(
    handover.parts.find((part) => part.kind === "transcript"),
  );
  return text.result.noNote(
    noteReason(handover.note.reason, handover.from.client),
    excerpt,
  );
}

/** What runs now, as the core says it. */
export function runningLine(running: Common_AdapterHandoverRunning): string {
  switch (running) {
    case "none":
      return text.result.stoppedNone;
    case "outgoing":
      return text.result.outgoingRuns;
    case "incoming":
      return text.result.incomingRuns;
  }
}

/**
 * «Передача не удалась на шаге …», the reason in the words of a refused start
 * and what runs now (handover.md 5.3). A record from before the reason has the
 * other two.
 */
export function failureLines(handover: Common_AdapterHandover): string[] {
  const failure = handover.failure;
  if (!failure) return [text.result.failedUnknown];
  if (failure.code === "not_idle" && handover.running === "outgoing")
    return [text.result.notIdle];
  const program = strings.accounts.clients[handover.to.client];
  const namedFailure =
    failure.code === "client_not_installed"
      ? text.program.notInstalled
      : failure.code === "no_account"
        ? text.program.noAccount
        : undefined;
  const reason =
    failure.code === "timeout"
      ? failure.what === "stop"
        ? text.failure.stopTimeout
        : failure.what === "build"
          ? text.failure.buildTimeout
          : text.failure.timeout
      : ((program && namedFailure?.(program)) ??
        text.failure.codes[failure.code] ??
        strings.core.errors[failure.code] ??
        text.failure.unknown(failure.code));
  const lines = [text.result.failed(text.phases[failure.phase], reason)];
  const why = failureReason(handover);
  if (why) lines.push(why);
  lines.push(runningLine(handover.running));
  return lines;
}

const UNSAID = new Set(["local_platform", "local_client", "local_context"]);

/** Why it failed, in the words of a refused start, where the app has them. */
function failureReason({
  failure,
  to,
}: Common_AdapterHandover): string | undefined {
  if (!failure) return undefined;
  const local = failure.what === "local_role";
  // The record keeps no platform, version or size for these sentences: the
  // core's own message stands under the line instead.
  if (local && UNSAID.has(failure.reason ?? "")) return undefined;
  return reasonText(failure.code, {
    platform_code: failure.reason,
    what: local ? failure.what : failure.reason,
    reason: failure.reason,
    model: local ? to.local?.model : to.model,
  });
}

/** The codes of a failed handover, and the core's message where the lines leave the cause out. */
export function failureDetail(
  handover: Common_AdapterHandover,
): string | undefined {
  const failure = handover.failure;
  return failure && (failure.message || failure.reason)
    ? coreDetail(
        failure.code,
        failure.message,
        failure.reason,
        failureReason(handover) !== undefined,
      )
    : undefined;
}

/** A person's server as a line names it: no user name, key or query goes with the address. */
export function shownAddress(address: string): string {
  try {
    const url = new URL(address);
    url.username = url.password = url.search = url.hash = "";
    return url.href.replace(/\/$/, "");
  } catch {
    // What is no address may hold anything, so none of it is shown.
    return "";
  }
}

/** The company a client's pack goes to, for the confirmation's line. */
export function vendor(client: Common_AccountClient): string {
  return text.vendors[client];
}

/**
 * The core's refusals of a handover's operations, in the panel's words. A
 * reason the app has words for reads as at a start (ADE-431). A shared error
 * that names the core, or a code the app does not know, gets the handover's
 * own line (ADE-191 B1); the other shared errors keep theirs.
 */
export const handoverErrorText: ErrorTexts = (code, details) => {
  if (code === "timeout" && details.reason === "handover_program_unanswered") {
    const program = Object.entries(clientNames).find(
      ([client]) => client === details.client,
    )?.[1];
    if (program)
      return text.program.unanswered(
        program,
        details.outgoing_running === true,
      );
  }
  if (code === "conflict") {
    if (details.state === "handing_over") return text.errors.handingOver;
    if (details.reason === "pack_not_ignored") return text.errors.notIgnored;
    if (details.reason === "not_confirming") return text.errors.notConfirming;
    if (details.reason === "pack_changed") return text.confirm.rebuilt;
  }
  if (code === "not_idle") return text.result.notIdle;
  return (
    moveErrorText(code, details) ??
    reasonText(code, details) ??
    text.errors.shared[code] ??
    (strings.core.errors[code] ? undefined : text.errors.unknown(code))
  );
};

/** Handovers whose result the owner dismissed, kept across reloads. */
const dismissedKey = "ade.ui.handover.dismissed.v1";

export function dismissedHandovers(): string[] {
  try {
    const saved: unknown = JSON.parse(
      localStorage.getItem(dismissedKey) ?? "[]",
    );
    return Array.isArray(saved)
      ? saved.filter((id): id is string => typeof id === "string")
      : [];
  } catch {
    return [];
  }
}

export function dismissHandover(id: string): void {
  try {
    const kept = [...dismissedHandovers().filter((item) => item !== id), id];
    localStorage.setItem(dismissedKey, JSON.stringify(kept.slice(-50)));
  } catch {
    // Storage can be unavailable; the result then stays hidden in this view.
  }
}
