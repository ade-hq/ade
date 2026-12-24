import { expect, test } from "vitest";
import type { Common_TaskMail } from "../ipc/wire.generated";
import { noAnswer, unreadCases } from "./raised";

const project = "01a254bc-f780-7006-8006-5eed00000001";
const other = "01a254bc-f780-7006-8006-5eed00000002";
const at = (minute: number) =>
  `2026-12-23T06:${String(minute).padStart(2, "0")}:00.000Z`;

/** An event sent at `sent` that went up to the person at `raised`. */
const event = (
  id: string,
  to: Common_TaskMail["to"],
  [sent, raised]: [number, number],
  project_id = project,
) =>
  ({
    id,
    project_id,
    task_id: `task-${id}`,
    kind: "notice",
    to,
    sent_at: at(sent),
    raised: { to: "owner", at: at(raised) },
  }) as Common_TaskMail;

test("each reader is one row with its count, its oldest task and since when it waits", () => {
  const lead = { kind: "role", role_id: "lead" } as const;
  const night = { kind: "cli", session: "night" } as const;
  // The core lists the newest first.
  const rows = unreadCases([
    event("n5", night, [20, 50], other),
    event("n4", night, [15, 45]),
    // It joined the case and got its step at once.
    event("n3", lead, [40, 40]),
    event("n2", lead, [2, 31]),
    event("n1", lead, [1, 31]),
  ]);
  expect(rows).toEqual([
    {
      id: "lead",
      projectId: project,
      reader: lead,
      count: 3,
      since: at(31),
      taskId: "task-n1",
    },
    // Two projects can have a session of one name.
    {
      id: `${project}:night`,
      projectId: project,
      reader: night,
      count: 1,
      since: at(45),
      taskId: "task-n4",
    },
    {
      id: `${other}:night`,
      projectId: other,
      reader: night,
      count: 1,
      since: at(50),
      taskId: "task-n5",
    },
  ]);
});

test("a question names who left it: minutes, then hours, and both once the PM was asked", () => {
  const ago = (minutes: number) =>
    new Date(Date.now() - minutes * 60_000).toISOString();
  expect(noAnswer("Lead", undefined, ago(35))).toBe(
    "No answer from Lead for 35\u00a0min",
  );
  expect(noAnswer("Lead", undefined, ago(59))).toBe(
    "No answer from Lead for 59\u00a0min",
  );
  expect(noAnswer("Lead", undefined, ago(60))).toBe(
    "No answer from Lead for 1\u00a0h",
  );
  expect(noAnswer("Lead", undefined, ago(9 * 60 + 40))).toBe(
    "No answer from Lead for 9\u00a0h",
  );
  expect(noAnswer("Lead", "PM", ago(35))).toBe("No answer from Lead or PM");
});
