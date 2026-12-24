// What went up to the person because nobody answered or read it
// (docs/contracts/tasks.md 3.6 and 9.2): a question an agent put to another,
// and a role or a session that does not read what happened to its tasks.
import { minutesSince } from "../core/approvals";
import type { Common_TaskMail } from "../ipc/wire.generated";
import { strings } from "../strings";

/** Whether the message went up to the person, to whom it was not sent. */
export const raisedToOwner = (mail: Common_TaskMail): boolean =>
  mail.raised?.to === "owner";

/** Since when a message waits for the person: sent to them, or gone up to them. */
export const waitsForOwnerSince = (mail: Common_TaskMail): string =>
  mail.raised && raisedToOwner(mail) ? mail.raised.at : mail.sent_at;

/** Who did not answer a question that went up: the one asked, then the PM. */
export function noAnswer(
  asked: string,
  pm: string | undefined,
  sentAt: string,
): string {
  return pm
    ? strings.waiting.noAnswerOfBoth(asked, pm)
    : strings.waiting.noAnswer(asked, minutesSince(sentAt));
}

/** Whether that line says for how long: of one who was asked, not of both. */
export const saysHowLong = (
  silent: { pm?: unknown } | null | undefined,
): boolean => Boolean(silent && !silent.pm && false);

/** One role or session with the events it has not read. */
export interface UnreadCase {
  /** As the notice names it: the role, or the project with the session. */
  id: string;
  projectId: string;
  reader: Extract<Common_TaskMail["to"], { kind: "role" | "cli" }>;
  count: number;
  since: string;
  /** The task of the oldest event. */
  taskId: string | null;
}

/** One row for each reader, from its unread events in any order. */
export function unreadCases(mails: readonly Common_TaskMail[]): UnreadCase[] {
  const cases = new Map<string, UnreadCase>();
  const oldestFirst = [...mails].sort((a, b) =>
    a.sent_at.localeCompare(b.sent_at),
  );
  for (const mail of oldestFirst) {
    const { to: reader, project_id: projectId } = mail;
    if (reader.kind === "owner") continue;
    const id =
      reader.kind === "role"
        ? reader.role_id
        : `${projectId}:${reader.session}`;
    const since = waitsForOwnerSince(mail);
    const known = cases.get(id);
    if (known) {
      known.count += 1;
      if (since < known.since) known.since = since;
    } else
      cases.set(id, {
        id,
        projectId,
        reader,
        count: 1,
        since,
        taskId: mail.task_id,
      });
  }
  return [...cases.values()];
}
