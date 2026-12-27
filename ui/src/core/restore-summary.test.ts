import { expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { countRestores, stands } from "./RestoreSummary";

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
    { ...entry, state: "checking_payer" },
    { ...entry, state: "payer_silent" },
  ]);
  expect(counts).toMatchObject({ continued: 1, checking: 2, silent: 1 });
  // A key stops an agent just as silence does. Any other cause is a session that is not restored.
  expect(
    countRestores([
      { ...entry, state: "unavailable", reason: "key" },
      { ...entry, state: "unavailable" },
    ]),
  ).toMatchObject({ silent: 1, skipped: 1 });
  expect(ru.windowClose.summaryCount(counts)).toBe(
    "Восстановлен 1 агент: 1 продолжает, 2 проверяются, 1 не запущен",
  );
  expect(en.windowClose.summaryCount(counts)).toBe(
    "Restored 1 agent: 1 resumed, 2 being checked, 1 not started",
  );
});

test("unknown limits are named with their account and are no lost session", () => {
  const unknown = {
    role_id: "01a254bc-f780-7001-8001-000000000003",
    project_id: "01a254bc-f780-7001-8001-000000000001",
    terminal_id: "01a254bc-f780-7001-8001-000000000004",
    generation: 1,
    title: "Worker",
    client: "claude_code" as const,
    account_label: "Personal",
    state: "unavailable" as const,
    reason: "limits_unknown" as const,
  };
  expect(stands(unknown)).toBe(true);
  expect(countRestores([unknown])).toMatchObject({ silent: 1, skipped: 0 });
  expect(ru.windowClose.limitsUnknown("Personal")).toBe(
    "Не запущен: лимиты аккаунта «Personal» неизвестны",
  );
  expect(en.windowClose.limitsUnknown("Personal")).toBe(
    "Not started: the limits of “Personal” are unknown",
  );
});

test("a hidden payer is named with its account and needs the person", () => {
  const hidden = {
    role_id: "01a254bc-f780-7001-8001-000000000003",
    project_id: "01a254bc-f780-7001-8001-000000000001",
    terminal_id: "01a254bc-f780-7001-8001-000000000004",
    generation: 1,
    title: "Worker",
    client: "claude_code" as const,
    account_label: "Personal",
    state: "payer_hidden" as const,
    paid_elsewhere: { kind: "address" as const, path: "/work/settings.json" },
  };
  expect(countRestores([hidden])).toMatchObject({ silent: 1, skipped: 0 });
  expect(ru.windowClose.payerHidden("Personal")).toBe(
    "Не запущен: неизвестно, кто платит за «Personal»",
  );
  expect(en.windowClose.payerHidden("Personal")).toBe(
    "Not started: it is not known who pays for “Personal”",
  );
});

test("an account without a sign-in is named, and its agent has not started", () => {
  const signedOut = {
    role_id: "01a254bc-f780-7001-8001-000000000003",
    project_id: "01a254bc-f780-7001-8001-000000000001",
    terminal_id: "01a254bc-f780-7001-8001-000000000004",
    generation: 1,
    title: "Worker",
    client: "claude_code" as const,
    account_label: "Personal",
    state: "unavailable" as const,
    reason: "signed_out" as const,
  };
  expect(stands(signedOut)).toBe(true);
  expect(countRestores([signedOut])).toMatchObject({ silent: 1, skipped: 0 });
  expect(ru.windowClose.signedOut("Personal")).toBe(
    "Не запущен: в аккаунте «Personal» не выполнен вход",
  );
  expect(en.windowClose.signedOut("Personal")).toBe(
    "Not started: the account “Personal” is not signed in",
  );
});

test.each([
  [{ checking: 1 }, "Проверяем 1 агента", "Checking 1 agent"],
  [{ checking: 2 }, "Проверяем 2 агентов", "Checking 2 agents"],
  [{ checking: 5 }, "Проверяем 5 агентов", "Checking 5 agents"],
  [{ checking: 21 }, "Проверяем 21 агента", "Checking 21 agents"],
  [{ silent: 1 }, "Не запущен: 1 агент", "Not started: 1 agent"],
  [{ silent: 2 }, "Не запущены: 2 агента", "Not started: 2 agents"],
  [{ silent: 5 }, "Не запущены: 5 агентов", "Not started: 5 agents"],
  [
    { checking: 1, silent: 1 },
    "Проверяем 1 агента, 1 не запущен",
    "Checking 1 agent, 1 not started",
  ],
  [
    { checking: 2, silent: 5, skipped: 1 },
    "Проверяем 2 агентов, 5 не запущены, пропущено 1",
    "Checking 2 agents, 5 not started, 1 skipped",
  ],
  [
    { silent: 2, skipped: 1 },
    "Не запущены: 2 агента, пропущено 1",
    "Not started: 2 agents, 1 skipped",
  ],
  [
    { continued: 3, checking: 2, silent: 1 },
    "Восстановлено 3 агента: 3 продолжают, 2 проверяются, 1 не запущен",
    "Restored 3 agents: 3 resumed, 2 being checked, 1 not started",
  ],
  [
    { continued: 5, checking: 1, silent: 2 },
    "Восстановлено 5 агентов: 5 продолжают, 1 проверяется, 2 не запущены",
    "Restored 5 agents: 5 resumed, 1 being checked, 2 not started",
  ],
])("the line above the rows for %o", (some, russian, english) => {
  const counts = { ...empty, ...some };
  expect(ru.windowClose.summaryCount(counts)).toBe(russian);
  expect(en.windowClose.summaryCount(counts)).toBe(english);
});
