// The places that hold an action's own state and confirmation (ADE-281). A
// role tab's header registers itself here while it is mounted, so the
// palette reads the reasons its buttons show and runs an action through it:
// a stop still asks first, as the button does.
import { createSignal } from "solid-js";
import { isRendered } from "../format";
import {
  arrivalTicket,
  arriving,
  focusQuietly,
  revealQuietly,
  type RoleStartEnter,
} from "./arrival";
import type { Common_Terminal } from "../ipc/wire.generated";
import type { AgentProgram } from "../terminal/agents";
import type { FoundItem, ProjectRunItem, RunIntent } from "./context";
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
  /**
   * Runs the action; true when it puts the focus in what it opens (a form,
   * a question, the screen or Dialogue), which then owns it (review B16).
   */
  run(id: RoleActionId): boolean;
  /** Says a reason that none of its buttons shows. */
  say(reason: string): void;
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
  startRole(roleId: string, deadline: number, enter?: RoleStartEnter): void;
  /**
   * Presses the «Открыть в IDE» it shows (ADE-268): the header's, or the
   * «Код» tab's on that tab.
   */
  openEditor(): void;
}

/** A project's «Запустить» in its header (ADE-269) while it is mounted. */
export interface RunHost {
  visible(): boolean;
  /**
   * What the button holds now; `reading` until the core answers after its
   * page came on screen, when what it holds may be old.
   */
  state(): ProjectRunItem | "reading";
  /**
   * Presses it as a click does when it still offers what the palette's row
   * did; with nothing bound its hint opens. Otherwise the button takes the
   * focus with what it offers now, and a line beside it says why nothing was
   * done (review B25, ADE-1024). True when the focus
   * goes into what it opens.
   */
  press(intent: RunIntent): boolean;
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
  showTerminal(
    terminalId: string,
    chooseAccountFor?: string,
    reveal?: boolean,
  ): void;
  showLetters(terminal: Common_Terminal): void;
  switchDialogueMode(terminalId: string, managed: boolean): boolean;
  /** One of the project's terminal operations waits for the core. */
  busy(): boolean;
  /** The tab chosen now. */
  current(): Common_Terminal | undefined;
  /** The project's role tab, where a single-agent project has one. */
  roleTab(): Common_Terminal | undefined;
}

/**
 * Calls `then` once `ready` holds, frame by frame, or when `ms` pass;
 * `then` checks again for itself. Begun for a palette action, it is the
 * action's step and holds its ticket (arrival.ts).
 */
export function whenTrue(ready: () => boolean, then: () => void, ms = 5000) {
  const until = performance.now() + ms;
  const ticket = arrivalTicket();
  const release = ticket?.hold();
  const look = () => {
    if (ready() || performance.now() > until) {
      if (ticket) ticket.act(then);
      else then();
      release?.();
    } else requestAnimationFrame(look);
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
     * to `ms`. A later call replaces a wait that has not ended. Begun for a
     * palette action, it is the action's step and holds its ticket.
     */
    whenShown(key: string, use: (host: Host) => void, ms = 4000): void {
      waiting?.();
      const until = performance.now() + ms;
      const ticket = arrivalTicket();
      const release = ticket?.hold();
      let frame = 0;
      const look = () => {
        const host = [...(hosts.get(key) ?? [])].find((each) => each.visible());
        if (host) {
          waiting = undefined;
          if (ticket) ticket.act(() => use(host));
          else use(host);
          release?.();
          return;
        }
        if (performance.now() > until) {
          waiting = undefined;
          release?.();
          return;
        }
        frame = requestAnimationFrame(look);
      };
      waiting = () => {
        cancelAnimationFrame(frame);
        release?.();
      };
      frame = requestAnimationFrame(look);
    },
  };
}

export const roleHosts = createHosts<RoleHost>();
export const projectHosts = createHosts<ProjectHost>();
export const terminalsHosts = createHosts<TerminalsHost>();
export const runHosts = createHosts<RunHost>();

/**
 * Focuses what `find` returns once it is on screen, frame by frame for up to
 * `ms`, after the frame in which the app puts focus on a page's title.
 * Returning false ends the wait. Use a null deadline when the caller owns
 * the wait's lifetime.
 * Returns a call that drops the focus while it is still to come. Begun for
 * a palette action, it holds the action's ticket; it neither scrolls when
 * it ends on the way to another tab, however late, nor focuses once the
 * owner pressed or typed or the action was superseded (arrival.ts, review
 * B38).
 */
export function focusWhen(
  find: () => HTMLElement | null | undefined | false,
  ms: number | null = 3000,
): () => void {
  const until = ms === null ? Infinity : performance.now() + ms;
  const quiet = arriving();
  const ticket = arrivalTicket();
  const mark = ticket?.mark() ?? 0;
  const release = ticket?.hold();
  let frame = 0;
  const look = () => {
    if (ticket?.stale(mark)) {
      release?.();
      return;
    }
    const element = find();
    if (element === false) {
      release?.();
      return;
    }
    if (element && isRendered(element)) {
      const still = quiet || arriving();
      revealQuietly(element, { block: "nearest" }, still);
      focusQuietly(element, undefined, still);
      release?.();
      return;
    }
    if (performance.now() < until) frame = requestAnimationFrame(look);
    else release?.();
  };
  frame = requestAnimationFrame(() => {
    frame = requestAnimationFrame(look);
  });
  return () => {
    cancelAnimationFrame(frame);
    release?.();
  };
}
