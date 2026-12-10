import { CoreError } from "../ipc/client";
import type { Args } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";

export const agents = {
  claude: {
    title: "Claude Code",
    client: "claude_code",
    command: "launchClaude",
    install: "https://code.claude.com/docs/en/setup",
  },
  codex: {
    title: "Codex",
    client: "codex",
    command: "launchCodex",
    install: "https://learn.chatgpt.com/docs/codex/cli",
  },
} as const;

export type AgentProgram = keyof typeof agents;
export const agentPrograms = ["claude", "codex"] as const;
/** The account clients of the programs a project starts (accounts.md 1.2). */
export const agentClients = agentPrograms.map(
  (program) => agents[program].client,
);

export function agentLaunchRequest(
  program: AgentProgram,
  projectId: string,
  worktreeId: string | null,
): Args<"terminal.create"> {
  return {
    cwd: worktreeId
      ? { kind: "worktree", worktree_id: worktreeId }
      : { kind: "project", project_id: projectId },
    shell: {
      program: "env",
      args: [
        "-u",
        program === "claude" ? "CLAUDE_CONFIG_DIR" : "CODEX_HOME",
        program,
      ],
    },
    title: agents[program].title,
  };
}

export function terminalAgent(terminal: Common_Terminal) {
  const file = terminal.shell.program.split(/[\\/]/).at(-1)?.toLowerCase();
  const executable = file?.replace(/\.(exe|bat|cmd)$/, "");
  return agentPrograms.find(
    (program) =>
      program === executable && terminal.title_user === agents[program].title,
  );
}

export function agentLaunchError(program: AgentProgram, error: unknown) {
  if (
    !(error instanceof CoreError) ||
    (error.code !== "shell_not_found" && error.code !== "spawn_failed")
  )
    return null;
  return {
    text: strings.terminal.agentNotFound(agents[program].title),
    install: agents[program].install,
  };
}
