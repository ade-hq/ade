import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { CoreError } from "../ipc/client";
import { catalogs, language, setLanguage } from "../strings";
import type { Common_Terminal } from "../ipc/wire.generated";
import {
  agentLaunchError,
  agentLaunchRequest,
  clientNames,
  runningAgent,
  terminalClient,
} from "./agents";

describe("starting an agent in a project terminal", () => {
  it.each([
    ["claude", "Claude Code", null, { kind: "project", project_id: "project" }],
    ["codex", "Codex", null, { kind: "project", project_id: "project" }],
    [
      "claude",
      "Claude Code",
      "tree",
      { kind: "worktree", worktree_id: "tree" },
    ],
    ["codex", "Codex", "tree", { kind: "worktree", worktree_id: "tree" }],
  ] as const)(
    "requests %s (%s) with checkout %s",
    (program, title, tree, cwd) => {
      expect(agentLaunchRequest(program, "project", tree)).toEqual({
        cwd,
        shell: { program, args: [] },
        title,
      });
    },
  );

  it.each(["shell_not_found", "spawn_failed"] as const)(
    "explains %s in Russian and English and links to the vendor",
    (code) => {
      const previous = language();
      const error = new CoreError({
        code,
        message: "The executable did not start",
        retryable: false,
        admitted: code === "spawn_failed",
        details: {},
      });
      try {
        setLanguage("ru");
        flush();
        expect(agentLaunchError("claude", error)).toEqual({
          text: "Claude Code не найден в PATH",
          install: "https://code.claude.com/docs/en/setup",
        });
        expect(agentLaunchError("codex", error)?.text).toBe(
          "Codex не найден в PATH",
        );

        setLanguage("en");
        flush();
        expect(agentLaunchError("claude", error)?.text).toBe(
          "Claude Code was not found on PATH",
        );
        expect(agentLaunchError("codex", error)).toEqual({
          text: "Codex was not found on PATH",
          install: "https://learn.chatgpt.com/docs/codex/cli",
        });
      } finally {
        setLanguage(previous);
        flush();
      }
    },
  );
});

describe("the agent that reads the keys of a terminal", () => {
  const terminal = (facts: {
    program?: string;
    title?: string;
    hand?: "claude_code" | "codex";
    role?: "qwen_code" | "antigravity";
  }) =>
    ({
      shell: { program: facts.program ?? "/bin/bash", args: [] },
      title_program: facts.title ?? null,
      hand_session: facts.hand && { client: facts.hand },
      agent: facts.role && { client: facts.role },
    }) as unknown as Common_Terminal;

  it.each([
    ["a Qwen Code role", { role: "qwen_code" }, "qwen_code"],
    ["an Antigravity role", { role: "antigravity" }, "antigravity"],
    ["a tab of its own", { program: "/usr/bin/codex" }, "codex"],
    ["a Windows launcher", { program: "C:\\npm\\claude.CMD" }, "claude_code"],
    ["a hand-started agent", { hand: "claude_code" }, "claude_code"],
    ["a shell", {}, undefined],
    ["a shell with a stale title", { title: "✳ Claude Code" }, undefined],
  ] as const)("%s", (_, facts, client) => {
    expect(runningAgent(terminal(facts))).toBe(client);
  });
});

describe("a client has one name (ADE-549)", () => {
  it("on every screen, in both languages", () => {
    for (const { accounts } of Object.values(catalogs))
      expect(accounts.clients).toEqual(clientNames);
  });

  it("and is known by the title that its program sets", () => {
    for (const [title, client] of [
      ["Antigravity CLI", "antigravity"],
      ["✳ Claude Code", "claude_code"],
    ])
      expect(
        terminalClient({
          shell: { program: "/bin/bash", args: [] },
          title_program: title,
        } as unknown as Common_Terminal),
      ).toBe(client);
  });
});
