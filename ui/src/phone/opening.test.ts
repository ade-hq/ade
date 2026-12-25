// The page of app.adehq.dev and the apps are published apart (ADE-677): every
// pair of an old and a new one has to work, and an app whose build the core
// does not run may ask nothing of it.
import { afterEach, describe, expect, it, vi } from "vitest";
import type { CoreSource } from "../data/core-source";
import type { CarrierHandlers, HandoffCarrier } from "../ipc/carriers";
import { CoreClient, CoreSilent, type EarlyReads } from "../ipc/client";
import { fixtureWelcome } from "../ipc/fake/core";
import type { ClientFrame, ServerFrame } from "../ipc/wire";
import type { Wire } from "../ipc/wire.generated";
import { PhoneBuildError, phoneVersion, type PhoneVersion } from "./loader";
import { openPhone, type PhonePage } from "./opening";
import { createPhoneApp, type MountedPhone } from "./session";

const root = {} as HTMLElement;
const target = { endpoint: "core", relay: "https://relay.example" };
const key = new Uint8Array(32);

/** A core that runs one build. It notes who said hello and what each asked. */
function phoneCore(build: string) {
  const core = {
    build,
    features: [] as string[],
    answer: "welcome" as "welcome" | "refusal" | "nothing",
    /** Set while the core's frames are on their way. */
    held: undefined as (() => void)[] | undefined,
    hellos: [] as string[],
    asked: [] as string[],
    subscriptions: [] as unknown[],
    arrive() {
      const frames = core.held ?? [];
      core.held = undefined;
      for (const deliver of frames) deliver();
    },
    async connect(by: string, early?: EarlyReads) {
      let handlers: CarrierHandlers | undefined;
      const frame = (value: ServerFrame) => {
        const deliver = () => handlers?.frame(JSON.stringify(value));
        if (core.held) core.held.push(deliver);
        else deliver();
      };
      const running = { ...fixtureWelcome.core, build: core.build };
      const results: Record<string, object> = {
        "core.status": { core: running, projects_root: "/projects" },
        "events.subscribe": {
          sub: 1,
          cursor: { epoch: running.instance_id, ev: 0 },
          snapshot: { projects: [] },
        },
      };
      const carrier: HandoffCarrier = {
        open: async (opened) => {
          handlers = opened;
        },
        handoff: (next) => {
          handlers = next;
        },
        close: () => {
          handlers = undefined;
        },
        send: async (text) => {
          const sent = JSON.parse(text) as ClientFrame;
          if (sent.t === "hello") {
            core.hellos.push(by);
            if (core.answer === "welcome")
              frame({
                ...fixtureWelcome,
                core: running,
                features: core.features,
              });
            else if (core.answer === "refusal")
              frame({
                t: "bye",
                code: "unauthenticated",
                message: "",
                reconnect_after_ms: null,
              });
          } else if (sent.t === "req") {
            core.asked.push(`${by} ${sent.op}`);
            if (sent.op === "events.subscribe")
              core.subscriptions.push(sent.args);
            const result = results[sent.op];
            if (result)
              frame({ t: "res", id: sent.id, ev: 0, ok: true, result });
          }
        },
      };
      return {
        carrier,
        client: await CoreClient.connect(carrier, undefined, early),
      };
    },
  };
  return core;
}

type Core = ReturnType<typeof phoneCore>;

/** A phone with the published apps of some builds, and what it shows. */
function phone(core: Core, kept?: string) {
  const apps = new Map<string, PhoneVersion>();
  const state = {
    kept,
    shown: [] as string[],
    styles: new Set<string>(),
    revoked: 0,
    reopened: [] as (string | undefined)[],
    mounted: undefined as MountedPhone | undefined,
    source: undefined as CoreSource | undefined,
    welcome: undefined as Wire["welcome"] | undefined,
  };
  function publish(
    build: string,
    age: "old" | "new",
    render: () => () => void = () => () => undefined,
  ) {
    const { mountPhoneApp, openPhoneApp } = createPhoneApp({
      link: () => ({
        dial: () => Promise.resolve(),
        connect: async (early) => (await core.connect(build, early)).client,
        onLost: () => undefined,
        abandon: () => undefined,
        close: () => undefined,
      }),
      lastWelcome: () => state.welcome,
      keepWelcome: (_core, welcome) => {
        state.welcome = welcome;
      },
      render: (_root, source) => {
        state.source = source;
        const dispose = render();
        state.shown.push(build);
        return dispose;
      },
      reopen: (_core, next) => state.reopened.push(next),
    });
    // What such an app exports: one from before has only the first way in.
    apps.set(
      build,
      phoneVersion({
        phoneMountVersion: 1,
        mountPhoneApp,
        ...(age === "new" ? { openPhoneApp } : {}),
      }),
    );
  }
  const session = {
    core: target,
    key,
    revoked: () => {
      state.revoked++;
    },
  };
  const load: PhonePage["load"] = async (build = "") => {
    const app = apps.get(build);
    if (!app) throw new PhoneBuildError();
    state.styles.add(build);
    return {
      ...app,
      applyStyle: () => undefined,
      removeStyle: () => state.styles.delete(build),
    };
  };
  return {
    state,
    apps,
    publish,
    /** The page of this change. */
    open: () =>
      openPhone(
        {
          kept: state.kept,
          load,
          loadConnection: () => Promise.resolve(),
          connect: () => core.connect("page"),
          show(_app, mount, build) {
            state.mounted = mount(root);
            state.kept = build;
          },
        },
        session,
      ),
    /** What the page published before this change does. */
    async openOld() {
      const { carrier, client } = await core.connect("page");
      const { welcome } = client;
      const app = await load(welcome.core.build);
      state.mounted = app.mountPhoneApp(root, { carrier, welcome, ...session });
    },
  };
}

const live = (core: Core, build: string) =>
  vi.waitFor(() => expect(core.asked).toContain(`${build} events.subscribe`));

describe("the page and the app of the core's build", () => {
  let opened: ReturnType<typeof phone> | undefined;
  afterEach(() => {
    opened?.state.mounted?.dispose();
    opened = undefined;
    vi.useRealTimers();
  });
  const start = (core: Core, kept?: string) => (opened = phone(core, kept));

  it("a new page and a new app need one connection", async () => {
    const core = phoneCore("b1");
    const { state, publish, open } = start(core, "b1");
    publish("b1", "new");
    await open();
    await live(core, "b1");
    expect(core.hellos).toEqual(["b1"]);
    expect(state.shown).toEqual(["b1"]);
    expect(core.asked).toEqual(["b1 core.status", "b1 events.subscribe"]);
  });

  it("a new page and an old app connect twice, as before", async () => {
    const core = phoneCore("b1");
    const { state, publish, open } = start(core, "b1");
    publish("b1", "old");
    await open();
    await live(core, "b1");
    expect(core.hellos).toEqual(["page", "b1"]);
    expect(state.shown).toEqual(["b1"]);
  });

  it.each(["old", "new"] as const)(
    "an old page and the %s app connect twice, as before",
    async (age) => {
      const core = phoneCore("b1");
      const { state, publish, openOld } = start(core);
      publish("b1", age);
      await openOld();
      await live(core, "b1");
      expect(core.hellos).toEqual(["page", "b1"]);
      expect(state.shown).toEqual(["b1"]);
    },
  );

  it("a page that knows no build asks the core for it and keeps it", async () => {
    const core = phoneCore("b1");
    const { state, publish, open } = start(core);
    publish("b1", "new");
    await open();
    await live(core, "b1");
    expect(core.hellos).toEqual(["page", "b1"]);
    expect(state.kept).toBe("b1");
  });

  it.each([
    ["new", ["b1", "b2"]],
    ["old", ["b1", "page", "b2"]],
  ] as const)(
    "after an update the kept app only says hello, and the %s app of the core's build takes over",
    async (age, hellos) => {
      const core = phoneCore("b2");
      const { state, publish, open } = start(core, "b1");
      publish("b1", "new");
      publish("b2", age);
      await open();
      await live(core, "b2");
      expect(core.hellos).toEqual(hellos);
      expect(core.asked.filter((ask) => ask.startsWith("b1"))).toEqual([]);
      expect(state.shown).toEqual(["b2"]);
      expect([...state.styles]).toEqual(["b2"]);
      expect(state.kept).toBe("b2");
      expect(state.reopened).toEqual([]);
    },
  );

  it("a kept build whose folder is gone goes the usual way", async () => {
    const core = phoneCore("b2");
    const { state, publish, open } = start(core, "b1");
    publish("b2", "new");
    await open();
    await live(core, "b2");
    expect(core.hellos).toEqual(["page", "b2"]);
    expect(state.shown).toEqual(["b2"]);
  });

  it("a kept app that does not start goes the usual way", async () => {
    const core = phoneCore("b2");
    const { state, apps, publish, open } = start(core, "b1");
    publish("b1", "new");
    publish("b2", "new");
    apps.set("b1", {
      mountPhoneApp: () => {
        throw new Error("not this app");
      },
      openPhoneApp: () => Promise.reject(new TypeError("does not start")),
    });
    await open();
    await live(core, "b2");
    expect(core.hellos).toEqual(["page", "b2"]);
    expect(state.shown).toEqual(["b2"]);
    expect([...state.styles]).toEqual(["b2"]);
  });

  it("an app whose first drawing fails is started the usual way", async () => {
    const core = phoneCore("b1");
    const { state, publish, open } = start(core, "b1");
    let drawn = 0;
    publish("b1", "new", () => {
      if (!drawn++) throw new Error("not drawn");
      return () => undefined;
    });
    await open();
    await vi.waitFor(() => expect(core.hellos).toEqual(["b1", "page", "b1"]));
    expect(state.shown).toEqual(["b1"]);
  });

  it("a phone the core refuses is told so once", async () => {
    const core = phoneCore("b1");
    core.answer = "refusal";
    const { state, publish, open } = start(core, "b1");
    publish("b1", "new");
    await open();
    expect(state.revoked).toBe(1);
    expect(state.shown).toEqual([]);
    expect(core.hellos).toEqual(["b1"]);
  });

  it("a core that does not answer is not asked a second time", async () => {
    vi.useFakeTimers();
    const core = phoneCore("b1");
    core.answer = "nothing";
    const { state, publish, open } = start(core, "b1");
    publish("b1", "new");
    const ended = expect(open()).rejects.toBeInstanceOf(CoreSilent);
    await vi.advanceTimersByTimeAsync(15_000);
    await ended;
    expect(core.hellos).toEqual(["b1"]);
    expect(state.shown).toEqual([]);
    expect(state.kept).toBe("b1");
  });

  /** A phone that was live with `b1`, whose page is loaded again. */
  async function loadedAgain(core: Core) {
    const again = start(core, "b1");
    again.publish("b1", "new");
    await again.open();
    await live(core, "b1");
    again.state.mounted?.dispose();
    again.state.shown.length = 0;
    core.asked.length = 0;
    core.subscriptions.length = 0;
    return again;
  }

  it("a second load asks for status and a fresh snapshot behind its hello", async () => {
    const core = phoneCore("b1");
    const { state, open } = await loadedAgain(core);
    core.held = [];
    const opening = open();
    await live(core, "b1");
    expect(state.shown, "nothing is shown before the welcome").toEqual([]);
    core.arrive();
    await opening;
    expect(state.shown).toEqual(["b1"]);
    expect(core.asked).toEqual(["b1 core.status", "b1 events.subscribe"]);
    expect(core.subscriptions).toEqual([
      expect.objectContaining({ snapshot: true }),
    ]);
    expect(core.subscriptions[0]).not.toHaveProperty("cursor");
  });

  it("asks again when the core's features are others by then", async () => {
    const core = phoneCore("b1");
    const { state, open } = await loadedAgain(core);
    core.features = ["accounts"];
    core.held = [];
    const opening = open();
    await live(core, "b1");
    core.arrive();
    await opening;
    await vi.waitFor(() => expect(core.subscriptions).toHaveLength(2));
    const [early, right] = core.subscriptions as { topics: string[] }[];
    expect(early?.topics).not.toContain("accounts");
    expect(right?.topics).toContain("accounts");
    expect(state.shown).toEqual(["b1"]);
  });

  it("after an update the kept app has only read, and the new one uses nothing of its welcome", async () => {
    const core = phoneCore("b1");
    const { state, publish, open } = await loadedAgain(core);
    publish("b2", "new");
    core.build = "b2";
    core.held = [];
    const opening = open();
    await live(core, "b1");
    expect(core.asked).toEqual(["b1 core.status", "b1 events.subscribe"]);
    core.arrive();
    await opening;
    await live(core, "b2");
    expect(state.shown).toEqual(["b2"]);
    expect(core.asked.filter((ask) => ask.startsWith("b2"))).toEqual([
      "b2 core.status",
      "b2 events.subscribe",
    ]);
    expect(state.welcome?.core.build).toBe("b2");
  });

  it("an app back from the background after an update only reads, and hands the new build on", async () => {
    const core = phoneCore("b1");
    const { state, publish, open } = start(core, "b1");
    publish("b1", "new");
    await open();
    // Only a session that was live is known to its return.
    await vi.waitFor(() =>
      expect(state.source?.core.connection().state).toBe("live"),
    );
    state.mounted?.suspend();
    core.build = "b2";
    core.asked.length = 0;
    core.held = [];
    state.mounted?.resume();
    await live(core, "b1");
    core.arrive();
    await vi.waitFor(() => expect(state.reopened).toEqual(["b2"]));
    expect(core.hellos).toEqual(["b1", "b1"]);
    expect(core.asked).toEqual(["b1 core.status", "b1 events.subscribe"]);
  });
});
