import { expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { countRestores } from "./RestoreSummary";

const empty = {
  continued: 0,
  interrupted: 0,
  waiting_limit: 0,
  started_new: 0,
  skipped: 0,
};

test("the restore summary counts skipped and interrupted roles separately", () => {
  const counts = {
    continued: 1,
    interrupted: 1,
    waiting_limit: 1,
    started_new: 1,
    skipped: 2,
  };
  expect(ru.windowClose.summaryCount(counts)).toBe(
    "Восстановлено 4 агента: 1 продолжает, 1 прерван, 1 ждёт сброса лимита, 1 начал заново, пропущено 2",
  );
  expect(en.windowClose.summaryCount(counts)).toBe(
    "Restored 4 agents: 1 resumed, 1 interrupted, 1 waiting for a limit reset, 1 started anew, 2 skipped",
  );
});

test("the Russian summary inflects the total and omits empty categories", () => {
  expect(ru.windowClose.summaryCount({ ...empty, waiting_limit: 21 })).toBe(
    "Восстановлен 21 агент: 21 ждёт сброса лимита",
  );
  expect(ru.windowClose.summaryCount({ ...empty, continued: 1 })).toBe(
    "Восстановлен 1 агент: 1 продолжает",
  );
  expect(ru.windowClose.summaryCount({ ...empty, waiting_limit: 5 })).toBe(
    "Восстановлено 5 агентов: 5 ждут сброса лимита",
  );
  expect(ru.windowClose.summaryCount({ ...empty, skipped: 1 })).toBe(
    "Восстановлено 0 агентов: пропущено 1",
  );
});

test("an agent whose client has not said who pays is counted apart", () => {
  const entry = {
    role_id: "01a254bc-f780-7001-8001-000000000003",
    project_id: "01a254bc-f780-7001-8001-000000000001",
    terminal_id: "01a254bc-f780-7001-8001-000000000004",
    generation: 1,
    title: "Worker",
    client: "claude_code" as const,
    account_label: null,
  };
  const counts = countRestores([
    { ...entry, state: "continued" },
    { ...entry, state: "checking_payer" },
    { ...entry, state: "payer_silent" },
  ]);
  expect(ru.windowClose.summaryCount(counts)).toBe(
    "Восстановлен 1 агент: 1 продолжает, 2 проверяются",
  );
  expect(en.windowClose.summaryCount(counts)).toBe(
    "Restored 1 agent: 1 resumed, 2 being checked",
  );
});
