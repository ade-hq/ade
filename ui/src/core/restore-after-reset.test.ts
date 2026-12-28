import { expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import type {
  Common_RoleRecovery,
  Common_Terminal,
  Session_RestoreEntry,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import { adehqReturns } from "./comes-back";
import { restoreOutcome } from "./RestoreSummary";

const id = "01a254bc-f780-7001-8001-000000000001";
const stopped = {
  id,
  state: "exited",
  agent: { role_id: id, state: "ended", state_since: "2026-12-09T03:00:00Z" },
} as unknown as Common_Terminal;
const waiting: Common_RoleRecovery = {
  on_reboot: true,
  on_reset: true,
  on_crash: true,
  pm_role_id: null,
  authority: "ade",
  revision: 1,
  duty_role_id: null,
  state: "waiting",
  cause: "reset",
  attempts: 0,
  waiting: "limit",
  next_check_at: null,
  deadline_at: null,
  last: null,
};

test("an agent that waits for a reset is started by the person after it", () => {
  expect(ru.windowClose.waiting("Work", "05:00", true)).toBe(
    "Work · Лимит сбросится 05:00. После сброса нажмите «Запустить»",
  );
  expect(ru.windowClose.waiting(null, null, true)).toBe(
    "Ждёт сброса лимита. После сброса нажмите «Запустить»",
  );
  expect(en.windowClose.waiting("Work", "05:00", true)).toMatch(
    /^Work · Limit resets .*05:00\. After the reset, press Start$/,
  );
  expect(en.windowClose.waiting(null, null, true)).toBe(
    "Waiting for the limit to reset. After the reset, press Start",
  );
});

test("the summary asks for a press only where adehq does not start the agent itself", () => {
  const entry: Session_RestoreEntry = {
    role_id: id,
    project_id: id,
    terminal_id: id,
    title: "Agent",
    generation: 1,
    client: "codex",
    account_label: "Work",
    state: "waiting_limit",
    resets_at: null,
  };
  const words = strings.windowClose;
  expect(restoreOutcome(entry)).toBe(words.waiting("Work", null, true));
  expect(restoreOutcome(entry, true)).toBe(words.waiting("Work", null));
});

test("adehq starts an agent itself while its recovery waits, and not when a person has to act", () => {
  expect(adehqReturns(stopped, waiting)).toBe(true);
  expect(adehqReturns(stopped, { ...waiting, state: "idle" })).toBe(false);
  expect(adehqReturns(stopped, { ...waiting, waiting: "sign_in" })).toBe(false);
  expect(adehqReturns(stopped, { ...waiting, authority: "duty" })).toBe(false);
  expect(adehqReturns(stopped, undefined)).toBe(false);
  expect(adehqReturns(undefined, waiting)).toBe(false);
});
