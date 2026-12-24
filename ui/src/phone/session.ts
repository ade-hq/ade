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
  type CoreClient,
  type EarlyReads,
} from "../ipc/client";
import type { RemoteCore } from "../ipc/iroh";
import type { Wire } from "../ipc/wire.generated";
import { buildPath, PhoneBuildError } from "./loader";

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

export interface PhoneAppParts {
  /** A new connection to the core, with this app's own hello. */
  connect(
    core: RemoteCore,
    key: Uint8Array,
    early?: EarlyReads,
  ): Promise<CoreClient>;
  /** The welcome kept last of this core, whichever build's app kept it. */
  lastWelcome(core: RemoteCore): Wire["welcome"] | undefined;
  keepWelcome(core: RemoteCore, welcome: Wire["welcome"]): void;
  /** Draws the app of the build at `path` (`buildPath`). */
  render(root: HTMLElement, source: CoreSource, path: string): () => void;
  /** Loads the page again for the app of the build the core has now. */
  reopen(core: RemoteCore, build: string | undefined): void;
}

export function createPhoneApp({
  connect,
  lastWelcome,
  keepWelcome,
  render,
  reopen,
}: PhoneAppParts) {
  function prepare(expected: string, { core, key, revoked }: PhoneTarget) {
    let active: CoreClient | undefined;
    let disposed = false;
    // The page is going away: no reconnect may attach a terminal again.
    let suspended = false;
    let shown = false;
    /** How the first connection ended; until the app is shown it is the page's to handle. */
    const first = deferred<void>();
    first.promise.catch(() => undefined);

    async function open(early?: EarlyReads): Promise<CoreClient> {
      if (suspended) throw new ClosedHere("ADE page is closing");
      try {
        const client = await connect(core, key, early);
        if (disposed || suspended) {
          client.close();
          throw new ClosedHere("ADE connection replaced");
        }
        const { build } = client.welcome.core;
        if (!isBuild(build, expected)) {
          client.close();
          throw new OtherBuild(build);
        }
        keepWelcome(core, client.welcome);
        active = client;
        client.onClose((problem) => {
          if (refusesToken(problem))
            queueMicrotask(() => {
              if (active === client && !disposed) revoked();
            });
        });
        first.resolve();
        return client;
      } catch (problem) {
        first.reject(problem);
        if (shown && !disposed) {
          if (refusesToken(problem)) revoked();
          else if (problem instanceof OtherBuild) reopen(core, problem.build);
        }
        throw problem;
      }
    }

    // Another build's hello may have agreed on other features.
    const last = lastWelcome(core);
    const source = createCoreSource({
      connect: open,
      ...(isBuild(last?.core.build, expected) ? { known: last } : {}),
      listRepositories: () => Promise.resolve([]),
    });
    function stop() {
      disposed = true;
      source.stop();
    }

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
            active?.close();
            source.core.retry();
          },
          suspend() {
            suspended = true;
            active?.close();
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
