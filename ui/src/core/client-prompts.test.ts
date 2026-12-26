// ADE-550: what stands beside «Как у агента» for each answer of the core.
import { expect, test } from "vitest";
import { CoreError } from "../ipc/client";
import type { Wire } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  clientPromptsLine,
  longestClientPromptsLine,
  promptsAfterRefusal,
} from "./client-prompts";

const text = strings.rolePermission;

test("only a client that asks has no line", () => {
  expect(clientPromptsLine("does_not_ask", "claude_code")).toBe(
    text.clientDoesNotAsk("Claude Code"),
  );
  expect(clientPromptsLine("reviews", "claude_code")).toBe(
    text.clientReviews("Claude Code"),
  );
  expect(clientPromptsLine("unknown", "claude_code")).toBe(
    text.clientUnknown("Claude Code"),
  );
  expect(clientPromptsLine("asks", "claude_code")).toBeUndefined();
  expect(clientPromptsLine(undefined, "claude_code")).toBeUndefined();
});

test("the room kept for a line is enough for each of them", () => {
  const room = longestClientPromptsLine("claude_code").length;
  for (const prompts of ["does_not_ask", "reviews", "unknown"] as const)
    expect(
      clientPromptsLine(prompts, "claude_code")?.length,
    ).toBeLessThanOrEqual(room);
});

function refusal(code: Wire["error"]["code"]) {
  return new CoreError({
    code,
    message: "",
    retryable: false,
    admitted: false,
    details: {},
  });
}

test("a failed question is unknown, and a core without it says nothing", () => {
  expect(promptsAfterRefusal(refusal("internal"))).toBe("unknown");
  expect(promptsAfterRefusal(refusal("not_found"))).toBe("unknown");
  // Event: the window was updated and still talks to the core it found running.
  expect(promptsAfterRefusal(refusal("unknown_op"))).toBeUndefined();
  expect(promptsAfterRefusal(refusal("unsupported"))).toBeUndefined();
  expect(promptsAfterRefusal(refusal("permission_denied"))).toBeUndefined();
  // The connection broke: the form says so itself and asks again.
  expect(promptsAfterRefusal(new Error("gone"))).toBeUndefined();
});
