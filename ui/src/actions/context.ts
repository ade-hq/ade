// What the registry reads and does (ADE-281). The app builds a live context
// (shell/palette/live.ts); the registry test builds a plain one. Reading a
// field of the live one inside a Solid computation follows it.
import type { ClientIconId } from "../clients/marks";
import type { Common_Terminal } from "../ipc/wire.generated";
import type { AgentProgram } from "../terminal/agents";
import type { RecentItem } from "./recent";
import type { ActionState, Platform, RoleActionId, Surface } from "./types";

export interface ProjectItem {
  id: string;
  name: string;
  sandbox: boolean;
  /** The project's folder is there and is a repository. */
  ok: boolean;
  /** Single-agent mode: the agent sits on «Обзор» (adapters.md 9). */
  single: boolean;
  /** The project page's tabs, in the order the bar shows them. */
  tabs: readonly { id: string; title: string }[];
}

export interface RoleItem {
  projectId: string;
  roleId: string;
  title: string;
  client: ClientIconId | null;
  /** The state as the roster says it. */
  state: string;
  /** The role's tab on a core; none for one that waits for its first start. */
  terminal?: Common_Terminal;
  /** A role of the core that has not started yet. */
  waiting?: true;
  /** A role of the demo's team. */
  demo?: true;
  sandbox?: true;
  /** The role talks through adehq's dialogue and shows no screen. */
  managed?: true;
  /** Its handover is unfinished, so the core refuses its starts (handover.md 3.1). */
  handingOver?: true;
}

export interface TerminalItem {
  projectId: string;
  id: string;
  title: string;
  state: Common_Terminal["state"];
}

export interface SettingItem {
  id: string;
  label: string;
  /** The «Настройки» page it is on; null for a project's own setting. */
  page: string | null;
  /** Its page says it needs the computer's core. */
  needsCore: boolean;
}

/** A task, a message or an agent the core found for the query (search.query). */
export interface FoundItem {
  kind: "task" | "mail" | "role";
  projectId: string;
  id: string;
  /** The task's title, the message's first line, the agent's title. */
  title: string;
  /** The task's key, the title of the role that sent the message, the agent's key. */
  detail: string | null;
  /** `open`, `closed` or `archived`; the message's kind; the agent's state. */
  state: string | null;
  /** The task a message belongs to. */
  taskId: string | null;
  /** The task's key: its own, or that of the message's task. */
  taskKey: string | null;
  /** The role a message is from, or else the one it went to. */
  roleId: string | null;
}

/**
 * The core's search: off without a core, idle for a query too short to
 * send, waiting for its answer, or why it gave none.
 */
export type FoundStatus =
  "off" | "idle" | "waiting" | "ready" | "offline" | "unsupported" | "failed";

export interface Found {
  /** The query the items answer. */
  query: string;
  status: FoundStatus;
  items: readonly FoundItem[];
  /** The core stopped reading tasks or mail before the end: narrow the query. */
  more?: true;
}

/** Where the owner is: the palette's «Здесь». */
export interface Place {
  section: string;
  projectId: string | null;
  tab: string | null;
  /** The role on screen: its tab, or a single-agent project's agent. */
  roleId: string | null;
  /** The plain terminal on screen. */
  terminalId: string | null;
}

export interface PaletteData {
  surface: Surface;
  platform: Platform;
  /** A core stands behind the app; the demo has none. */
  core: boolean;
  connected: boolean;
  sections: readonly { id: string; title: string }[];
  /** The «Настройки» pages shown now. */
  pages: readonly { id: string; title: string }[];
  settings: readonly SettingItem[];
  projects: readonly ProjectItem[];
  roles: readonly RoleItem[];
  terminals: readonly TerminalItem[];
  place: Place;
  /** «Новый проект»: its label, and whether it can start; null where it has no meaning. */
  newProject: { label: string; ready: boolean } | null;
  /** The sandbox (ADE-23b): null where the core offers none. */
  sandbox: { exists: boolean } | null;
  /** The restore's notices waiting to be read; null without a core. */
  notices: number | null;
  /** One of the project's terminal operations waits for the core. */
  busy(projectId: string): boolean;
  /** Starting the client's CLI in a new tab of the project. */
  launch(projectId: string, program: AgentProgram): ActionState;
  /** What a role tab's header on screen says of the action; undefined without one. */
  roleHeader(roleId: string, id: RoleActionId): ActionState | undefined;
  /** The role has a set to change (control.md 10). */
  roleSet(roleId: string): boolean;
  recent: readonly RecentItem[];
  /** Tasks and mail across projects, from the core. */
  found: Found;
  /** The tasks and messages «Недавние» keeps, as they were when opened. */
  kept: readonly FoundItem[];
}

export interface PaletteEffects {
  openSection(section: string): void;
  openPage(page: string): void;
  /** Opens the setting's page with its control focused. */
  openSetting(setting: string, projectId?: string): void;
  openProject(projectId: string, tab?: string): void;
  /** The role in its project: its row, or its tab's screen or dialogue. */
  openRole(
    projectId: string,
    roleId: string,
    view?: "terminal" | "dialogue",
  ): void;
  /** Starts a role that never started, from its project's roster. */
  startRole(projectId: string, roleId: string): void;
  /** Brings the role's header on screen and runs the action there. */
  roleAction(projectId: string, roleId: string, id: RoleActionId): void;
  newProject(): void;
  sandbox(): void;
  removeProject(projectId: string): void;
  newTerminal(projectId: string): void;
  launch(projectId: string, program: AgentProgram): void;
  respawn(projectId: string, terminalId: string): void;
  closeTerminal(projectId: string, terminalId: string): void;
  /** The task, by its key, on its project's «Задачи»; with a message, that message in it. */
  openTask(projectId: string, taskKey: string, messageId?: string): void;
  /** A message: in its task's thread, else on its own. */
  openMail(item: FoundItem): void;
  addAccount(): void;
  notices(): void;
  clearRecent(): void;
}

export interface ActionContext extends PaletteData {
  do: PaletteEffects;
}
