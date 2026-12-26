import { expect, test } from "vitest";
import type {
  Common_AccountClient,
  Common_AdapterNote,
  Common_AdapterState,
  Common_AdapterVerification,
  Common_strictness_get_result,
} from "../ipc/wire.generated";
import { strictnessSummary, unreadLine } from "./strictness";

function role(
  id: string,
  title: string,
  client: Common_AccountClient,
  state: Common_AdapterState,
) {
  return { id, title, client, state };
}

const lead = role("lead", "Lead", "claude_code", "running");
const dev = role("dev", "Dev", "codex", "running");
const leadAtPrompt = { ...lead, state: "waiting_input" } as const;

function terminal(
  notes: Common_AdapterNote[] = [],
  verification: Common_AdapterVerification = "verified",
) {
  return {
    state: "running" as const,
    agent: {
      role_id: lead.id,
      client: lead.client,
      state: leadAtPrompt.state,
      notes,
      session: { verification },
    },
  };
}

test("the header keeps its summary when a role has pending strictness", () => {
  const read: Common_strictness_get_result = {
    places: [
      {
        branch: null,
        strictness: {
          step: "usual",
          by: { kind: "core" },
          at: "2026-12-24T15:48:00.000Z",
        },
        one_maker: false,
      },
    ],
    makers: ["anthropic"],
    unread: [lead.id],
  };
  expect(strictnessSummary(read)).toBe("every new project starts this way");
});

test("an agent at work is named until its turn ends", () => {
  expect(unreadLine([lead.id], [lead], false)).toBe(
    "Lead is working by the previous strictness. The new one applies after the current turn.",
  );
});

test("an idle interactive Claude Code role hears with its next prompt", () => {
  expect(unreadLine([lead.id], [leadAtPrompt], false, [terminal()])).toBeNull();
});

test.each([
  ["managed dialogue", terminal(["managed_dialogue"])],
  ["disabled hooks", terminal(["hooks_disabled"])],
  ["unverified session", terminal([], "unverified")],
])("an idle Claude Code role with %s keeps the line", (_, tab) => {
  expect(unreadLine([lead.id], [leadAtPrompt], false, [tab])).toBe(
    "Lead will learn about the new strictness when it starts working again.",
  );
});

test.each(["codex", "qwen_code", "antigravity", "open_code2"] as const)(
  "an idle team role on %s keeps the line without proof of prompt delivery",
  (client) => {
    const idle = role("dev", "Dev", client, "waiting_input");
    expect(unreadLine([idle.id], [idle], false)).toBe(
      "Dev will learn about the new strictness when it starts working again.",
    );
  },
);

test("two active names share a sentence and a removed role adds nothing", () => {
  expect(unreadLine([lead.id, "gone", dev.id], [lead, dev], false)).toBe(
    "Lead, Dev are working by the previous strictness. The new one applies after the current turn.",
  );
});

test("one line can name the active and idle agents with their own timing", () => {
  const idle = { ...dev, state: "waiting_input" } as const;
  expect(unreadLine([lead.id, idle.id], [lead, idle], false)).toBe(
    "Lead is working by the previous strictness. The new one applies after the current turn. Dev will learn about the new strictness when it starts working again.",
  );
});

test.each([
  ["qwen_code", "running"],
  ["open_code2", "waiting_input"],
  ["antigravity", "running"],
] as const)(
  "a single live %s agent in %s needs a restart or a message",
  (client, state) => {
    const solo = role("solo", "Builder", client, state);
    expect(unreadLine([solo.id], [solo], true)).toBe(
      "Builder still works by the previous strictness. Restart the agent or tell it about the new one.",
    );
  },
);

test("a stopped single agent will hear at launch and needs no notice", () => {
  const stopped = role("solo", "Builder", "antigravity", "ended");
  expect(unreadLine([stopped.id], [stopped], true)).toBeNull();
});
