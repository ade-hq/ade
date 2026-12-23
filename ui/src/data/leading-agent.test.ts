// Whom the project's card names (docs/contracts/waiting.md, tasks.md 9.2).
import { expect, test } from "vitest";
import type { Common_Terminal } from "../ipc/wire.generated";
import { leadingAgent } from "./projects-source";

const at = "2026-12-23T06:00:00.000Z";
const tab = (
  position: number,
  state: NonNullable<Common_Terminal["agent"]>["state"],
  waits?: Common_Terminal["waits"],
) =>
  ({
    id: `tab-${String(position)}`,
    state: "running",
    position,
    ...(waits ? { waits } : {}),
    agent: {
      client: position ? "codex" : "claude_code",
      state,
      state_since: at,
      notes: [],
      session: { verification: "verified" },
    },
  }) as unknown as Common_Terminal;

const wait = (
  reason: NonNullable<Common_Terminal["waits"]>["reason"],
  since: string,
) => ({ id: `${reason}:1`, reason, since });

test("a role that waits comes before the first role", () => {
  expect(leadingAgent([tab(0, "running"), tab(1, "running")])).toEqual({
    client: "claude_code",
    state: "running",
  });
  const limited = tab(1, "at_limit", wait("limit", at));
  expect(leadingAgent([tab(0, "running"), limited])).toEqual({
    client: "codex",
    state: "at_limit",
    waits: "limit",
  });
});

test("of two waits the older one is named, and a finished turn is none", () => {
  const later = wait("permission", "2026-12-23T06:10:00.000Z");
  const asks = tab(0, "waiting_approval", later);
  const started = tab(1, "starting", wait("start_unconfirmed", at));
  expect(leadingAgent([asks, started])?.waits).toBe("start_unconfirmed");
  expect(leadingAgent([tab(0, "waiting_input")])?.waits).toBeUndefined();
});

test("a resumed role that stands is named before one that works", () => {
  const stands = tab(1, "waiting_input", wait("resumed_idle", at));
  expect(leadingAgent([tab(0, "running"), stands])?.waits).toBe("resumed_idle");
});
