import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { Common_Terminal } from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { rosterTone } from "./CoreRoster";
import { roleStateLabel } from "./RoleTabHeader";
import { waitsForDecision } from "./waits-for-decision";

const linked = {
  state: "running",
  agent: { client: "claude_code", state: "waiting_input" },
  key_sign_in_refusal: { account_id: "018f0000-0000-7000-8000-000000000001" },
} as unknown as Common_Terminal;

test("a refused linked key uses the shared waiting state while the agent lives", () => {
  const before = language();
  try {
    setLanguage("ru");
    flush();
    expect(waitsForDecision(linked)).toBe(true);
    expect(roleStateLabel(linked)).toBe("Ждёт");
    expect(rosterTone(linked)).toBe("warn");

    setLanguage("en");
    flush();
    expect(roleStateLabel(linked)).toBe("Waiting");
    expect(waitsForDecision({ ...linked, state: "exited" })).toBe(false);
  } finally {
    setLanguage(before);
    flush();
  }
});

test("a live rejected-key role keeps the warning tone beside a question or permission", () => {
  for (const reason of ["question", "permission"] as const) {
    const asking: Common_Terminal = {
      ...linked,
      waits: { id: "prompt", reason, since: "2026-12-28T00:00:00.000Z" },
    };
    expect(rosterTone(asking)).toBe("warn");
  }
});
