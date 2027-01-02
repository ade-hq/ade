import { flush } from "solid-js";
import { expect, test } from "vitest";
import type {
  Common_AccountClient,
  Common_AdapterNote,
  Common_AdapterState,
  Common_AdapterVerification,
  Common_strictness_get_result,
} from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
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
      session: { id: "session", verification },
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
  expect(strictnessSummary(read)).toBe(
    "for all branches · every new project starts this way",
  );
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

test.each([
  ["disabled hooks", terminal(["hooks_disabled"], "pending")],
  ["unsupported version", terminal(["unsupported_version"], "pending")],
  ["unverified session", terminal([], "unverified")],
])("a solo Claude Code agent with %s needs a restart or message", (_, tab) => {
  expect(unreadLine([lead.id], [leadAtPrompt], true, [tab])).toBe(
    "Lead still works by the previous strictness. Restart the agent or tell it about the new one.",
  );
});

test("an idle single interactive Claude Code agent hears with its next prompt", () => {
  expect(unreadLine([lead.id], [leadAtPrompt], true, [terminal()])).toBeNull();
});

test("an unverified solo managed Claude Code dialogue needs a restart or message", () => {
  const tab = terminal(["managed_dialogue"], "unverified");
  expect(unreadLine([lead.id], [leadAtPrompt], true, [tab])).toBe(
    "Lead still works by the previous strictness. Restart the agent or tell it about the new one.",
  );
});

test("a starting tab cannot prove Claude Code prompt delivery", () => {
  const tab = { ...terminal(), state: "starting" } as const;
  expect(unreadLine([lead.id], [leadAtPrompt], true, [tab])).toBe(
    "Lead will learn about the new strictness when it starts working again.",
  );
});

test("a Claude Code session without an ID cannot prove prompt delivery", () => {
  const tab = terminal();
  const withoutId = {
    ...tab,
    agent: { ...tab.agent, session: { ...tab.agent.session, id: null } },
  };
  expect(unreadLine([lead.id], [leadAtPrompt], true, [withoutId])).toBe(
    "Lead will learn about the new strictness when it starts working again.",
  );
});

test.each([
  [
    "waiting_approval",
    "Lead is working by the previous strictness. The new one applies after the current turn.",
  ],
  [
    "at_limit",
    "Lead will learn about the new strictness when it starts working again.",
  ],
  [
    "starting",
    "Lead will learn about the new strictness when it starts working again.",
  ],
] as const)(
  "a solo Claude Code agent in %s with pending verification",
  (state, line) => {
    const tab = terminal([], "pending");
    const current = { ...tab, agent: { ...tab.agent, state } };
    expect(unreadLine([lead.id], [lead], true, [current])).toBe(line);
  },
);

test.each([
  [
    ["Анна"],
    "Анна сейчас работает по прежней строгости. Новая начнёт действовать после текущего хода.",
    "Анна узнает о новой строгости, когда снова начнёт работу.",
  ],
  [
    ["Анна", "Борис"],
    "Анна, Борис сейчас работают по прежней строгости. Новая начнёт действовать после текущего хода.",
    "Анна, Борис узнают о новой строгости, когда снова начнут работу.",
  ],
  [
    ["Анна", "Борис", "Вера", "Глеб"],
    "Анна, Борис, Вера, Глеб сейчас работают по прежней строгости. Новая начнёт действовать после текущего хода.",
    "Анна, Борис, Вера, Глеб узнают о новой строгости, когда снова начнут работу.",
  ],
])("Russian copy names the agents %j", (names, active, idle) => {
  const previous = language();
  setLanguage("ru");
  flush();
  try {
    const working = names.map((name) =>
      role(name, name, "qwen_code", "running"),
    );
    const waiting = names.map((name) =>
      role(name, name, "qwen_code", "waiting_input"),
    );
    expect(unreadLine(names, working, false)).toBe(active);
    expect(unreadLine(names, waiting, false)).toBe(idle);
  } finally {
    setLanguage(previous);
    flush();
  }
});
