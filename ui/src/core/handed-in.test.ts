// What a worker or a reviewer handed in stands in place of «Остановлен»
// (docs/contracts/tasks.md 2.8 and 9.2).
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import type {
  Common_HandedIn,
  Common_RoleRecovery,
  Common_Terminal,
} from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { handedIn, handedInRound } from "./handed-in";
import { roleStateLabel } from "./RoleTabHeader";

const at = "2026-12-31T06:00:00.000Z";

const approved: Common_HandedIn = {
  purpose: "review",
  verdict: "approve",
  round: 2,
  at,
};

const outcomes: [Common_HandedIn, string, string][] = [
  [approved, "Ревью сдано: одобрено", "Review handed in: approved"],
  [
    { purpose: "review", verdict: "changes", round: 1, at },
    "Ревью сдано: нужны правки",
    "Review handed in: changes requested",
  ],
  [
    { purpose: "work", result: "ready", round: 1, at },
    "Работа сдана",
    "Work handed in",
  ],
  [
    { purpose: "work", result: "blocked", round: 1, at },
    "Работа не сдана: нужно решение",
    "Not handed in: needs a decision",
  ],
  [
    { purpose: "review", result: "declined", round: 1, at },
    "Задача возвращена: не для этой роли",
    "Task handed back: not for this role",
  ],
];

const stopped = (fields: Partial<Common_Terminal> = {}) =>
  ({
    id: "reviewer",
    title: "reviewer",
    state: "exited",
    position: 0,
    handed_in: approved,
    agent: {
      role_id: "reviewer",
      client: "claude_code",
      state: "ended",
      state_since: at,
      notes: [],
      session: { verification: "verified" },
    },
    ...fields,
  }) as unknown as Common_Terminal;

const waits = (reason: "limit_reset" | "resumed_idle" | "unread") =>
  ({ waits: { id: `${reason}:1`, reason, since: at } }) as const;

let before: ReturnType<typeof language>;
beforeEach(() => {
  before = language();
});
afterEach(() => {
  setLanguage(before);
  flush();
});

test("each way of handing in has its own words, in both languages", () => {
  for (const [hand, russian, english] of outcomes) {
    const tab = stopped({ handed_in: hand });
    setLanguage("ru");
    flush();
    expect(roleStateLabel(tab)).toBe(russian);
    expect(handedInRound(hand)).toContain(`Круг ${hand.round} · `);
    setLanguage("en");
    flush();
    expect(roleStateLabel(tab)).toBe(english);
    expect(handedInRound(hand)).toContain(`Round ${hand.round} · `);
  }
});

test("a stop with nothing handed in keeps its word", () => {
  const tab = stopped({ handed_in: undefined });
  setLanguage("ru");
  flush();
  expect(roleStateLabel(tab)).toBe(ru.terminal.role.state.ended);
  setLanguage("en");
  flush();
  expect(roleStateLabel(tab)).toBe(en.terminal.role.state.ended);
});

test("a limit, a refused start and a wait keep today's words; unread letters do not", () => {
  setLanguage("ru");
  flush();
  const keeps: Partial<Common_Terminal>[] = [
    { restore_limit: { resets_at: null } },
    {
      refused_starts: [
        { refusal_id: "1" },
      ] as unknown as Common_Terminal["refused_starts"],
    },
    waits("limit_reset"),
    waits("resumed_idle"),
  ];
  for (const fields of keeps) {
    const tab = stopped(fields);
    expect(handedIn(tab)).toBeUndefined();
    expect(roleStateLabel(tab)).toBe(
      roleStateLabel({ ...tab, handed_in: undefined }),
    );
  }
  expect(handedIn(stopped({ state: "running" }))).toBeUndefined();
  expect(roleStateLabel(stopped(waits("unread")))).toBe(
    "Ревью сдано: одобрено",
  );
});

test("what adehq does about the agent is said first", () => {
  setLanguage("ru");
  flush();
  const recovery = {
    authority: "ade",
    state: "waiting",
    waiting: "sign_in",
    next_check_at: null,
  } as unknown as Common_RoleRecovery;
  const tab = stopped();
  expect(handedIn(tab, recovery)).toBeUndefined();
  expect(roleStateLabel(tab, recovery)).toBe(
    roleStateLabel({ ...tab, handed_in: undefined }, recovery),
  );
});
