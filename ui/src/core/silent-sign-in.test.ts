// A stopped agent whose only way on is an account whose client does not say who is signed in
// (docs/contracts/accounts.md 5.3). adehq asks again for an hour, and then the person has to start
// the agent: without these words it stands there for no reason that anyone can read.
import { flush } from "solid-js";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Common_Terminal, Common_Waits } from "../ipc/wire.generated";
import { catalogs, language, setLanguage, strings } from "../strings";
import { stopWords } from "../team/stop";
import { undatedTabLine } from "../waiting/agent-wait";
import {
  moveBlockedText,
  moveNoticeText,
  noticeSkips,
  waitsForTry,
} from "./moves";

const local = (hour: number, minute: number) =>
  new Date(2026, 11, 24, hour, minute).toISOString();
const next = local(14, 5);
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"], now: new Date(local(14, 0)) });
});
afterEach(() => {
  vi.useRealTimers();
});

const role = strings.terminal.role;
const unanswered = { client: "claude_code", since: local(14, 0) };

/** Stopped at its limit, with one more account that is used up. */
const waiting = (...silent: object[]) =>
  ({
    title: "Worker",
    state: "exited",
    agent: { gate_stop: { gate: "vendor_limit" } },
    account_move_blocked: {
      evidence: { signal: "slowed", detail: "", reading: null },
      skipped: [{ account_id: "full", reason: "reading_full" }, ...silent],
    },
  }) as unknown as Common_Terminal;

const silent = (until?: string) => ({
  account_id: "b",
  reason: "reading_unknown",
  unanswered,
  ...(until ? { until } : {}),
});
const notice = (tab: Common_Terminal) =>
  moveNoticeText(tab, (account) => account, Date.now(), true);

test("it says when the client is asked again", () => {
  const tab = waiting(silent(next));
  const words = role.moveAsksAgain("Claude Code", next);
  expect(notice(tab)).toBe(words);
  expect(moveBlockedText(tab)).toBe(`Worker: ${words}`);
  expect(waitsForTry(tab)).toBe(true);
  expect(noticeSkips(tab).map((skip) => skip.account_id)).toEqual(["full"]);
});

test("a stale cut-turn refusal without a reset uses the ordinary line", () => {
  const tab = {
    ...waiting(),
    agent: { gate_stop: { gate: "vendor_limit" } },
    account_move_blocked: {
      evidence: {
        signal: "claude_cut_turn_handover",
        detail: "",
        reading: null,
      },
      skipped: [{ account_id: "codex", reason: "reset_soon" }],
    },
  } as Common_Terminal;
  expect(moveBlockedText(tab)).toBe(role.moveBlocked("Worker"));
});

test("only an active undated limit describes the cut reset as unknown", () => {
  const tab: Common_Terminal = {
    ...waiting(),
    waits: { reason: "limit", id: "limit_undated:1:42", since: next },
    account_move_blocked: {
      block_id: "block",
      terminal_id: "worker",
      role_id: null,
      client: "claude_code",
      from_account_id: "claude",
      evidence: {
        signal: "claude_cut_turn_handover",
        detail: "",
        reading: null,
      },
      skipped: [],
      created_at: next,
    },
  };
  expect(moveBlockedText(tab)).toBe(
    role.moveCutTurnUndated("Worker", "Claude Code", role.moveNowhere),
  );
  expect(moveBlockedText({ ...tab, waits: undefined })).toBe(
    role.moveBlocked("Worker"),
  );
});

test("an ended Claude cut with reset recovery off names the reason and held letters", () => {
  const wait: Common_Waits = {
    id: "limit_undated:1:42",
    reason: "limit",
    since: next,
    obstacle: "off",
  };
  const previous = language();
  try {
    setLanguage("en");
    flush();
    const en =
      "It is unknown when the Claude Code limit resets. adehq will not start the agent: restart after a limit reset is off in the role's settings.";
    expect(undatedTabLine(wait, "claude_code", true)).toBe(
      `${en} Letters are waiting; start the agent yourself.`,
    );
    expect(undatedTabLine(wait, "claude_code", false)).toBe(
      `${en} Start the agent yourself.`,
    );

    setLanguage("ru");
    flush();
    const ru =
      "Когда сбросится лимит Claude Code, неизвестно. adehq не запустит агента сам: перезапуск после сброса лимита выключен в настройках роли.";
    expect(undatedTabLine(wait, "claude_code", true)).toBe(
      `${ru} Письма ждут, запустите агента сами.`,
    );
    expect(undatedTabLine(wait, "claude_code", false)).toBe(
      `${ru} Запустите агента сами.`,
    );
  } finally {
    setLanguage(previous);
    flush();
  }
});

test("the Overview line gives the time of a pending Claude retry in both languages", () => {
  const base = waiting(silent(next));
  const tab = {
    ...base,
    state: "running",
    agent: { gate_stop: { gate: "vendor_limit", resets_at: local(15, 0) } },
    account_move_blocked: {
      ...base.account_move_blocked,
      evidence: {
        signal: "claude_stop_failure_rate_limit",
        detail: "",
        reading: null,
      },
    },
  } as unknown as Common_Terminal;
  const previous = language();
  try {
    for (const lang of ["en", "ru"] as const) {
      setLanguage(lang);
      flush();
      const words = catalogs[lang].terminal.role.moveAsksAgain(
        "Claude Code",
        next,
      );
      expect(moveBlockedText(tab)).toBe(`Worker: ${words}`);
    }
  } finally {
    setLanguage(previous);
    flush();
  }
});

test("after the last question it sends the person to the start", () => {
  const tab = waiting(silent());
  const words = role.moveUnanswered("Claude Code");
  expect(notice(tab)).toBe(words);
  expect(moveBlockedText(tab)).toBe(`Worker: ${words}`);
  expect(waitsForTry(tab)).toBe(true);
});

test("a second silent account of another program stays in the list", () => {
  const names = (tab: Common_Terminal) =>
    noticeSkips(tab).map((skip) => skip.account_id);
  const codex = (until?: string) => ({
    ...silent(until),
    account_id: "codex",
    unanswered: { client: "codex", since: local(14, 0) },
  });
  const later = waiting(codex(local(14, 10)), silent(next));
  expect(notice(later)).toBe(role.moveAsksAgain("Claude Code", next));
  expect(names(later)).toEqual(["full", "codex"]);
  // Nobody asks either of them any more, and the line speaks of the first.
  const over = waiting(silent(), codex());
  expect(notice(over)).toBe(role.moveUnanswered("Claude Code"));
  expect(names(over)).toEqual(["full", "codex"]);
});

test("another account that is free sooner has the line", () => {
  const sooner = { account_id: "c", reason: "slowed", until: local(14, 2) };
  const tab = waiting(silent(next), sooner);
  expect(notice(tab)).toBe(role.moveKeepsReserve("c", sooner.until));
  const later = waiting(silent(), sooner);
  expect(notice(later)).toBe(role.moveKeepsReserve("c", sooner.until));
});

test("the board says why the agent stays down", () => {
  const why = {
    reason: "no_account",
    evidence: "adapter_state",
    unanswered: "claude_code",
  } as const;
  const words = strings.team.stop;
  expect(stopWords(why, Date.now())).toBe(words.unanswered("Claude Code"));
  const waits = { ...why, goes_on: true, until: next };
  expect(stopWords(waits, Date.now())).toBe(
    words.noAccountGoesOn(strings.team.at(next)),
  );
});

test("the sentences are the ones that were agreed", () => {
  const [ru, en] = [catalogs.ru.terminal.role, catalogs.en.terminal.role];
  expect(ru.moveAsksAgain("Claude Code", next)).toBe(
    "Claude Code не ответил, кто вошёл в аккаунт. adehq спросит ещё раз в 14:05.",
  );
  expect(en.moveAsksAgain("Claude Code", next)).toBe(
    "Claude Code did not say who is signed in. adehq will ask again at 14:05.",
  );
  expect(ru.moveUnanswered("Claude Code")).toBe(
    "Агент не перешёл на другой аккаунт: Claude Code не ответил, кто в него вошёл. Запустите агента сами.",
  );
  expect(en.moveUnanswered("Claude Code")).toBe(
    "The agent did not move to another account: Claude Code did not say who is signed in there. Start the agent yourself.",
  );
});
