// The phone's app apart from what it draws: its connections, and the two ways a
// page starts it. The page is published apart from the apps and serves every
// build, so an app has to work with an older page and the page with older apps.
import { createCoreSource, type CoreSource } from "../data/core-source";
import { refusesToken } from "../data/lan";
import type { HandoffCarrier } from "../ipc/carriers";
import {
  ClosedHere,
  CoreSilent,
  deferred,
  WELCOME_BOUND_MS,
  type CoreClient,
  type EarlyReads,
} from "../ipc/client";
import type { RemoteCore } from "../ipc/iroh";
import type { Wire } from "../ipc/wire.generated";
import { buildPath, PhoneBuildError } from "./loader";
import { watchPresses } from "./press";
import { createTurn, type TurnWindow } from "./turn";

/** The paired core, and the page's answer when that core refuses the phone. */
export type PhoneTarget = {
  core: RemoteCore;
  key: Uint8Array;
  revoked(): void;
};

/** What `mountPhoneApp` gets: the page has connected to learn the build. */
export type PhoneSession = PhoneTarget & {
  carrier: HandoffCarrier;
  welcome: Wire["welcome"];
};

export type MountedPhone = {
  resume(): void;
  /** Closes the connection now so the core hands the terminals' size on. */
  suspend(): void;
  dispose(): void;
};

/**
 * How `openPhoneApp` ended. The page has its own copy of the error classes, so
 * the outcomes it tells apart are values.
 */
export type PhoneOpening =
  | { state: "ready"; mount(root: HTMLElement): MountedPhone }
  | { state: "other-build"; build: string | undefined }
  | { state: "revoked" }
  | { state: "silent" };

/** The core runs another build than this app's. */
class OtherBuild extends PhoneBuildError {
  constructor(readonly build: string | undefined) {
    super();
  }
}

function isBuild(build: string | undefined, expected: string) {
  try {
    return buildPath(build) === expected;
  } catch {
    return false;
  }
}

/** A connection to the core, before and after its hello. */
export interface PhoneLink {
  /** Connects without a hello; `connect` then goes on from there. */
  dial(): Promise<void>;
  /** With this app's own hello. */
  connect(early?: EarlyReads): Promise<CoreClient>;
  /** As in `PhoneCarrier`; undefined where the loss cannot be told. */
  onLost(listener: () => void): (() => void) | undefined;
  /** As in `PhoneCarrier`: ends it without a farewell to the core. */
  abandon(): void;
  close(): void;
}

/**
 * How long after a return neither connection may have answered before the page
 * says that it connects. It only shows that: it chooses no connection.
 */
const SILENT_MS = 2_000;

export interface PhoneAppParts {
  /** A new connection to the core. */
  link(core: RemoteCore, key: Uint8Array): PhoneLink;
  /** The welcome kept last of this core, whichever build's app kept it. */
  lastWelcome(core: RemoteCore): Wire["welcome"] | undefined;
  keepWelcome(core: RemoteCore, welcome: Wire["welcome"]): void;
  /** Draws the app of the build at `path` (`buildPath`). */
  render(root: HTMLElement, source: CoreSource, path: string): () => void;
  /** Loads the page again for the app of the build the core has now. */
  reopen(core: RemoteCore, build: string | undefined): void;
  /** Undefined where the browser has no locks: each window then connects. */
  browser?: TurnWindow | undefined;
}

export function createPhoneApp({
  link,
  lastWelcome,
  keepWelcome,
  render,
  reopen,
  browser,
}: PhoneAppParts) {
  function prepare(expected: string, { core, key, revoked }: PhoneTarget) {
    let active:
      { client: CoreClient; link: PhoneLink; ended: boolean } | undefined;
    /** What a return has dialled, for the source's next connection. */
    let next: PhoneLink | undefined;
    /** Drops the dial of a return whose question is still open. */
    let drop: (() => void) | undefined;
    let disposed = false;
    // The page is going away: no reconnect may attach a terminal again.
    let suspended = false;
    let shown = false;
    /** The connection that `open` waits for, and the end another window puts to it. */
    let dialling: { giveWay(): void } | undefined;
    /** Lets `open` look again whether this window may connect. */
    let look: (() => void) | undefined;
    /** How the first connection ended; until the app is shown it is the page's to handle. */
    const first = deferred<void>();
    first.promise.catch(() => undefined);

    async function open(early?: EarlyReads): Promise<CoreClient> {
      while (!disposed && !suspended && !turn.mine())
        await new Promise<void>((resolve) => {
          look = resolve;
        });
      look = undefined;
      if (disposed || suspended) throw new ClosedHere("ADE page is closing");
      const mine = next ?? link(core, key);
      next = undefined;
      const taken = deferred<never>();
      let gaveWay = false;
      const current = {
        giveWay() {
          gaveWay = true;
          mine.abandon();
          taken.reject(new ClosedHere("Another window has the connection"));
        },
      };
      dialling = current;
      try {
        const connecting = mine.connect(early);
        connecting.then(
          (late) => {
            if (gaveWay) late.close();
          },
          () => undefined,
        );
        const client = await Promise.race([connecting, taken.promise]);
        if (disposed || suspended || gaveWay) {
          client.close();
          throw new ClosedHere("ADE connection replaced");
        }
        const { build } = client.welcome.core;
        if (!isBuild(build, expected)) {
          client.close();
          throw new OtherBuild(build);
        }
        keepWelcome(core, client.welcome);
        const connected = { client, link: mine, ended: false };
        active = connected;
        client.onClose((problem) => {
          connected.ended = true;
          if (refusesToken(problem))
            queueMicrotask(() => {
              if (active === connected && !disposed) revoked();
            });
        });
        first.resolve();
        return client;
      } catch (problem) {
        // The source asks again and then waits for this window's turn.
        if (gaveWay) throw problem;
        first.reject(problem);
        if (shown && !disposed) {
          if (refusesToken(problem)) revoked();
          else if (problem instanceof OtherBuild) reopen(core, problem.build);
        }
        throw problem;
      } finally {
        if (dialling === current) dialling = undefined;
      }
    }

    // Another build's hello may have agreed on other features.
    const last = lastWelcome(core);
    const source = createCoreSource({
      connect: open,
      ...(isBuild(last?.core.build, expected) ? { known: last } : {}),
      listRepositories: () => Promise.resolve([]),
    });
    function dropDial() {
      drop?.();
      next?.close();
      next = undefined;
    }
    function stop() {
      disposed = true;
      stopPresses?.();
      turn.stop();
      look?.();
      dropDial();
      source.stop();
    }

    /** Drops the connection there was; the source goes on with `next`, or dials. */
    function replace(old: CoreClient, before: PhoneLink) {
      before.abandon();
      // What was under way on it ends as not known.
      old.close();
      source.core.retry();
    }

    /**
     * The page is seen again and its connection may still live (ADE-676). It is
     * asked, and a new one is dialled in the same moment: what answers first
     * stays. No time limit decides, and a cut connection costs no trip. A dial
     * that fails has not answered: the phone's network may only be late, and
     * then the old connection goes on.
     */
    function ask({ client: old, link: before }: NonNullable<typeof active>) {
      let over = false;
      const ends: (() => void)[] = [];
      const end = () => {
        if (over) return false;
        over = true;
        drop = undefined;
        for (const stopWaiting of ends) stopWaiting();
        return true;
      };
      const take = (dialled: PhoneLink) => {
        if (!end()) return;
        next = dialled;
        replace(old, before);
      };
      let failed = false;
      /** The old one is gone or silent. A dial that has failed is spent. */
      const goOn = () => take(failed ? link(core, key) : dial);
      const stopWatching = before.onLost(goOn);
      if (!stopWatching) {
        replace(old, before);
        return;
      }
      const dial = link(core, key);
      drop = () => {
        if (end()) dial.close();
      };
      ends.push(stopWatching, old.onClose(goOn));
      let late = false;
      const silent = setTimeout(() => {
        late = true;
        // Nobody dials any more, so the old one has had its chance.
        if (failed) goOn();
        else source.doubt(true);
      }, SILENT_MS);
      // The same bound as for any connection, and the same word for its end.
      const bound = setTimeout(() => {
        dial.close();
        take({
          ...dial,
          connect: () =>
            Promise.reject(new CoreSilent("Core welcome timed out")),
        });
      }, WELCOME_BOUND_MS);
      ends.push(
        () => clearTimeout(silent),
        () => clearTimeout(bound),
      );
      // Node, which runs the unit cases, does not know.
      if (navigator.onLine === false) source.doubt(true);
      old.request("core.status", {}).then(
        (status) => {
          // A core that is not ready gets a new connection, as on any return.
          if (status.core.state !== "ready" || !end()) return;
          dial.close();
          source.doubt(false);
        },
        // Its end is told by `onClose`.
        () => undefined,
      );
      dial.dial().then(
        () => take(dial),
        () => {
          if (over) return;
          if (late) {
            // It says why once the source connects with it.
            take(dial);
            return;
          }
          failed = true;
          // Its endpoint would go on dialling the relay, which then delivers
          // to that socket and no more to the old connection's.
          dial.close();
        },
      );
    }

    const turn = createTurn(browser, {
      gained() {
        source.elsewhere(undefined);
        if (look) look();
        else source.core.retry();
      },
      // Without a farewell, as in `replace`: the window that has the turn now
      // takes the terminals' size over from this connection (core-ipc 4.5.6).
      lost() {
        source.elsewhere(turn.take);
        dropDial();
        dialling?.giveWay();
        if (!active || active.ended) return;
        active.link.abandon();
        active.client.close();
      },
    });
    const stopPresses =
      browser && watchPresses(browser.window, source.waits, source.refuseActs);
    turn.take();

    return {
      connected: first.promise,
      start: () => source.start(),
      stop,
      mount(root: HTMLElement): MountedPhone {
        shown = true;
        let dispose: () => void;
        try {
          dispose = render(root, source, expected);
        } catch (problem) {
          stop();
          throw problem;
        }
        source.start();
        return {
          resume() {
            suspended = false;
            // The link may have been cut since the last question.
            drop?.();
            turn.take();
            if (active && !active.ended) ask(active);
            else source.core.retry();
          },
          suspend() {
            suspended = true;
            dropDial();
            active?.client.close();
            turn.leave();
          },
          dispose() {
            stop();
            dispose();
          },
        };
      },
    };
  }

  return {
    /** The way every page knows. */
    mountPhoneApp(
      root: HTMLElement,
      { carrier, welcome, ...target }: PhoneSession,
    ): MountedPhone {
      const app = prepare(buildPath(welcome.core.build), target);
      // The page connects to find the build. Only this build's hello can
      // negotiate the app's features, and the core accepts one hello per stream.
      carrier.close();
      return app.mount(root);
    },

    /**
     * Connects as the app of `build` before the core has said which build it
     * runs (ADE-677). Nothing is drawn until the core has named this build, so
     * no page of the app exists that could send or store anything. An app that
     * cannot start rejects.
     */
    async openPhoneApp(
      build: string,
      target: PhoneTarget,
    ): Promise<PhoneOpening> {
      const app = prepare(buildPath(build), target);
      app.start();
      try {
        await app.connected;
      } catch (problem) {
        app.stop();
        if (problem instanceof OtherBuild)
          return { state: "other-build", build: problem.build };
        if (refusesToken(problem)) return { state: "revoked" };
        if (problem instanceof CoreSilent) return { state: "silent" };
        throw problem;
      }
      return { state: "ready", mount: app.mount };
    },
  };
}
