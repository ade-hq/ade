import { flush } from "solid-js";
import { describe, expect, it } from "vitest";
import { CoreError } from "../ipc/client";
import { language, setLanguage } from "../strings";
import { agentLaunchError, agentLaunchRequest } from "./agents";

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
