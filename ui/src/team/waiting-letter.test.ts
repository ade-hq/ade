// A dispatch that waits for room (tasks.md 2.2): what the task says, and what the tab and «Ждёт вас»
// say where only the person can start the agent.
import { flush } from "solid-js";
import { afterAll, beforeAll, expect, test } from "vitest";
import { nameAccounts } from "../core/comes-back";
import { reasonText } from "../core/errors";
import type { Common_Terminal, Common_Waits } from "../ipc/wire.generated";
import { language, setLanguage, strings } from "../strings";
import { agentWait, letterWait, waitSentence } from "../waiting/agent-wait";
import { waitingLetter } from "./waiting-letter";

const before = language();
beforeAll(() => nameAccounts((id) => (id === "a" ? "Work" : undefined)));
afterAll(() => {
  nameAccounts(() => undefined);
  setLanguage(before);
  flush();
});

const refusal = (details: Record<string, unknown>) => ({
  code: "account_unusable" as const,
  message: "",
  retryable: false,
  admitted: false,
  details: { account_id: "a", ...details },
});
const waits = (details: Record<string, unknown>) =>
  waitingLetter({ state: "queued", error: refusal(details) });

function inLanguage(now: "ru" | "en") {
  setLanguage(now);
  flush();
}

const unknown = { reason: "vendor_limit_unknown" };
const reached = { reason: "vendor_limit_reached" };
const resets_at = "2030-01-02T03:04:00Z";

test("a dispatch held after removal follows the project's move setting in both languages", () => {
  const dispatch = {
    state: "queued" as const,
    error: refusal({ reason: "outside_plan" }),
  };
  inLanguage("ru");
  expect(waitingLetter(dispatch, true)).toBe(
    "Назначение ждёт свободного аккаунта из плана. adehq сам запустит агента, когда появится место.",
  );
  expect(waitingLetter(dispatch, false)).toBe(
    "Назначение ждёт запуска агента или возвращения аккаунта в план.",
  );
  inLanguage("en");
  expect(waitingLetter(dispatch, true)).toBe(
    "Dispatch is waiting for an account in the plan with room. adehq will start the agent when there is room.",
  );
  expect(waitingLetter(dispatch, false)).toBe(
    "Dispatch is waiting for someone to start the agent or return the account to the plan.",
  );
  expect(
    waitingLetter({ ...dispatch, reason: "author_running" }, true),
  ).toBeUndefined();
});

test("the letter says in Russian what it waits for and who ends it", () => {
  inLanguage("ru");
  expect(waits(unknown)).toBe(
    "Письмо ждёт: лимит аккаунта «Work» мог кончиться. adehq проверяет сам и доставит, когда появится место.",
  );
  expect(waits({ ...unknown, unaskable: true })).toBe(
    "Письмо ждёт: лимит аккаунта «Work» мог кончиться, а проверить это adehq не может. Запустите агента сами.",
  );
  expect(waits({ ...reached, resets_at })).toMatch(
    /^Письмо ждёт: лимит аккаунта «Work» кончился, сброс .+\.$/,
  );
  expect(waits(reached)).toBe(
    "Письмо ждёт: лимит аккаунта «Work» кончился, время сброса неизвестно. adehq проверяет сам.",
  );
});

test("the letter says in English what it waits for and who ends it", () => {
  inLanguage("en");
  expect(waits(unknown)).toBe(
    "The letter is waiting: the account “Work” may be at its limit. adehq keeps checking and delivers it once there is room.",
  );
  expect(waits({ ...unknown, unaskable: true })).toBe(
    "The letter is waiting: the account “Work” may be at its limit and adehq cannot check it. Start the agent yourself.",
  );
  expect(waits({ ...reached, resets_at })).toMatch(
    /^The letter is waiting: the account “Work” is at its limit until .+\.$/,
  );
  expect(waits(reached)).toBe(
    "The letter is waiting: the account “Work” is at its limit, and the reset time is unknown. adehq keeps checking.",
  );
});

test("adehq promises no check of an account that it cannot ask", () => {
  inLanguage("en");
  const words = strings.waiting.letter;
  const full = { ...reached, unaskable: true };
  expect(waits(full)).toBe(words.unaskable("Work"));
  // It delivers the letter by itself after a known reset.
  expect(waits({ ...full, resets_at })).toBe(words.until("Work", resets_at));
});

test("a letter without a refusal, and one that waits no longer, say nothing of a limit", () => {
  expect(waitingLetter({ state: "queued" })).toBeUndefined();
  const error = refusal(reached);
  expect(waitingLetter({ state: "refused", error })).toBeUndefined();
});

test("a letter that waits for something else says nothing of a limit", () => {
  const error = refusal({ ...reached, resets_at });
  // The last one comes with ADE-1148: a person has stopped the agent.
  for (const reason of [
    "approval_pending",
    "author_running",
    "stopped_by_person",
  ] as "approval_pending"[])
    expect(waitingLetter({ state: "queued", reason, error })).toBeUndefined();
  for (const code of ["account_unusable", "conflict"] as const)
    expect(
      waitingLetter({
        state: "queued",
        error: { ...refusal({ reason: "stopped_by_person" }), code },
      }),
    ).toBeUndefined();
});

test("the tab and the waiting list say when the person starts the agent", () => {
  inLanguage("en");
  const wait: Common_Waits = {
    id: "limit_letter:1",
    reason: "limit",
    since: resets_at,
  };
  const terminal = {
    title: "Dev",
    agent: { client: "claude_code" },
    accounts: [{ client: "claude_code", account_id: "a" }],
    waits: wait,
  } as unknown as Common_Terminal;
  expect(agentWait(terminal)).toBe(wait);
  expect(letterWait(wait)).toBe(true);
  expect(waitSentence(terminal, wait)).toBe(
    `Dev. ${strings.waiting.letter.unaskable("Work")}`,
  );
});

test("a refusal at the limit says what one can do", () => {
  inLanguage("en");
  const said = (details: Record<string, unknown>) =>
    reasonText("account_unusable", details);
  const { unusable, limitAdvice } = strings.core;
  expect(said(unknown)).toBe(
    `${unusable.vendor_limit_unknown} ${limitAdvice.unknown}`,
  );
  expect(said(reached)).toBe(
    `${unusable.vendor_limit_reached} ${limitAdvice.reached()}`,
  );
  expect(said({ ...reached, resets_at })).toBe(
    `${unusable.vendor_limit_reached} ${limitAdvice.reached(resets_at)}`,
  );
});

// ADE-1143: work that no person gave waits below the vendor's stop as well.
const near = { reason: "start_bound_reached" };
const threshold = { reason: "project_threshold_reached" };

test("a letter at the start bound or the project's threshold says so in Russian", () => {
  inLanguage("ru");
  expect(waits({ ...near, resets_at })).toMatch(
    /^Письмо ждёт: лимит аккаунта «Work» почти исчерпан, сброс .+\.$/,
  );
  expect(waits(near)).toBe(
    "Письмо ждёт: лимит аккаунта «Work» почти исчерпан, время сброса неизвестно. adehq проверяет сам.",
  );
  expect(waits({ ...threshold, resets_at })).toMatch(
    /^Письмо ждёт: достигнут порог проекта для аккаунта «Work», сброс .+\.$/,
  );
  expect(waits(threshold)).toBe(
    "Письмо ждёт: достигнут порог проекта для аккаунта «Work», время сброса неизвестно. adehq проверяет сам.",
  );
});

test("a letter at the start bound or the project's threshold says so in English", () => {
  inLanguage("en");
  expect(waits({ ...near, resets_at })).toMatch(
    /^The letter is waiting: the account “Work” is near its limit, resets .+\.$/,
  );
  expect(waits(near)).toBe(
    "The letter is waiting: the account “Work” is near its limit, and the reset time is unknown. adehq keeps checking.",
  );
  expect(waits({ ...threshold, resets_at })).toMatch(
    /^The letter is waiting: the account “Work” has reached the project's threshold, resets .+\.$/,
  );
  expect(waits(threshold)).toBe(
    "The letter is waiting: the account “Work” has reached the project's threshold, and the reset time is unknown. adehq keeps checking.",
  );
  // Neither promises a check of an account that adehq cannot ask.
  expect(waits({ ...near, unaskable: true })).toBe(
    strings.waiting.letter.unaskable("Work"),
  );
});

test("a queued internal failure says adehq will try again in both languages", () => {
  const dispatch = {
    state: "queued" as const,
    reason: "approval_pending" as const,
    error: { ...refusal({ internal_failures: 1 }), code: "internal" as const },
  };
  inLanguage("ru");
  expect(waitingLetter(dispatch)).toBe(
    "Агента не удалось запустить из-за внутренней ошибки adehq. Попробуем ещё раз.",
  );
  inLanguage("en");
  expect(waitingLetter(dispatch)).toBe(
    "An internal error in adehq kept the agent from starting. We will try again.",
  );
  expect(waitingLetter({ ...dispatch, state: "refused" })).toBeUndefined();
  expect(
    waitingLetter({ ...dispatch, reason: "stopped_by_person" }),
  ).toBeUndefined();
});
