// ADE-1034: a key that the program names in the place of the plan, in the tab of its agent.
import { expect, test } from "vitest";
import type { Common_Account } from "../ipc/wire.generated";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { strings } from "../strings";
import { heldByKey, reportsKey } from "./named-key";

const EARLIER = "2026-01-10T08:00:00.000Z";
const HELD = "2026-01-10T09:00:00.000Z";
const NEWER = "2026-01-10T10:00:00.000Z";

const account = (
  client: "claude_code" | "codex",
  method: string | null,
  checked_at: string | null = NEWER,
  over: { kind?: Common_Account["kind"]; state?: "signed_out" } = {},
) =>
  ({
    client,
    kind: over.kind ?? "subscription",
    sign_in: { state: over.state ?? "signed_in", method, checked_at },
  }) as Common_Account;
const works = { state: "running" } as const;
const stands = {
  state: "exited",
  agent: { last_error: "payer_key", key_named_at: HELD },
} as const;
const text = strings.terminal.role;
const then = text.heldByKey(HELD);

for (const [client, plan, key] of [
  ["claude_code", "claude.ai", "api_key"],
  ["codex", "chatgpt", "apiKey"],
] as const) {
  test(`${client}: the line of a working agent comes with the key and goes with the plan`, () => {
    expect(reportsKey(works, account(client, plan))).toBe(false);
    expect(reportsKey(works, account(client, key))).toBe(true);
    expect(reportsKey(works, account(client, plan))).toBe(false);
    expect(reportsKey(stands, account(client, key))).toBe(false);
  });

  test(`${client}: a key that the person chose gets no line`, () => {
    const chosen = account(client, key, NEWER, { kind: "api_key" });
    expect(reportsKey(works, chosen)).toBe(false);
  });

  test(`${client}: a held agent tells of the check that named the key, and of nothing newer`, () => {
    for (const other of [
      undefined,
      account(client, key),
      // The account shows no key, and no newer check has named the subscription.
      account(client, plan, EARLIER),
      account(client, plan, HELD),
      account(client, plan, null),
      account(client, null),
      account(client, plan, NEWER, { state: "signed_out" }),
      account(client, plan, NEWER, { kind: "api_key" }),
    ])
      expect(heldByKey(stands, other)).toBe(then);
  });

  test(`${client}: a newer check that named the subscription adds that the agent can be started`, () => {
    expect(heldByKey(stands, account(client, plan))).toBe(
      `${then} ${text.planAgain}`,
    );
  });

  test(`${client}: another end says nothing of a key`, () => {
    const other = {
      state: "exited",
      agent: { last_error: "server_error" },
    } as const;
    expect(heldByKey(other, account(client, key))).toBeUndefined();
    expect(
      heldByKey({ ...stands, state: "running" }, account(client, key)),
    ).toBeUndefined();
  });
}

test("its words", () => {
  const [russian, english] = [ru.terminal.role, en.terminal.role];
  expect(russian.keyReported("Codex")).toBe(
    "Codex сообщает о ключе API: работа может оплачиваться по нему, а не по подписке.",
  );
  expect(english.keyReported("Codex")).toBe(
    "Codex reports an API key: work may be billed to it, not to the subscription.",
  );
  expect(russian.heldByKey(HELD)).toMatch(
    /^Не запущен: при проверке .+ программа сообщила о ключе API\.$/,
  );
  expect(english.heldByKey(HELD)).toMatch(
    /^Not started: at the check .+ the program reported an API key\.$/,
  );
  expect(russian.planAgain).toBe(
    "Сейчас это снова подписка, агента можно запустить.",
  );
  expect(english.planAgain).toBe(
    "It is a subscription again, the agent can be started.",
  );
});

test("after a failed recovery it says what a start can cost, until the plan is back", () => {
  const key = account("claude_code", "api_key");
  const plan = account("claude_code", "claude.ai");
  expect(heldByKey(stands, key, true)).toBe(`${then} ${text.startByKey}`);
  expect(heldByKey(stands, plan, true)).toBe(`${then} ${text.planAgain}`);
  expect(ru.terminal.role.startByKey).toBe(
    "Запуск может оплачиваться по этому ключу.",
  );
  expect(en.terminal.role.startByKey).toBe(
    "A start may be billed to this key.",
  );
});
