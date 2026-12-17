// The places that hold an action's own state and confirmation (ADE-281). A
// role tab's header registers itself here while it is mounted, so the
// palette reads the reasons its buttons show and runs an action through it:
// a stop still asks first, as the button does.
import { createSignal } from "solid-js";
import { isRendered } from "../format";
import type { Common_Terminal } from "../ipc/wire.generated";
import type { AgentProgram } from "../terminal/agents";
import type { FoundItem } from "./context";
import type { ActionState, RoleActionId } from "./types";

/**
 * Where the palette hears of a task opened elsewhere (its board, a link), so
 * «Недавние» keeps it too; unset while no palette listens.
 */
export const visits: { task?: (item: FoundItem) => void } = {};

export interface RoleHost {
  /** The header is on screen: its tab or overview is the one shown. */
  visible(): boolean;
  /** What its button would say; undefined where the header offers no such action. */
  state(id: RoleActionId): ActionState | undefined;
  run(id: RoleActionId): void;
}

/** A project's page while it is mounted. */
export interface ProjectHost {
  visible(): boolean;
  /** The role's row on «Агенты», or a single-agent project's agent on «Обзор». */
  openRole(roleId: string): void;
  /**
   * The task, by its key, on «Задачи», with Back to the board; with a
   * message, its thread open on that message.
   */
  openTask(taskKey: string, messageId?: string): void;
  /** One of the project's role or terminal operations waits for the core. */
  busy(): boolean;
  /**
   * Starts a role that never started with its row's start action, unless an
   * operation is running, and shows its row.
   */
  startRole(roleId: string): void;
}

/** A project's «Терминалы» while they are mounted. */
export interface TerminalsHost {
  /** The tab is the one shown. */
  visible(): boolean;
  newTerminal(): void;
  /** Starts the client's CLI in a new tab, as the «С клиентом» menu does. */
  launch(program: AgentProgram): void;
  /** What the client's start button says, from the core's last answer. */
  launchState(program: AgentProgram): ActionState;
  respawn(terminalId: string): void;
  close(terminalId: string): void;
  /** Chooses the terminal's tab. */
  showTerminal(terminalId: string): void;
  /** One of the project's terminal operations waits for the core. */
  busy(): boolean;
  /** The tab chosen now. */
  current(): Common_Terminal | undefined;
  /** The project's role tab, where a single-agent project has one. */
  roleTab(): Common_Terminal | undefined;
}

/**
 * Calls `then` once `ready` holds, frame by frame, or when `ms` pass;
 * `then` checks again for itself.
 */
export function whenTrue(ready: () => boolean, then: () => void, ms = 5000) {
  const until = performance.now() + ms;
  const look = () => {
    if (ready() || performance.now() > until) then();
    else requestAnimationFrame(look);
  };
  look();
}

function createHosts<Host extends { visible(): boolean }>() {
  const [version, setVersion] = createSignal(0);
  const hosts = new Map<string, Set<Host>>();
  let waiting: (() => void) | undefined;
  const pick = (key: string): Host | undefined => {
    const all = [...(hosts.get(key) ?? [])];
    return all.find((host) => host.visible()) ?? all[0];
  };
  return {
    register(key: string, host: Host): () => void {
      let set = hosts.get(key);
      if (!set) hosts.set(key, (set = new Set()));
      set.add(host);
      setVersion((count) => count + 1);
      return () => {
        set.delete(host);
        if (set.size === 0 && hosts.get(key) === set) hosts.delete(key);
        setVersion((count) => count + 1);
      };
    },
    /** The host for `key`, the one on screen first; follows registrations. */
    get(key: string): Host | undefined {
      version();
      return pick(key);
    },
    /**
     * Calls `use` once a host for `key` is on screen, frame by frame for up
     * to `ms`. A later call replaces a wait that has not ended.
     */
    whenShown(key: string, use: (host: Host) => void, ms = 4000): void {
      waiting?.();
      const until = performance.now() + ms;
      let frame = 0;
      const look = () => {
        const host = [...(hosts.get(key) ?? [])].find((each) => each.visible());
        if (host) {
          waiting = undefined;
          use(host);
          return;
        }
        if (performance.now() > until) {
          waiting = undefined;
          return;
        }
        frame = requestAnimationFrame(look);
      };
      waiting = () => cancelAnimationFrame(frame);
      frame = requestAnimationFrame(look);
    },
  };
}

export const roleHosts = createHosts<RoleHost>();
export const projectHosts = createHosts<ProjectHost>();
export const terminalsHosts = createHosts<TerminalsHost>();

/**
 * Focuses what `find` returns once it is on screen, frame by frame for up to
 * `ms`, after the frame in which the app puts focus on a page's title.
 */
export function focusWhen(
  find: () => HTMLElement | null | undefined,
  ms = 3000,
): void {
  const until = performance.now() + ms;
  const look = () => {
    const element = find();
    if (element && isRendered(element)) {
      element.scrollIntoView({ block: "nearest" });
      element.focus();
      return;
    }
    if (performance.now() < until) requestAnimationFrame(look);
  };
  requestAnimationFrame(() => requestAnimationFrame(look));
}
