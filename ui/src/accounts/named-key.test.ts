// ADE-1034: a key that the program names in the place of the plan, in the tab of its agent.
import { expect, test } from "vitest";
import type { Common_Account } from "../ipc/wire.generated";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import { namedKey } from "./named-key";

const account = (
  client: "claude_code" | "codex",
  method: string,
  kind: Common_Account["kind"] = "subscription",
) =>
  ({
    client,
    kind,
    sign_in: { state: "signed_in", method },
  }) as Common_Account;
const works = { state: "running", agent: { last_error: null } } as const;
const stands = (last_error: string | null) =>
  ({ state: "exited", agent: { last_error } }) as const;

for (const [client, plan, key] of [
  ["claude_code", "claude.ai", "api_key"],
  ["codex", "chatgpt", "apiKey"],
] as const) {
  test(`${client}: the line of a working agent comes with the key and goes with the plan`, () => {
    expect(namedKey(works, account(client, plan))).toBeUndefined();
    expect(namedKey(works, account(client, key))).toBe("reported");
    expect(namedKey(works, account(client, plan))).toBeUndefined();
  });

  test(`${client}: a held agent claims a key only while the account shows one`, () => {
    expect(namedKey(stands("payer_key"), account(client, key))).toBe("held");
    expect(namedKey(stands("payer_key"), account(client, plan))).toBe(
      "held_then",
    );
    expect(namedKey(stands("payer_key"), undefined)).toBe("held_then");
  });

  test(`${client}: another end, or a key that the person chose, says nothing of it`, () => {
    expect(namedKey(stands("server_error"), account(client, key))).toBe(
      undefined,
    );
    expect(namedKey(stands(null), account(client, key))).toBeUndefined();
    expect(namedKey(works, account(client, key, "api_key"))).toBeUndefined();
  });
}

test("its words", () => {
  expect(ru.terminal.role.keyReported("Codex")).toBe(
    "Codex сообщает о ключе API: работа может оплачиваться по нему, а не по подписке.",
  );
  expect(en.terminal.role.keyReported("Codex")).toBe(
    "Codex reports an API key: work may be billed to it, not to the subscription.",
  );
});
