// ADE-281: the shared action registry. One entry says what an action is
// called, what it acts on, whether it can run now and why not, where it
// runs and which keys start it. The command palette renders from it; the
// role tab, the terminals and the rest move onto it in later cards.
import type { AgentProgram } from "../terminal/agents";

/** macOS uses ⌘; Linux and Windows use Ctrl. */
export type Platform = "mac" | "other";

/** The desktop window, a desktop browser on the home network, or the phone. */
export type Surface = "window" | "browser" | "phone";

/**
 * Where an action runs from a surface: here, on the computer with the result
 * shown here, or not at all (the row stays and says why).
 */
export type Reach = "here" | "computer" | "none";

export type Target =
  | { kind: "app" }
  | { kind: "section"; section: string }
  | { kind: "page"; page: string }
  | { kind: "setting"; setting: string; projectId?: string }
  | { kind: "project"; projectId: string }
  | { kind: "tab"; projectId: string; tab: string }
  | { kind: "role"; projectId: string; roleId: string }
  | { kind: "terminal"; projectId: string; terminalId: string }
  | { kind: "client"; projectId: string; program: AgentProgram }
  /** A task or a message the core found (search.query). */
  | { kind: "task"; projectId: string; taskId: string }
  | { kind: "mail"; projectId: string; mailId: string };

export type TargetKind = Target["kind"];
export type TargetOf<K extends TargetKind> = Extract<Target, { kind: K }>;

export interface ActionRef {
  id: ActionId;
  target: Target;
}

export type ActionState =
  | { kind: "ready"; detail?: string }
  | { kind: "busy"; reason: string }
  | {
      kind: "unavailable";
      reason: string;
      fix?: ActionRef;
      /** Nothing is wrong, as with an empty list: the reason is a note. */
      quiet?: true;
    };

/** The palette heading an entry's rows go under in a target's actions. */
export type EntryGroup =
  "navigation" | "project" | "agent" | "terminal" | "settings" | "app";

export type ShortcutId = "palette" | "settings" | "newTerminal";

export type ActionId =
  | "nav.section"
  | "nav.settingsPage"
  | "nav.setting"
  | "project.open"
  | "project.tab"
  | "project.new"
  | "project.addExisting"
  | "project.sandbox"
  | "project.remove"
  | "project.run"
  | "project.openInEditor"
  | "terminal.new"
  | "terminal.launchClient"
  | "terminal.respawn"
  | "terminal.close"
  | "role.open"
  | "role.terminal"
  | "role.dialogue"
  | "role.modeTerminal"
  | "role.modeDialogue"
  | "role.start"
  | "role.stop"
  | "role.resume"
  | "role.restart"
  | "role.changeModel"
  | "role.changeAccount"
  | "role.replace"
  | "role.changeSet"
  | "role.compaction"
  | "role.recovery"
  | "role.remove"
  | "task.open"
  | "mail.open"
  | "account.add"
  | "notices.open"
  | "palette.clearRecent";

/** What the role tab's header knows of a role, by its actions. */
export type RoleActionId = Extract<
  ActionId,
  | "role.dialogue"
  | "role.modeTerminal"
  | "role.modeDialogue"
  | "role.terminal"
  | "role.start"
  | "role.stop"
  | "role.resume"
  | "role.restart"
  | "role.changeModel"
  | "role.changeAccount"
  | "role.replace"
  | "role.changeSet"
  | "role.compaction"
  | "role.recovery"
  | "role.remove"
>;
