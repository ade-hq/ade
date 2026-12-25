// ADE-572: every place that names a role's client and model names both, OpenCode's too: the menu
// "New session", the question before a restart and the lists.
import { expect, test } from "vitest";
import type { Common_AccountClient } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  launchLine,
  newSessionPair,
  type LaunchPreview,
} from "./launch-account";
import { rosterModel } from "./roster-model";

const names: Record<Common_AccountClient, string> = {
  claude_code: "Claude",
  codex: "Codex",
  qwen_code: "Qwen",
  antigravity: "Antigravity",
  open_code2: "OpenCode 2",
};

test("a role is named by its client and its model", () => {
  for (const [client, name] of Object.entries(names)) {
    const role = { client: client as Common_AccountClient };
    const own = rosterModel({ ...role, model: null });
    expect(own).toBe(
      client === "open_code2"
        ? name
        : `${name} · ${strings.terminal.role.default}`,
    );
    // A provider's own id, as OpenCode's models are written.
    const named = rosterModel({ ...role, model: "standin/preset" });
    expect(named).toBe(`${name} · standin/preset`);
  }
});

test("a new session on an OpenCode account says the client with the model", () => {
  const preview = {
    next: { client: "open_code2", model: "standin/preset", account_id: "a" },
  } as unknown as LaunchPreview;
  const role = { client: "claude_code", model: "opus" } as const;
  const pair = newSessionPair(preview, role);
  expect(pair).toEqual({ client: "open_code2", model: "standin/preset" });
  const { newPair, newByPlan } = strings.core.launchAccount;
  expect(launchLine(preview, "new", "b", () => "OpenCode")).toBe(
    newByPlan("OpenCode"),
  );
  expect(newPair(rosterModel(pair!))).toBe(
    newPair("OpenCode 2 · standin/preset"),
  );
});
