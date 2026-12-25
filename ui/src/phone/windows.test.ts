// ADE-748: several windows of one paired browser. They share the phone's key, so
// only the window that holds the browser's lock may have a connection.
import { flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CoreSource } from "../data/core-source";
import { takesOver } from "../data/projects-source";
import { neverSent } from "../data/start-reason";
import type { CarrierHandlers } from "../ipc/carriers";
import { CoreClient, deferred } from "../ipc/client";
import { fixtureWelcome } from "../ipc/fake/core";
import type { ClientFrame, ServerFrame } from "../ipc/wire";
import { createPhoneApp, type MountedPhone, type PhoneLink } from "./session";
import type { TurnWindow } from "./turn";

const welcome = {
  ...fixtureWelcome,
  core: { ...fixtureWelcome.core, build: "b1" },
};

type Granted = (lock: Lock | null) => unknown;
type Asked = {
  by: string;
  granted: Granted;
  resolve(value: unknown): void;
  reject(problem: unknown): void;
};

/** The browser's locks as the specification orders them, for one name. */
class BrowserLocks {
  private holder: Asked | undefined;
  private queue: Asked[] = [];

  of(by: string): TurnWindow["locks"] {
    const request = (_name: string, options: LockOptions, granted: Granted) =>
      new Promise((resolve, reject) => {
        const asked: Asked = { by, granted, resolve, reject };
        options.signal?.addEventListener("abort", () => {
          if (!this.queue.includes(asked)) return;
          this.queue = this.queue.filter((other) => other !== asked);
          reject(new DOMException("withdrawn", "AbortError"));
        });
        queueMicrotask(() => {
          if (options.signal?.aborted) return;
          if (options.steal) {
            const robbed = this.holder;
            this.holder = undefined;
            robbed?.reject(new DOMException("stolen", "AbortError"));
            this.grant(asked);
          } else if (!this.holder) this.grant(asked);
          else if (options.ifAvailable) resolve(granted(null));
          else this.queue.push(asked);
        });
      });
    return { request } as unknown as TurnWindow["locks"];
  }

  private grant(asked: Asked) {
    this.holder = asked;
    void Promise.resolve(
      asked.granted({ name: "", mode: "exclusive" } as Lock),
    ).then((value) => {
      if (this.holder !== asked) return;
      this.next();
      asked.resolve(value);
    });
  }

  private next() {
    this.holder = undefined;
    const waiting = this.queue.shift();
    if (waiting) this.grant(waiting);
  }

  /** The window is gone, and none of its code has run. */
  crash(by: string) {
    this.queue = this.queue.filter((other) => other.by !== by);
    if (this.holder?.by === by) this.next();
  }
}

/** One connection of a window, and the core at its other end. */
function connection(by: string) {
  const up = deferred<void>();
  up.promise.catch(() => undefined);
  let dialled = false;
  let handlers: CarrierHandlers | undefined;
  const frame = (value: ServerFrame) => handlers?.frame(JSON.stringify(value));
  const one = {
    by,
    up,
    closed: false,
    /** Ended without a farewell to the core. */
    abandoned: false,
    /** What the core was asked, in order. */
    asked: [] as string[],
    /** The core's answers do not come. */
    silent: false,
    /** The network ended it. */
    lose() {
      one.closed = true;
      handlers?.closed(new Error("ADE stream closed"));
    },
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
            if (one.silent) return;
            if (sent.t === "hello") frame(welcome);
            if (sent.t !== "req") return;
            one.asked.push(sent.op);
            const results: Record<string, object> = {
              "core.status": {
                core: { ...welcome.core, state: "ready" },
                projects_root: "/projects",
              },
              "events.subscribe": {
                sub: 1,
                cursor: { epoch: welcome.core.instance_id, ev: 0 },
                snapshot: { projects: [] },
              },
            };
            const result = results[sent.op];
            if (result)
              frame({ t: "res", id: sent.id, ev: 0, ok: true, result });
          },
        },
        undefined,
        early,
      ),
    onLost: () => () => undefined,
    abandon() {
      one.abandoned = true;
      close();
    },
    close,
  };
  return { one, link };
}

describe("windows of one paired browser", () => {
  let locks: BrowserLocks;
  /** Every connection of all windows, in the order of their dials. */
  let dials: ReturnType<typeof connection>["one"][];
  let mounted: MountedPhone[];
  /** The window with the focus: one at a time, as on a real screen. */
  let focused = "";
  beforeEach(() => {
    vi.useFakeTimers();
    locks = new BrowserLocks();
    dials = [];
    mounted = [];
  });
  afterEach(() => {
    for (const page of mounted) page.dispose();
    vi.useRealTimers();
  });

  const pass = async (ms = 0) => {
    await vi.advanceTimersByTimeAsync(ms);
    flush();
  };
  /** The windows with an open connection. */
  const open = () => dials.filter(({ closed }) => !closed).map(({ by }) => by);

  /** Opens a window as the page does (ui/src/phone/main.tsx). */
  async function opened(
    name: string,
    { visible = true, withLocks = true, silent = false } = {},
  ) {
    const document = Object.assign(new EventTarget(), {
      visibilityState: (visible ? "visible" : "hidden") as "visible" | "hidden",
      hasFocus: () => focused === name,
    });
    if (visible) focused = name;
    const window = new EventTarget();
    let source: CoreSource | undefined;
    const { mountPhoneApp } = createPhoneApp({
      link() {
        const { one, link } = connection(name);
        one.silent = silent;
        dials.push(one);
        return link;
      },
      lastWelcome: () => undefined,
      keepWelcome: () => undefined,
      render(_root, given) {
        source = given;
        return () => undefined;
      },
      reopen: () => undefined,
      browser: withLocks
        ? { locks: locks.of(name), document, window }
        : undefined,
    });
    const page = mountPhoneApp({} as HTMLElement, {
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
    mounted.push(page);
    await pass();
    const own = source;
    if (!own) throw new Error("The app was not drawn");
    const seen = (state: "visible" | "hidden") => {
      document.visibilityState = state;
      if (state === "visible") focused = name;
      if (state === "visible") page.resume();
      document.dispatchEvent(new Event("visibilitychange"));
    };
    return {
      source: own,
      state: () => own.core.connection().state,
      waits: () => takesOver(own.core.connection()) !== null,
      press() {
        focused = name;
        takesOver(own.core.connection())?.();
      },
      focus() {
        focused = name;
        window.dispatchEvent(new Event("focus"));
      },
      /** A part of a press on something in the page. */
      input: (type: string, detail = {}) =>
        window.dispatchEvent(Object.assign(new Event(type), detail)),
      /** What a button that acts asks the core for; "" when it went out. */
      async act() {
        let refused = "";
        own.core.registerProject("/x").catch((error: unknown) => {
          refused = neverSent(error) ? "never sent" : String(error);
        });
        await pass();
        return refused;
      },
      hide: () => seen("hidden"),
      show: () => seen("visible"),
      /** As `pagehide` does. */
      close: () => page.suspend(),
    };
  }

  /** Two windows in view: the second one has the connection. */
  async function two() {
    const first = await opened("first");
    const second = await opened("second");
    expect(open()).toEqual(["second"]);
    return { first, second };
  }

  it("the newest has the one connection, and the other does not dial", async () => {
    const { first, second } = await two();
    expect(dials.map(({ by }) => by)).toEqual(["first", "second"]);
    expect(dials[0]?.abandoned, "the newer one takes the size over").toBe(true);
    await pass(10 * 60_000);
    expect(dials, "nobody dials again").toHaveLength(2);
    expect([first.waits(), second.waits()]).toEqual([true, false]);
    expect(second.state()).toBe("live");
  });

  it.each(["focus", "press", "show"] as const)(
    "the person turns to the waiting window (%s): it takes the connection over",
    async (turn) => {
      const { first, second } = await two();
      first[turn]();
      await pass();
      expect(dials.map(({ by }) => by)).toEqual(["first", "second", "first"]);
      expect(open()).toEqual(["first"]);
      expect([first.state(), second.waits()]).toEqual(["live", true]);
      await pass(60_000);
      expect(dials, "the other one lets go without dialling").toHaveLength(3);
    },
  );

  it("two quick turns back and forth leave one connection", async () => {
    const { first, second } = await two();
    first.focus();
    second.focus();
    first.focus();
    second.focus();
    await pass();
    expect(open()).toEqual(["second"]);
    expect([first.waits(), second.state()]).toEqual([true, "live"]);
    first.focus();
    await pass();
    second.focus();
    await pass();
    expect(open()).toEqual(["second"]);
    const all = dials.length;
    await pass(60_000);
    expect(dials).toHaveLength(all);
  });

  it.each([
    ["second", ["first", "second"]],
    ["first", ["first", "second", "first"]],
    ["second", ["first", "second", "first", "second"]],
  ] as const)(
    "turns faster than the browser answers end in the last window (%s): %j",
    async (last, turns) => {
      const windows = await two();
      for (const name of turns) windows[name].focus();
      await pass();
      expect(open()).toEqual([last]);
      expect(windows[last].state()).toBe("live");
      const all = dials.length;
      await pass(60_000);
      expect(dials).toHaveLength(all);
    },
  );

  it.each([
    ["is closed", "close"],
    ["is hidden", "hide"],
    ["crashes", "crash"],
  ] as const)(
    "the keeping window %s: the one that lost it has it again by itself",
    async (_what, end) => {
      const { first, second } = await two();
      await pass(5_000);
      expect(dials, "it waits without dialling").toHaveLength(2);
      if (end === "crash") locks.crash("second");
      else second[end]();
      await pass();
      expect(dials.at(-1)?.by).toBe("first");
      expect(first.state()).toBe("live");
      if (end === "crash") return;
      expect(open()).toEqual(["first"]);
      await pass(60_000);
      expect(dials).toHaveLength(3);
    },
  );

  it("a hidden window keeps its connection while no other waits", async () => {
    const only = await opened("only");
    only.hide();
    await pass(60_000);
    expect(open()).toEqual(["only"]);
    only.show();
    await pass(60_000);
    // The return asks the old connection and drops the dial beside it (ADE-676).
    expect(dials.map(({ closed }) => closed)).toEqual([false, true]);
    expect(only.state()).toBe("live");
  });

  it("a hidden window that comes back at once has the connection", async () => {
    const { first, second } = await two();
    second.hide();
    second.show();
    await pass();
    expect(open()).toEqual(["second"]);
    expect(first.waits()).toBe(true);
    await pass(60_000);
    expect(open()).toEqual(["second"]);
  });

  it("a hidden window does not wait for the connection", async () => {
    const { first, second } = await two();
    first.hide();
    second.close();
    await pass(60_000);
    expect(open()).toEqual([]);
    first.show();
    await pass();
    expect(open()).toEqual(["first"]);
  });

  it("one opened in the background leaves the connection where it is", async () => {
    const first = await opened("first");
    const second = await opened("second", { visible: false });
    await pass(60_000);
    expect(dials.map(({ by }) => by)).toEqual(["first"]);
    expect(first.state()).toBe("live");
    second.show();
    await pass();
    expect(open()).toEqual(["second"]);
    expect(first.waits()).toBe(true);
  });

  it("gives way while it still connects, and connects once the other is gone", async () => {
    const first = await opened("first", { silent: true });
    expect(open()).toEqual(["first"]);
    const second = await opened("second");
    expect(open()).toEqual(["second"]);
    expect(first.waits()).toBe(true);
    second.close();
    await pass();
    expect(dials.map(({ by }) => by)).toEqual(["first", "second", "first"]);
  });

  it("after a lost network only the window that had the connection dials", async () => {
    const { first, second } = await two();
    dials[1]?.lose();
    await pass(1_000);
    expect(dials.map(({ by }) => by)).toEqual(["first", "second", "second"]);
    expect([first.waits(), second.state()]).toEqual([true, "live"]);
  });

  it("a return on a dead link beside a waiting window ends with one connection", async () => {
    const { first, second } = await two();
    const old = dials[1];
    if (!old) throw new Error("The second window has not dialled");
    old.silent = true;
    second.show();
    await pass();
    expect(dials).toHaveLength(3);
    dials[2]?.up.resolve();
    await pass();
    expect(open()).toEqual(["second"]);
    expect([first.waits(), second.state()]).toEqual([true, "live"]);
  });

  it("the waiting window keeps what it read, and refuses a press in words", async () => {
    const { first } = await two();
    const read = first.source.core.terminalClient();
    expect(read).toBeDefined();
    await pass(60_000);
    expect(first.source.core.terminalClient()).toBe(read);
    const refused: unknown = await first.source.core
      .registerProject("/x")
      .catch((error: unknown) => error);
    expect(neverSent(refused)).toBe(true);
    first.press();
    await pass();
    expect(first.source.core.terminalClient()).not.toBe(read);
    expect(first.source.core.terminalClient()).toBeDefined();
  });

  it.each([
    ["mouse", "pointerdown", ["pointerup", "click"]],
    ["finger", "pointerdown", ["pointerup"]],
    ["key", "keydown", ["keyup"]],
  ] as const)(
    "a press that began while the window waited starts nothing once it is connected (%s)",
    async (_what, down, rest) => {
      const { first } = await two();
      first.input(down);
      first.focus();
      await pass();
      expect([first.waits(), first.state()]).toEqual([false, "live"]);
      for (const type of rest) first.input(type);
      expect(await first.act()).toBe("never sent");
      // What it began may ask the core first and act after the answer.
      await pass(1_000);
      expect(await first.act()).toBe("never sent");
      expect(dials.at(-1)?.asked).not.toContain("project.register");

      first.input("keydown", { repeat: true });
      expect(await first.act(), "still the same press").toBe("never sent");
      first.input(down);
      expect(await first.act(), "the next press").toBe("");
      expect(dials.at(-1)?.asked).toContain("project.register");
    },
  );

  it("a press between the takeover and the connection starts nothing either", async () => {
    const { first } = await two();
    first.focus();
    // The browser has given it the turn, and it is only dialling.
    for (let step = 0; step < 100 && first.waits(); step++) {
      await Promise.resolve();
      flush();
    }
    expect([first.waits(), first.state()]).toEqual([false, "connecting"]);
    first.input("pointerdown");
    await pass();
    expect(first.state()).toBe("live");
    first.input("pointerup");
    first.input("click");
    expect(await first.act()).toBe("never sent");
    await pass(5_000);
    expect(await first.act(), "it does not hold for good").toBe("");
  });

  it("a drag that began while the window waited starts nothing where it is dropped", async () => {
    const { first } = await two();
    first.input("pointerdown");
    first.input("dragstart");
    // The browser takes the pointer away, and the drag goes on.
    first.input("pointercancel");
    await pass(1_000);
    first.focus();
    await pass(10_000);
    expect(await first.act(), "the drop").toBe("never sent");
    first.input("dragend");
    await pass(5_000);
    expect(await first.act()).toBe("");
  });

  it("a press that ended while the window waited refuses nothing later", async () => {
    const { first } = await two();
    first.input("pointerdown");
    first.input("pointerup");
    first.input("click");
    await pass(1_000);
    first.focus();
    await pass();
    expect(await first.act()).toBe("");
  });

  it("without the browser's locks each window connects, as before", async () => {
    await opened("first", { withLocks: false });
    await opened("second", { withLocks: false });
    expect(open()).toEqual(["first", "second"]);
  });
});
