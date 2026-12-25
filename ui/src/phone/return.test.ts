// ADE-676: a page that comes back asks the connection it has and dials another
// in the same moment. What answers first stays.
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CoreSource } from "../data/core-source";
import { cutShort, neverSent } from "../data/start-reason";
import type { CarrierHandlers } from "../ipc/carriers";
import { CoreClient, CoreSilent, deferred } from "../ipc/client";
import { fixtureWelcome } from "../ipc/fake/core";
import type { ClientFrame, ServerFrame } from "../ipc/wire";
import { createPhoneApp, type MountedPhone, type PhoneLink } from "./session";

const welcome = {
  ...fixtureWelcome,
  core: { ...fixtureWelcome.core, build: "b1" },
};

/** One connection of the phone, and the core at its other end. */
function connection(tells: boolean) {
  const up = deferred<void>();
  up.promise.catch(() => undefined);
  let dialled = false;
  let handlers: CarrierHandlers | undefined;
  let onLost: (() => void) | undefined;
  const frame = (value: ServerFrame) => handlers?.frame(JSON.stringify(value));
  const one = {
    up,
    closed: false,
    /** Ended without a farewell to the core. */
    abandoned: false,
    /** Set while the core's answers do not come. */
    held: undefined as (() => void)[] | undefined,
    state: "ready" as "ready" | "stopping",
    asked: [] as string[],
    subscriptions: [] as object[],
    /** The socket to the relay is gone. */
    lose: () => onLost?.(),
  };
  const answer = (id: number, result: object) => {
    const deliver = () => frame({ t: "res", id, ev: 0, ok: true, result });
    if (one.held) one.held.push(deliver);
    else deliver();
  };
  const close = () => {
    one.closed = true;
    handlers = undefined;
  };
  const link: PhoneLink = {
    dial() {
      dialled = true;
      return up.promise;
    },
    connect: (early) =>
      CoreClient.connect(
        {
          async open(opened) {
            if (dialled) await up.promise;
            handlers = opened;
          },
          close,
          async send(text) {
            const sent = JSON.parse(text) as ClientFrame;
            if (sent.t === "hello") frame(welcome);
            if (sent.t !== "req") return;
            one.asked.push(sent.op);
            if (sent.op === "core.status")
              answer(sent.id, {
                core: { ...welcome.core, state: one.state },
                projects_root: "/projects",
              });
            else if (sent.op === "events.subscribe") {
              one.subscriptions.push(sent.args as object);
              answer(sent.id, {
                sub: 1,
                cursor: { epoch: welcome.core.instance_id, ev: 0 },
                snapshot: { projects: [] },
              });
            }
          },
        },
        undefined,
        early,
      ),
    onLost: tells
      ? (listener) => {
          onLost = listener;
          return () => {
            onLost = undefined;
          };
        }
      : () => undefined,
    abandon() {
      one.abandoned = true;
      close();
    },
    close,
  };
  return { one, link };
}

describe("a page that comes back", () => {
  let mounted: MountedPhone | undefined;
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    mounted?.dispose();
    mounted = undefined;
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  const pass = async (ms = 0) => {
    await vi.advanceTimersByTimeAsync(ms);
    flush();
  };

  /** A phone that is live on its first connection. */
  async function phone(tells = true) {
    const links: ReturnType<typeof connection>["one"][] = [];
    let source: CoreSource | undefined;
    const { mountPhoneApp } = createPhoneApp({
      link() {
        const { one, link } = connection(tells);
        links.push(one);
        return link;
      },
      lastWelcome: () => undefined,
      keepWelcome: () => undefined,
      render(_root, given) {
        source = given;
        return () => undefined;
      },
      reopen: () => undefined,
    });
    mounted = mountPhoneApp({} as HTMLElement, {
      core: { endpoint: "core", relay: "https://relay.example" },
      key: new Uint8Array(32),
      revoked: () => undefined,
      carrier: {
        open: async () => undefined,
        send: async () => undefined,
        handoff: () => undefined,
        close: () => undefined,
      },
      welcome,
    });
    await pass();
    const own = source;
    const [first] = links;
    if (!own || !first) throw new Error("The app was not drawn");
    const state = () => own.core.connection().state;
    expect(state()).toBe("live");
    first.asked.length = 0;
    return { links, first, page: mounted, source: own, state };
  }

  it("keeps a connection that answers and drops the dial", async () => {
    const { links, first, page, source, state } = await phone();
    const client = source.currentClient();
    page.resume();
    await pass();
    expect(links).toHaveLength(2);
    expect(links[1]?.closed).toBe(true);
    expect(first.closed).toBe(false);
    expect(first.asked, "one question").toEqual(["core.status"]);
    // The dropped dial's end, the line's time and the bound change nothing.
    links[1]?.up.reject(new Error("dropped"));
    await pass(20_000);
    expect(links).toHaveLength(2);
    expect(state()).toBe("live");
    expect(source.currentClient()).toBe(client);
  });

  it("takes the dial when it is up first, and reads on from where it was", async () => {
    const { links, first, page, state } = await phone();
    first.held = [];
    page.resume();
    await pass();
    expect(first.closed, "until then the old one may answer").toBe(false);
    links[1]?.up.resolve();
    await pass();
    expect(first.closed).toBe(true);
    expect(links).toHaveLength(2);
    expect(state()).toBe("live");
    expect(links[1]?.asked).toEqual(["core.status", "events.subscribe"]);
    expect(links[1]?.subscriptions).toEqual([
      expect.objectContaining({
        cursor: { epoch: welcome.core.instance_id, ev: 0 },
      }),
    ]);
  });

  it("keeps the old connection when the dial fails and it answers after that", async () => {
    const { links, first, page, source, state } = await phone();
    const client = source.currentClient();
    const held: (() => void)[] = (first.held = []);
    page.resume();
    await pass();
    links[1]?.up.reject(new Error("no network yet"));
    await pass(1_000);
    expect(links.map(({ closed }) => closed)).toEqual([false, true]);
    expect(state()).toBe("live");
    held[0]?.();
    await pass(20_000);
    expect(links, "nothing more is dialled").toHaveLength(2);
    expect(first.closed).toBe(false);
    expect(state()).toBe("live");
    expect(source.currentClient()).toBe(client);
  });

  it("dials anew 2 s after the return when the dial failed and the old connection is silent", async () => {
    const { links, first, page, state } = await phone();
    first.held = [];
    page.resume();
    await pass();
    links[1]?.up.reject(new Error("no network yet"));
    await pass(1_999);
    expect(links).toHaveLength(2);
    expect(first.closed).toBe(false);
    await pass(1);
    expect(links.map(({ closed }) => closed)).toEqual([true, true, false]);
    expect(state()).toBe("live");
  });

  it("dials anew at once when the dial failed and the old connection is lost after that", async () => {
    const { links, first, page, state } = await phone();
    first.held = [];
    page.resume();
    await pass();
    links[1]?.up.reject(new Error("no network yet"));
    await pass(500);
    first.lose();
    await pass();
    expect(links.map(({ closed }) => closed)).toEqual([true, true, false]);
    expect(state()).toBe("live");
    await pass(20_000);
    expect(links, "one new try").toHaveLength(3);
  });

  it("goes on with the dial under way when the old connection is lost", async () => {
    const { links, first, page, state } = await phone();
    first.held = [];
    page.resume();
    await pass();
    first.lose();
    await pass();
    expect(first.closed).toBe(true);
    expect(state()).toBe("connecting");
    links[1]?.up.resolve();
    await pass();
    expect(links, "no third connection").toHaveLength(2);
    expect(state()).toBe("live");
  });

  it("drops a replaced connection without a farewell, and only that one", async () => {
    const { links, first, page } = await phone();
    first.held = [];
    page.resume();
    await pass();
    links[1]?.up.resolve();
    await pass();
    expect(first.abandoned, "another one took over").toBe(true);
    page.suspend();
    await pass();
    expect(links[1]?.closed).toBe(true);
    expect(links[1]?.abandoned, "the page went away").toBe(false);
  });

  it("leaves one connection after a quick double return", async () => {
    const { links, first, page, state } = await phone();
    const held: (() => void)[] = (first.held = []);
    page.resume();
    await pass();
    page.resume();
    await pass();
    expect(links.map(({ closed }) => closed)).toEqual([false, true, false]);
    held[0]?.();
    await pass();
    expect(links[2]?.closed, "the first answer is from before").toBe(false);
    held[1]?.();
    await pass();
    expect(links.map(({ closed }) => closed)).toEqual([false, true, true]);
    expect(state()).toBe("live");
  });

  it("closes both when the page goes away meanwhile, and connects once after that", async () => {
    const { links, first, page, state } = await phone();
    first.held = [];
    page.resume();
    await pass();
    page.suspend();
    await pass();
    expect(links.map(({ closed }) => closed)).toEqual([true, true]);
    page.resume();
    await pass();
    expect(links).toHaveLength(3);
    expect(state()).toBe("live");
  });

  it("gives a core that is not ready a new connection, as before", async () => {
    const { links, first, page, state } = await phone();
    first.state = "stopping";
    page.resume();
    await pass();
    expect(links[1]?.closed).toBe(false);
    links[1]?.up.resolve();
    await pass();
    expect(first.closed).toBe(true);
    expect(state()).toBe("live");
  });

  it("says why when nothing answers within the bound of any connection", async () => {
    const { links, first, page, source } = await phone();
    first.held = [];
    page.resume();
    await pass(15_000);
    expect(links.map(({ closed }) => closed)).toEqual([true, true]);
    const now = source.core.connection();
    expect(now.state === "failed" && now.error).toBeInstanceOf(CoreSilent);
  });

  it("closes the old connection at once where the wasm cannot tell its loss", async () => {
    const { links, first, page, state } = await phone(false);
    page.resume();
    expect(first.closed).toBe(true);
    expect(first.asked).toEqual([]);
    await pass();
    expect(links).toHaveLength(2);
    expect(state()).toBe("live");
  });

  it("shows no line when the answer comes within 2 s", async () => {
    const { first, page, state } = await phone();
    const held: (() => void)[] = (first.held = []);
    page.resume();
    await pass(1_999);
    expect(state()).toBe("live");
    held[0]?.();
    await pass(10_000);
    expect(state()).toBe("live");
  });

  it("after 2 s of silence it connects for the page and refuses a press, until the old connection answers", async () => {
    const { links, first, page, source, state } = await phone();
    const client = source.currentClient();
    const held: (() => void)[] = (first.held = []);
    page.resume();
    await pass(2_000);
    expect(state()).toBe("connecting");
    first.asked.length = 0;
    const refused = await source.core
      .registerProject("/x")
      .catch((error: unknown) => error);
    expect(neverSent(refused)).toBe(true);
    expect(first.asked).toEqual([]);
    void source.projectCi("p").catch(() => undefined);
    await pass();
    expect(first.asked, "a read still goes out").toEqual(["project.ci"]);
    expect(
      links.map(({ closed }) => closed),
      "the line closes nothing",
    ).toEqual([false, false]);
    held[0]?.();
    await pass();
    expect(state()).toBe("live");
    expect(source.currentClient()).toBe(client);
    expect(links.map(({ closed }) => closed)).toEqual([false, true]);
    void source.core.registerProject("/x").catch(() => undefined);
    await pass();
    expect(first.asked).toEqual(["project.ci", "project.register"]);
  });

  it("shows the line at once when the browser says there is no network", async () => {
    const { first, page, state } = await phone();
    first.held = [];
    vi.stubGlobal("navigator", { onLine: false });
    page.resume();
    await pass();
    expect(state()).toBe("connecting");
    expect(first.closed).toBe(false);
  });

  it("ends a press on a dead link as not known, and never sends it again", async () => {
    const { links, first, page, source, state } = await phone();
    first.held = [];
    page.resume();
    await pass();
    const outcome = source.core
      .registerProject("/x")
      .catch((error: unknown) => error);
    await pass();
    links[1]?.up.resolve();
    expect(cutShort(await outcome)).toBe(true);
    await pass(60_000);
    expect(state()).toBe("live");
    expect(
      links
        .flatMap(({ asked }) => asked)
        .filter((op) => op === "project.register"),
    ).toHaveLength(1);
  });
});
