import type { Result } from "../ipc/wire";
import type { Common_Terminal } from "../ipc/wire.generated";
import { strings } from "../strings";

const text = strings.terminal.dialogue.mode;

export function dialogueModes(tab: Common_Terminal | undefined) {
  const agent = tab?.agent;
  const session = agent?.session;
  if (
    !tab ||
    agent?.client !== "claude_code" ||
    session?.client !== "claude_code" ||
    session.verification !== "verified" ||
    !session.id ||
    !session.resumable
  )
    return [];
  const managed = agent.notes.includes("managed_dialogue");
  if (tab.state === "exited" || tab.state === "lost") {
    if (!managed && tab.refused_starts?.some((line) => !line.new_role))
      return [];
    return [!managed];
  }
  if (tab.state === "running" && managed) return [false];
  return [];
}

export function dialogueModeLabel(tab: Common_Terminal, managed: boolean) {
  return managed
    ? text.continueDialogue
    : tab.state === "running"
      ? text.back
      : text.continueTerminal;
}

export function dialogueQueue(status: Result<"dialogue.turn"> | undefined) {
  const held = status?.hold
    ? (status.waiting ?? []).filter((row) => !row.previous).length
    : 0;
  return { held, sendable: Math.max(0, (status?.queued ?? 0) - held) };
}
