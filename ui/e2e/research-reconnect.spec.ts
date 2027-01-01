// ADE-1238, a measurement and no more: where the time of a restart of the
// core goes when the rows of «Worktree» stand. Every case is the repair build
// of `ui/src/ade-1238.ts` with «Worktree» shown and no event after the
// snapshot:
// - three sizes of the list, 100, 300 and 1,084 worktrees, as the page is and
//   with the `:has()` rules of its stylesheets taken out, in WebKit and in
//   Chromium;
// - in WebKit at full size, the `:has()` rules taken out by halves: eight
//   splits by the bits of a rule's number in the order of the stylesheets,
//   each both ways.
// Each case measures in the page itself, so the numbers come from the engine
// and not from the test driver:
// - to live: from the moment the new core's snapshot is given to the page to
//   the first frame that has no banner of a stopped or connecting core;
// - the longest stretch without a frame and the longest delay of a 50 ms timer;
// - for the frame of the core that cost most: until the page's handler
//   returned, until the next task ran, what style and layout were still owed
//   then, and until the next frame;
// - every call of the page into the document in that time, by kind, attribute
//   and whether on a node of the list of rows, with its own time;
// - what the core sent, so that the builds can be seen to get the same.
// The scene is the one that was seen: the tab of a role in «Терминалы», seven
// terminals, two tasks. Every read is answered. The case writes metrics.json
// beside its output and prints it to the log. It fails only when the window
// does not come back; it judges no number. This file is for the measurement
// branch alone.
import { writeFile } from "node:fs/promises";
import { expect, test, type Page } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  epoch,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { everythingWaits, nothingWaits } from "./support/waiting-core";

/** The builds of the page, and what is shown when the core restarts. */
/** Which `:has()` rules a build takes out of the page before the core stops. */
type Take =
  | "nothing"
  | "all"
  /**
   * None is taken out: the two rules of the global roster are put back in the
   * form they had before their repair, as the control of the same run.
   */
  | "old"
  /**
   * Only those that listen to `disabled` or `aria-disabled`, which every row's
   * controls change at the loss of the core; the palette's own row apart.
   */
  | "disabled"
  /** Only those that look at any descendant of the whole page. */
  | "wide"
  /** Those whose number has `value` in this bit: the halves, eight ways. */
  | { bit: number; value: 0 | 1 };

type Variant = {
  name: string;
  history: History;
  /** How many worktrees the open project has. */
  rows: number;
  take: Take;
  engines: "both" | "webkit";
};

/**
 * What a terminal with a long history gets as its snapshot at `terminal.attach`:
 * so many lines in so many bytes. `null` is the fake core's own answer, a
 * refusal, as in every scene before this one.
 */
type History = { lines: number; bytes: number } | null;

// All of them are the repair of the rows, in the build whose global roster
// asks a role action's own `data-disabled`, with «Worktree» opened once and
// «Терминалы» shown again, as the window stood when it was seen. They differ
// in what the terminals' history is. The bounds are the core's own: a
// snapshot goes in chunks of 65,536 bytes (`pty/output.rs`, CHUNK) and is at
// most 2,097,152 bytes (`ipc/mod.rs`, max_snapshot_bytes); a terminal keeps
// 1,000 lines unless its project says otherwise and 10,000 at most
// (`pty/screen.rs`, DEFAULT_HISTORY and MAX_HISTORY).
const variants: Variant[] = [
  // The control: no attach is answered.
  { name: "H, no attach", history: null },
  // The attach is answered with the screen alone: no line of history.
  { name: "H, history off", history: { lines: 36, bytes: 4_320 } },
  { name: "H, 1000 lines", history: { lines: 1_000, bytes: 120_000 } },
  { name: "H, 10000 lines", history: { lines: 10_000, bytes: 2_097_152 } },
  // A snapshot of no bytes, which the wire allows. The first run of this
  // file did not end with it in five minutes; here it is bounded and says
  // what the page asked.
  { name: "H, empty snapshot", history: { lines: 0, bytes: 0 } },
].map((variant) => ({
  ...variant,
  rows: 1084,
  take: "nothing",
  engines: "both",
}));
/** The two rules of `global-roster.css` as they were before their repair. */
const oldRules: string[] = [];
/** The core that comes after the first one. */
const next = "01a254bc-f780-7000-8000-5eed000012b1";

type Scene = {
  first: string;
  next: string;
  project: string;
  worktrees: number;
  repair: boolean;
  stableNow: boolean;
  /** The tabs whose `terminal.updated` the new core sends, in turn. */
  terminals: Common_Terminal[];
  events: number;
  everyMs: number;
  quietMs: number;
  history: { lines: number; bytes: number } | null;
  /** The terminals whose history is long; the others have a screen of it. */
  long: string[];
};

/** One `terminal.attach` that this file answered, in ms from the snapshot. */
type Attached = {
  terminal: string;
  long: boolean;
  lines: number;
  bytes: number;
  chunks: number;
  askedMs: number;
  /** The last frame of its snapshot was given to the page. */
  sentMs: number | null;
  /** The page said that it has drawn the snapshot. */
  ackedMs: number | null;
};

/** What the page built, and the time of its building alone. */
type Built = {
  rowsMs: number;
  rows: number;
  optionsMs: number;
  options: number;
  /** Reads of a project's list of worktrees. */
  listsMs: number;
  lists: number;
  /** Who is in a folder now, asked by a row. */
  peopleMs: number;
  people: number;
  /** One folder's count of unsaved files written for all rows. */
  unsavedMs: number;
  unsaved: number;
};

type LongFrame = {
  /** From the snapshot, ms. */
  at: number;
  ms: number;
  blockingMs: number;
  scriptMs: number;
  layoutMs: number;
};

type Numbers = {
  /** From the snapshot to the first frame without the banner. */
  toLiveMs: number;
  /** The longest stretch without a frame, and when it began. */
  frameGapMs: number;
  frameGapAt: number;
  /** The longest delay of the 50 ms timer, and when it began. */
  timerLateMs: number;
  timerLateAt: number;
  /** From the snapshot to the last event the page was given. */
  eventsMs: number;
  frames: number;
  /** What this file's own work on the core's frames took in that time. */
  harnessMs: number;
  /** From the core's goodbye until all is quiet. */
  built: Built;
  /** What the new core sent and was asked, the same in every build or not. */
  replay: {
    snapshotBytes: number;
    snapshotHash: string;
    worktrees: number;
    events: number;
    frames: number;
    bytes: number;
    requests: number;
  };
  /** Chromium only; empty elsewhere. */
  longFrames: LongFrame[];
  /**
   * The frame of the core whose handling took the page longest: what kind it
   * was, when it came, until the page's handler returned, until the next task
   * ran, and until the next frame was drawn.
   */
  longest: {
    kind: string;
    at: number;
    returnedMs: number;
    nextTaskMs: number;
    nextFrameMs: number;
    /** What style and layout were still owed when that next task ran. */
    owedMs: number;
  };
  /** The sum of the handlers' own time for all frames of the core. */
  handledMs: number;
  /**
   * The page's calls into the document from the snapshot on, the costliest
   * first: what was called, with the attribute where there is one, and
   * whether on a node of the list of rows or elsewhere on the page.
   */
  calls: { call: string; count: number; ms: number }[];
  callsMs: number;
  callsCount: number;
  /** The first twelve attaches from the core's goodbye on. */
  attaches: Attached[];
  attachCount: number;
  /** What the page asked from the snapshot on, by operation. */
  asked: Record<string, number>;
  /** `quiet`: all was drawn and a second passed; `bound`: the case's limit. */
  ended: "quiet" | "bound";
  /** The longest wait for a frame and for a timer that began when live. */
  liveFrameGapMs: number;
  liveFrameGapAt: number;
  liveTimerLateMs: number;
  liveTimerLateAt: number;
  /** The bytes of history that the page said it has drawn after the snapshot. */
  consumedBytes: number;
  /** From the snapshot to the last such word of the page; 0 without one. */
  replayDoneMs: number;
};

/** From a press to what it asked for, and to a page that answers again. */
type Pressed = {
  /** To the first frame that has it. */
  shownMs: number;
  /** To the end of the last stretch in which the 50 ms timer was over 50 ms late. */
  usableMs: number;
  timerLateMs: number;
  built: Built;
};

type Measure = {
  /** The core says that it stops, and no other answers yet. */
  stop: () => void;
  /** Another core takes the next connection; the numbers come when all is quiet. */
  start: () => Promise<Numbers>;
  /** The next press, until `count` of `selector` stand, the first with `text`. */
  after: (selector: string, count: number, text: string) => Promise<Pressed>;
};

/**
 * Around the fake core's bridge: the restart of `reconnect-banner.spec.ts`, the
 * project's worktrees, the events after the snapshot and the measurement. Goes
 * after the fake core's own bridge.
 */
function measured(scene: Scene) {
  type Message = { index: number; message: unknown };
  type Row = Record<string, unknown>;
  type Answer = {
    result?: { worktrees?: Row[]; snapshot?: { worktrees?: Row[] } };
  };
  type LongEntry = PerformanceEntry & {
    blockingDuration: number;
    styleAndLayoutStart: number;
    scripts: { duration: number }[];
  };
  // What `ui/src/ade-1238.ts` reads when the page loads.
  const counted: Built = {
    rowsMs: 0,
    rows: 0,
    optionsMs: 0,
    options: 0,
    listsMs: 0,
    lists: 0,
    peopleMs: 0,
    people: 0,
    unsavedMs: 0,
    unsaved: 0,
  };
  const probe = {
    repair: scene.repair,
    stableNow: scene.stableNow,
    ...counted,
  };
  Object.assign(window, { ADE_1238: probe });
  const kinds = Object.keys(counted) as (keyof Built)[];
  const built = (): Built => {
    const now = { ...counted };
    for (const kind of kinds) now[kind] = Math.round(probe[kind]);
    return now;
  };
  const since = (then: Built): Built => {
    const now = built();
    for (const kind of kinds) now[kind] -= then[kind];
    return now;
  };
  const bridge = (
    window as unknown as {
      __TAURI_INTERNALS__: {
        transformCallback(callback: (message: unknown) => void): number;
        invoke(command: string, args: unknown): Promise<unknown>;
      };
    }
  ).__TAURI_INTERNALS__;
  const { invoke, transformCallback } = bridge;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const banner = '[data-core="failed"], [data-core="connecting"]';
  const goodbyes = new Map<number, () => void>();
  let goodbye: (() => void) | undefined;
  let name = scene.first;
  let started: Promise<void> | undefined;
  let start = () => {};
  let finish: (numbers: Numbers) => void = () => {};

  // The measurement. Nothing counts before the snapshot.
  let snapshotAt = 0;
  let liveAt = 0;
  let lastEventAt = 0;
  let sent = 0;
  let done = false;
  let frames = 0;
  let harnessMs = 0;
  let lastFrame = 0;
  let lastBeat = 0;
  let builtAtStop = built();
  const frameGap = { ms: 0, at: 0 };
  const timerLate = { ms: 0, at: 0 };
  const liveFrameGap = { ms: 0, at: 0 };
  const liveTimerLate = { ms: 0, at: 0 };
  const asked = new Map<string, number>();
  /** The case ends so long after the snapshot whatever the page does. */
  const boundMs = 40_000;
  const longFrames: LongFrame[] = [];
  const replay = {
    snapshotBytes: 0,
    snapshotHash: "",
    worktrees: 0,
    events: 0,
    frames: 0,
    bytes: 0,
    requests: 0,
  };
  // The terminals' history: this file answers `terminal.attach` itself.
  type Attach = {
    terminal: string;
    stream: number;
    seq: number;
    long: boolean;
    lines: number;
    bytes: number;
    chunks: number;
    askedAt: number;
    sentAt: number;
    ackedAt: number;
  };
  const attaches: Attach[] = [];
  let streams = 0;
  /** The event number of the core's last own frame. */
  let lastEv = 1;
  const gives = new Map<number, (message: Uint8Array) => void>();
  let give: ((message: Uint8Array) => void) | undefined;
  // One frame a task, as the desktop's channel hands them on.
  const waitingFrames: (() => void)[] = [];
  const port = new MessageChannel();
  port.port1.onmessage = () => {
    waitingFrames.shift()?.();
    if (waitingFrames.length) port.port2.postMessage(0);
  };
  const later = (step: () => void) => {
    waitingFrames.push(step);
    if (waitingFrames.length === 1) port.port2.postMessage(0);
  };
  const textFrame = (frame: object) => {
    const said = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(said.length + 1);
    message.set(said, 1);
    return message;
  };
  /** A chunk of a snapshot, as `ui/src/ipc/wire.ts` reads a data frame. */
  const snapshotFrame = (
    stream: number,
    seq: number,
    last: boolean,
    bytes: Uint8Array,
  ) => {
    const message = new Uint8Array(1 + 16 + bytes.length);
    message[0] = 1;
    const header = new DataView(message.buffer, 1, 16);
    header.setUint8(0, 2);
    header.setUint8(1, last ? 1 : 0);
    header.setUint32(4, stream);
    header.setBigUint64(8, BigInt(seq));
    message.set(bytes, 17);
    return message;
  };
  /** So many lines of coloured words in exactly so many bytes. */
  const historyOf = (lines: number, bytes: number) => {
    const buffer = new Uint8Array(bytes);
    const each = lines ? Math.floor(bytes / lines) : 0;
    for (let line = 0, at = 0; line < lines; line++) {
      const end = line === lines - 1 ? bytes : at + each;
      const head = encoder.encode(
        `\x1b[3${(line % 7) + 1}m${String(line).padStart(6, "0")}\x1b[0m `,
      );
      buffer.set(head.subarray(0, Math.max(0, end - at - 2)), at);
      for (let place = at + head.length; place < end - 2; place++)
        buffer[place] =
          (place - at) % 9 === 8 ? 32 : 97 + ((place + line) % 26);
      buffer[end - 2] = 13;
      buffer[end - 1] = 10;
      at = end;
    }
    return buffer;
  };
  /**
   * Answers what the page asks of a terminal's stream, if this scene has a
   * history, and says whether it did: then the fake core does not get it.
   */
  const ownAnswer = (body: Uint8Array) => {
    const history = scene.history;
    if (!history || body[0] !== 0) return false;
    const frame = JSON.parse(decoder.decode(body.subarray(1))) as {
      t?: string;
      id?: number;
      op?: string;
      args?: {
        terminal_id?: string;
        mode?: string;
        stream?: number;
        seq?: number;
        cols?: number;
        rows?: number;
      };
    };
    const { id, op, args = {} } = frame;
    const to = give;
    if (frame.t === "ntf" && op === "stream.ack") {
      const found = attaches.find((each) => each.stream === args.stream);
      if (found && !found.ackedAt && (args.seq ?? 0) >= found.seq) {
        found.ackedAt = performance.now();
        lastEventAt = Math.max(lastEventAt, found.ackedAt);
      }
      return true;
    }
    if (frame.t !== "req" || id === undefined || !to) return false;
    const answer = (result: object) =>
      later(() =>
        to(textFrame({ t: "res", id, ev: lastEv, ok: true, result })),
      );
    if (op === "terminal.detach") {
      answer({ stream: args.stream });
      return true;
    }
    if (op === "terminal.resize") {
      const found = attaches.find((each) => each.stream === args.stream);
      const { cols, rows, stream } = args;
      answer({ size: { cols, rows } });
      later(() =>
        to(
          textFrame({
            t: "evt",
            stream,
            name: "stream.resized",
            data: { seq: found?.seq ?? 0, cols, rows },
          }),
        ),
      );
      return true;
    }
    if (op !== "terminal.attach") return false;
    const terminal = args.terminal_id ?? "";
    const tab = scene.terminals.find((each) => each.id === terminal);
    const long = scene.long.includes(terminal);
    // A terminal without a long history has a screen of it.
    const lines = long ? history.lines : Math.min(history.lines, 36);
    const bytes = long ? history.bytes : Math.min(history.bytes, 36 * 120);
    const payload = historyOf(lines, bytes);
    const stream = ++streams;
    const seq = 1_000_000 + bytes;
    const size = { cols: 120, rows: 36 };
    const generation = tab?.generation ?? 1;
    const chunk = 65_536;
    const attach: Attach = {
      terminal,
      stream,
      seq,
      long,
      lines,
      bytes,
      chunks: Math.ceil(bytes / chunk),
      askedAt: performance.now(),
      sentAt: 0,
      ackedAt: 0,
    };
    attaches.push(attach);
    answer({
      stream,
      mode: args.mode ?? "control",
      mode_used: "snapshot",
      generation,
      state: tab?.state ?? "running",
      size,
      // The window does not set the size here: no resize is part of the scene.
      size_owner: false,
      history_lines: Math.max(history.lines, 1_000),
      output_epoch: name,
      seq_head: seq,
    });
    later(() =>
      to(
        textFrame({
          t: "evt",
          stream,
          name: "stream.snapshot",
          data: {
            snap: 1,
            seq,
            generation,
            ...size,
            encoding: "vt-replay-1",
            bytes,
          },
        }),
      ),
    );
    for (let at = 0; at < bytes; at += chunk)
      later(() => {
        // Before the page has it: the page answers within this call.
        if (at + chunk >= bytes) attach.sentAt = performance.now();
        to(
          snapshotFrame(
            stream,
            seq,
            at + chunk >= bytes,
            payload.subarray(at, at + chunk),
          ),
        );
      });
    if (!bytes)
      later(() => {
        attach.sentAt = performance.now();
      });
    return true;
  };
  const longest = {
    kind: "",
    at: 0,
    returnedMs: 0,
    nextTaskMs: 0,
    nextFrameMs: 0,
    owedMs: 0,
  };
  let handledMs = 0;
  // The page's calls into the document, timed from the snapshot on.
  const calls = new Map<string, { count: number; ms: number }>();
  /** This file's own reading of the document, which is not the page's. */
  let own = false;
  /** The engine's own `closest`, from before any of them is timed. */
  const within = Element.prototype.closest;
  const counts = () => snapshotAt > 0 && !done && !own;
  const note = (call: string, ms: number) => {
    const found = calls.get(call) ?? { count: 0, ms: 0 };
    found.count++;
    found.ms += ms;
    calls.set(call, found);
  };
  const place = (node: unknown) => {
    const element =
      node instanceof Element
        ? node
        : node instanceof Node
          ? node.parentElement
          : null;
    if (!element) return "";
    return within.call(element, ".core-worktree-list")
      ? " in list"
      : " on page";
  };
  const method = (owner: object, name: string, named = false, label = name) => {
    const holder = owner as Record<string, unknown>;
    const original = holder[name];
    if (typeof original !== "function") return;
    holder[name] = function (this: unknown, ...args: unknown[]) {
      if (!counts()) return original.apply(this, args);
      const call = `${label}${named ? ` ${String(args[0])}` : ""}${place(this)}`;
      const began = performance.now();
      try {
        return original.apply(this, args);
      } finally {
        note(call, performance.now() - began);
      }
    };
  };
  const property = (
    owner: object,
    name: string,
    reads: boolean,
    writes = !reads,
  ) => {
    const found = Object.getOwnPropertyDescriptor(owner, name);
    const { get, set } = found ?? {};
    if (!found || !get) return;
    Object.defineProperty(owner, name, {
      ...found,
      get: reads
        ? function (this: unknown) {
            if (!counts()) return get.call(this);
            const call = `read ${name}${place(this)}`;
            const began = performance.now();
            try {
              return get.call(this);
            } finally {
              note(call, performance.now() - began);
            }
          }
        : get,
      set:
        !writes || !set
          ? set
          : function (this: unknown, value: unknown) {
              if (!counts()) return set.call(this, value);
              const call = `set ${name}${place(this)}`;
              const began = performance.now();
              try {
                set.call(this, value);
              } finally {
                note(call, performance.now() - began);
              }
            },
    });
  };
  /** From the core's goodbye on, every such call of the page is timed. */
  const watch = () => {
    for (const name of ["setAttribute", "removeAttribute", "toggleAttribute"])
      method(Element.prototype, name, true);
    for (const name of [
      "remove",
      "append",
      "prepend",
      "before",
      "after",
      "replaceWith",
      "replaceChildren",
      "getBoundingClientRect",
      "getClientRects",
      "scrollIntoView",
      "scrollTo",
      "scrollBy",
      "scroll",
      "checkVisibility",
      "matches",
      "closest",
      "querySelector",
      "querySelectorAll",
    ])
      method(Element.prototype, name);
    for (const name of [
      "insertBefore",
      "appendChild",
      "removeChild",
      "replaceChild",
    ])
      method(Node.prototype, name);
    for (const name of ["add", "remove", "toggle", "replace"])
      method(DOMTokenList.prototype, name, false, `classList.${name}`);
    for (const name of ["focus", "blur"]) method(HTMLElement.prototype, name);
    for (const name of ["setProperty", "removeProperty"])
      method(CSSStyleDeclaration.prototype, name, false, `style.${name}`);
    method(window, "getComputedStyle");
    property(Node.prototype, "textContent", false);
    property(Node.prototype, "nodeValue", false);
    property(CharacterData.prototype, "data", false);
    property(Element.prototype, "className", false);
    property(Element.prototype, "innerHTML", false);
    for (const name of ["hidden", "inert", "title", "tabIndex", "innerText"])
      property(HTMLElement.prototype, name, false);
    for (const owner of [
      HTMLButtonElement.prototype,
      HTMLInputElement.prototype,
      HTMLSelectElement.prototype,
      HTMLTextAreaElement.prototype,
    ])
      for (const name of ["disabled", "value", "checked"])
        property(owner, name, false);
    for (const name of [
      "offsetParent",
      "offsetTop",
      "offsetLeft",
      "offsetWidth",
      "offsetHeight",
    ])
      property(HTMLElement.prototype, name, true);
    for (const name of [
      "clientWidth",
      "clientHeight",
      "scrollWidth",
      "scrollHeight",
    ])
      property(Element.prototype, name, true);
    for (const name of ["scrollTop", "scrollLeft"])
      property(Element.prototype, name, true, true);
  };
  /** Hands a frame of the core to the page and times what follows. */
  const handed = (body: Uint8Array, hand: () => void) => {
    if (!snapshotAt || done) return hand();
    const began = performance.now();
    hand();
    const returnedMs = performance.now() - began;
    handledMs += returnedMs;
    const kind =
      body[0] === 0
        ? (/"(?:name|t)":"([^"]+)"/.exec(
            decoder.decode(body.subarray(1, 200)),
          )?.[1] ?? "text")
        : "data";
    const mine = { kind, at: began - snapshotAt, returnedMs };
    setTimeout(() => {
      const nextTaskMs = performance.now() - began;
      if (nextTaskMs <= longest.nextTaskMs) return;
      // Whatever style and layout the writes left owing is done here.
      own = true;
      const owing = performance.now();
      document.documentElement.getBoundingClientRect();
      const owedMs = performance.now() - owing;
      own = false;
      Object.assign(longest, mine, { nextTaskMs, owedMs, nextFrameMs: 0 });
      requestAnimationFrame(() => {
        if (longest.at === mine.at)
          longest.nextFrameMs = performance.now() - began;
      });
    }, 0);
  };
  const frame = () => {
    const now = performance.now();
    if (snapshotAt) {
      frames++;
      if (now - lastFrame > frameGap.ms)
        Object.assign(frameGap, {
          ms: now - lastFrame,
          at: lastFrame - snapshotAt,
        });
      if (liveAt && lastFrame >= liveAt && now - lastFrame > liveFrameGap.ms)
        Object.assign(liveFrameGap, {
          ms: now - lastFrame,
          at: lastFrame - snapshotAt,
        });
      if (!liveAt && !document.querySelector(banner)) liveAt = now;
      // With a history the page attaches after it is live. The case waits for
      // every snapshot to be drawn, thirty seconds at most, and five seconds
      // for a first attach.
      const after = attaches.filter((each) => each.askedAt >= snapshotAt);
      const replayed = !scene.history
        ? true
        : after.length
          ? // A snapshot that is never drawn ends the case all the same.
            after.every((each) => each.ackedAt) || now - liveAt > 30_000
          : now - liveAt > 5_000;
      const quiet =
        liveAt &&
        sent === scene.events &&
        replayed &&
        now - Math.max(lastEventAt, liveAt) > scene.quietMs;
      if (quiet || now - snapshotAt > boundMs) {
        done = true;
        finish({
          ended: quiet ? "quiet" : "bound",
          attachCount: after.length,
          asked: Object.fromEntries(asked),
          liveFrameGapMs: liveFrameGap.ms,
          liveFrameGapAt: liveFrameGap.at,
          liveTimerLateMs: liveTimerLate.ms,
          liveTimerLateAt: liveTimerLate.at,
          toLiveMs: liveAt ? liveAt - snapshotAt : -1,
          frameGapMs: frameGap.ms,
          frameGapAt: frameGap.at,
          timerLateMs: timerLate.ms,
          timerLateAt: timerLate.at,
          eventsMs: lastEventAt ? lastEventAt - snapshotAt : 0,
          frames,
          harnessMs,
          built: since(builtAtStop),
          replay: { ...replay, events: sent },
          longest: { ...longest },
          handledMs,
          calls: [...calls]
            .map(([call, { count, ms }]) => ({
              call,
              count,
              ms: Math.round(ms),
            }))
            .sort((a, b) => b.ms - a.ms)
            .slice(0, 10),
          callsMs: Math.round(
            [...calls.values()].reduce((sum, { ms }) => sum + ms, 0),
          ),
          callsCount: [...calls.values()].reduce(
            (sum, { count }) => sum + count,
            0,
          ),
          attaches: attaches.slice(0, 12).map((each) => ({
            terminal: each.terminal.slice(-4),
            long: each.long,
            lines: each.lines,
            bytes: each.bytes,
            chunks: each.chunks,
            askedMs: Math.round(each.askedAt - snapshotAt),
            sentMs: each.sentAt ? Math.round(each.sentAt - snapshotAt) : null,
            ackedMs: each.ackedAt
              ? Math.round(each.ackedAt - snapshotAt)
              : null,
          })),
          consumedBytes: after.reduce(
            (sum, each) => sum + (each.ackedAt ? each.bytes : 0),
            0,
          ),
          replayDoneMs: Math.max(
            0,
            ...after.map((each) => each.ackedAt && each.ackedAt - snapshotAt),
          ),
          longFrames: longFrames.sort((a, b) => b.ms - a.ms).slice(0, 5),
        });
      }
    }
    lastFrame = now;
    if (!done) requestAnimationFrame(frame);
  };
  const beat = () => {
    const now = performance.now();
    if (snapshotAt && !done && now - lastBeat - 50 > timerLate.ms)
      Object.assign(timerLate, {
        ms: now - lastBeat - 50,
        at: lastBeat - snapshotAt,
      });
    if (
      liveAt &&
      !done &&
      lastBeat >= liveAt &&
      now - lastBeat - 50 > liveTimerLate.ms
    )
      Object.assign(liveTimerLate, {
        ms: now - lastBeat - 50,
        at: lastBeat - snapshotAt,
      });
    lastBeat = now;
  };
  if (PerformanceObserver.supportedEntryTypes.includes("long-animation-frame"))
    new PerformanceObserver((list) => {
      if (!snapshotAt || done) return;
      for (const entry of list.getEntries() as LongEntry[]) {
        const end = entry.startTime + entry.duration;
        if (end < snapshotAt) continue;
        longFrames.push({
          at: entry.startTime - snapshotAt,
          ms: entry.duration,
          blockingMs: entry.blockingDuration,
          scriptMs: entry.scripts.reduce(
            (sum, script) => sum + script.duration,
            0,
          ),
          layoutMs: entry.styleAndLayoutStart
            ? end - entry.styleAndLayoutStart
            : 0,
        });
      }
    }).observe({ type: "long-animation-frame" });

  /** The events of the new core, one every `everyMs` from the snapshot on. */
  const publish = () => {
    const tell = (
      window as unknown as {
        ADE_CONTROL_TERMINAL: (terminal: Common_Terminal) => void;
      }
    ).ADE_CONTROL_TERMINAL;
    for (let n = 0; n < scene.events; n++)
      setTimeout(
        () => {
          const terminal = scene.terminals[n % scene.terminals.length];
          if (!terminal) return;
          tell({ ...terminal, title_program: `run ${n}`, seq_head: n + 1 });
          sent++;
          lastEventAt = performance.now();
        },
        (n + 1) * scene.everyMs,
      );
  };

  /** The rows beside the project's main folder, up to `scene.worktrees`. */
  const grow = (rows: Row[] | undefined) => {
    const main = rows?.find(
      (row) => row.project_id === scene.project && row.location === "main",
    );
    if (!rows || !main) return;
    for (let n = 1; n < scene.worktrees; n++)
      rows.push({
        ...main,
        id: `01a254bc-f780-7852-8852-${String(n).padStart(12, "0")}`,
        path: `/projects/.worktrees/payments/task-${n}`,
        canonical_path: `/projects/.worktrees/payments/task-${n}`,
        location: "sibling",
        origin: "ade",
        branch: `task/${n}`,
      });
  };
  /** FNV-1a of a text, to compare what two builds of the page were given. */
  const hash = (said: string) => {
    let sum = 0x811c9dc5;
    for (let at = 0; at < said.length; at++)
      sum = Math.imul(sum ^ said.charCodeAt(at), 0x01000193);
    return (sum >>> 0).toString(16).padStart(8, "0");
  };
  /** A text frame of the core as the page gets it; true for a snapshot. */
  const fromCore = (body: Uint8Array): [Uint8Array, boolean] => {
    if (body[0] !== 0) return [body, false];
    let said = decoder.decode(body.subarray(1));
    let snapshot = false;
    if (said.includes('"worktrees":[')) {
      const answer = JSON.parse(said) as Answer;
      snapshot = Boolean(answer.result?.snapshot);
      grow(answer.result?.snapshot?.worktrees ?? answer.result?.worktrees);
      said = JSON.stringify(answer);
      // The new core's snapshot, before the page has it and before the clock.
      if (snapshot && name !== scene.first && !snapshotAt)
        Object.assign(replay, {
          snapshotBytes: said.length,
          // Without the moments of the fixture, which differ from load to load.
          snapshotHash: hash(said.replace(/"\d{4}-\d\d-\d\dT[^"]*"/g, '""')),
          worktrees: answer.result?.snapshot?.worktrees?.length ?? 0,
        });
    }
    const frame = encoder.encode(said.replaceAll(scene.first, name));
    const message = new Uint8Array(frame.length + 1);
    message.set(frame, 1);
    return [message, snapshot];
  };
  /** A frame of the page as the fake core knows its own name. */
  const toCore = (body: Uint8Array) => {
    if (snapshotAt && !done) replay.requests++;
    if (name === scene.first || body[0] !== 0) return body;
    const frame = encoder.encode(
      decoder.decode(body.subarray(1)).replaceAll(name, scene.first),
    );
    const message = new Uint8Array(frame.length + 1);
    message.set(frame, 1);
    return message;
  };
  bridge.transformCallback = (callback) => {
    // The page counts the frames it is given, and some are this file's own.
    let following = 0;
    const id = transformCallback((raw) => {
      const { message } = raw as Message;
      if (!(message instanceof Uint8Array)) {
        callback({ ...(raw as object), index: following++ });
        return;
      }
      if (message[0] === 0) {
        const ev = /"ev":(\d+)/.exec(
          decoder.decode(message.subarray(1, 160)),
        )?.[1];
        if (ev) lastEv = Number(ev);
      }
      const index = following++;
      const began = performance.now();
      const [body, snapshot] = fromCore(message);
      // The clock starts as the page is given the new core's snapshot.
      if (snapshot && name !== scene.first && !snapshotAt) {
        snapshotAt = lastFrame = lastBeat = performance.now();
        publish();
      } else if (snapshotAt && !done) {
        harnessMs += performance.now() - began;
        replay.frames++;
        replay.bytes += body.length;
      }
      handed(body, () => callback({ index, message: body }));
    });
    goodbyes.set(id, () => {
      const said = encoder.encode(
        JSON.stringify({
          t: "bye",
          code: "shutting_down",
          message: "The core is stopping",
          reconnect_after_ms: null,
        }),
      );
      callback({ index: following++, message: new Uint8Array([0, ...said]) });
    });
    gives.set(id, (message) =>
      handed(message, () => callback({ index: following++, message })),
    );
    return id;
  };
  bridge.invoke = async (command, args) => {
    if (command === "core_open") {
      await started;
      const channel = (args as { channel: { id: number } }).channel.id;
      goodbye = goodbyes.get(channel);
      give = gives.get(channel);
    }
    if (command === "core_send" && args instanceof Uint8Array) {
      if (snapshotAt && !done && args[0] === 0) {
        const op =
          /"op":"([^"]+)"/.exec(decoder.decode(args.subarray(1, 200)))?.[1] ??
          "other";
        asked.set(op, (asked.get(op) ?? 0) + 1);
      }
      if (ownAnswer(args)) return null;
    }
    return invoke(
      command,
      command === "core_send" && args instanceof Uint8Array
        ? toCore(args)
        : args,
    );
  };
  const measure: Measure = {
    stop: () => {
      name = scene.next;
      builtAtStop = built();
      // What was attached before the core's end is not of this measure.
      attaches.length = 0;
      watch();
      started = new Promise((resolve) => {
        start = resolve;
      });
      goodbye?.();
    },
    start: () => {
      const numbers = new Promise<Numbers>((resolve) => {
        finish = resolve;
      });
      setInterval(beat, 50);
      requestAnimationFrame(frame);
      start();
      return numbers;
    },
    after: (selector, count, text) =>
      new Promise<Pressed>((resolve) => {
        document.addEventListener(
          "click",
          () => {
            const began = performance.now();
            const before = built();
            let shownAt = 0;
            let lateAt = began;
            let last = began;
            let late = 0;
            const timer = setInterval(() => {
              const now = performance.now();
              late = Math.max(late, now - last - 50);
              if (now - last - 50 > 50) lateAt = now;
              last = now;
              const usableAt = Math.max(lateAt, shownAt);
              if (!shownAt || now - usableAt < 500) return;
              clearInterval(timer);
              resolve({
                shownMs: shownAt - began,
                usableMs: usableAt - began,
                timerLateMs: late,
                built: since(before),
              });
            }, 50);
            const look = () => {
              const found = document.querySelectorAll<HTMLElement>(selector);
              const first = found[0];
              if (
                first &&
                found.length >= count &&
                first.offsetParent !== null &&
                first.textContent?.includes(text)
              )
                shownAt = performance.now();
              else requestAnimationFrame(look);
            };
            requestAnimationFrame(look);
          },
          { capture: true, once: true },
        );
      }),
  };
  Object.assign(window, { ADE_MEASURE: measure });
}

const measure = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { ADE_MEASURE: Measure }).ADE_MEASURE.start(),
  );

/**
 * Presses, and says how long what the press asked for took; null when it did
 * not come in a minute and a half.
 */
async function pressed(
  page: Page,
  press: () => Promise<void>,
  selector: string,
  count: number,
  text = "",
): Promise<Pressed | null> {
  type Waits = { ADE_MEASURE: Measure; ADE_PRESSED: Promise<Pressed> };
  // The page listens before the press is made.
  await page.evaluate(
    ([selector, count, text]) => {
      const page = window as unknown as Waits;
      page.ADE_PRESSED = page.ADE_MEASURE.after(selector, count, text);
    },
    [selector, count, text] as const,
  );
  await press();
  return Promise.race([
    page.evaluate(() => (window as unknown as Waits).ADE_PRESSED),
    new Promise<null>((resolve) => setTimeout(() => resolve(null), 90_000)),
  ]);
}

/** The tab of the role and six plain terminals of the same project. */
function seven(): Common_Terminal[] {
  const role = terminals.find(({ id }) => id === workerTerminal);
  if (!role) throw new Error("The fixture has no tab of the role");
  const { agent: _agent, accounts: _accounts, ...plain } = role;
  return [
    role,
    ...Array.from({ length: 6 }, (_, n) => ({
      ...plain,
      id: `01a254bc-f780-7002-8002-5eed000012${String(n).padStart(2, "0")}`,
      title: `Терминал ${n + 1}`,
      title_user: `Терминал ${n + 1}`,
      shell: { program: "/usr/bin/bash", args: [] },
      position: n + 1,
    })),
  ];
}

// The window of the desktop, where it was seen.
test.use({ viewport: { width: 1440, height: 900 } });

for (const variant of variants)
  test(`a restart of the core, ${variant.name}`, async ({
    page,
    browserName,
  }, info) => {
    test.skip(
      variant.engines === "webkit" && browserName !== "webkit",
      "The halves are looked for in the engine that has the stall.",
    );
    // The bound of a window that never comes back; nothing else ends the case.
    test.setTimeout(120_000);
    const tabs = seven();
    const two = everythingWaits().waiting;
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      waiting: {
        ...nothingWaits().waiting,
        terminals: tabs,
        // Two tasks, as the project had.
        tasks: two.tasks,
        checks: two.checks,
      },
    });
    await page.addInitScript(measured, {
      first: epoch,
      next,
      project: teamId,
      worktrees: variant.rows,
      repair: true,
      stableNow: false,
      terminals: tabs,
      events: 0,
      everyMs: 100,
      quietMs: 1_000,
      history: variant.history,
      // Three of the seven, the shown one among them.
      long: [
        workerTerminal,
        ...tabs
          .map((tab) => tab.id)
          .filter((id) => id !== workerTerminal)
          .slice(0, 2),
      ],
    } satisfies Scene);
    const live = page.locator(".system-state:visible");
    const tablist = page.getByRole("tablist", { name: "Разделы проекта" });
    const folders = () =>
      pressed(
        page,
        () =>
          tablist.getByRole("tab", { name: "Worktree", exact: true }).click(),
        ".core-worktree-list .wt-item",
        variant.rows - 1,
      );
    // The window starts on the tab of the role in «Терминалы».
    // The window starts again, on the tab of the role in «Терминалы».
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    await expect(
      page.locator(".project-terminals .role-tab-header"),
    ).toBeVisible();
    await expect(live).toHaveText("Ядро: работает");

    // A press on «Worktree» until its rows stand, then «Терминалы» again: the
    // restart finds the rows built and the tab of the role shown.
    const rows: Pressed | null = await folders();
    const terminalsTab = tablist.getByRole("tab", {
      name: "Терминалы",
      exact: true,
    });
    await terminalsTab.click();
    await expect(terminalsTab).toHaveAttribute("aria-selected", "true");
    await expect(
      page.locator(".project-terminals .role-tab-header"),
    ).toBeVisible();
    // What the first showing started has ended before the core stops.
    await page.waitForTimeout(1_000);

    // The `:has()` rules of the page in the order of its stylesheets, and
    // those this build takes out.
    const rules = await page.evaluate(
      ({ take, oldRules }) => {
        type Holder = CSSStyleSheet | CSSGroupingRule;
        const found: { rule: CSSStyleRule; owner: Holder; selector: string }[] =
          [];
        const look = (owner: Holder, parent: string | null) => {
          for (const rule of owner.cssRules) {
            let inside = parent;
            if (rule instanceof CSSStyleRule) {
              const text = rule.selectorText;
              // A nested rule is read with its parent's selector in it.
              inside =
                parent === null
                  ? text
                  : text.includes("&")
                    ? text.replaceAll("&", `:is(${parent})`)
                    : `:is(${parent}) ${text}`;
              if (text.includes(":has("))
                found.push({ rule, owner, selector: inside });
            }
            if ("cssRules" in rule) look(rule as CSSGroupingRule, inside);
          }
        };
        for (const sheet of document.styleSheets) look(sheet, null);

        /** Where the bracket opened at `open` closes. */
        const close = (text: string, open: number) => {
          let depth = 0;
          for (let at = open; at < text.length; at++) {
            const char = text[at];
            if (char === '"' || char === "'") at = text.indexOf(char, at + 1);
            else if (char === "(" || char === "[") depth++;
            else if ((char === ")" || char === "]") && --depth === 0) return at;
            if (at < 0) break;
          }
          return text.length - 1;
        };
        /** A list of selectors in its members. */
        const split = (text: string) => {
          const parts: string[] = [];
          let start = 0;
          for (let at = 0; at < text.length; at++) {
            const char = text[at];
            if (char === "(" || char === "[") at = close(text, at);
            else if (char === ",") {
              parts.push(text.slice(start, at));
              start = at + 1;
            }
          }
          parts.push(text.slice(start));
          return parts;
        };
        const deepIn = (args: string) =>
          split(args).some((one) => !/^[>+~]/.test(one.trim()));
        /**
         * The elements of a selector that carry `:has()`: the selector cut
         * after each of them with the `:has()` left out, what the `:has()`
         * asks, and whether it asks about any descendant and not only about
         * children and siblings.
         */
        const anchors = (selector: string) => {
          const out: { anchor: string; deep: boolean; asks: string }[] = [];
          for (const part of split(selector)) {
            let start = 0;
            let kept = "";
            let has = false;
            let deep = false;
            let asks = "";
            const end = (at: number) => {
              if (has)
                out.push({
                  anchor: part.slice(0, start) + (kept.trim() || "*"),
                  deep,
                  asks,
                });
              start = at;
              kept = "";
              asks = "";
              has = deep = false;
            };
            for (let at = 0; at < part.length; at++) {
              const char = part.charAt(at);
              if (/[\s>+~]/.test(char)) {
                end(at + 1);
                continue;
              }
              if (char !== "(" && char !== "[") {
                kept += char;
                continue;
              }
              const to = close(part, at);
              const inside = part.slice(at, to + 1);
              if (char === "(" && kept.endsWith(":has")) {
                has = true;
                kept = kept.slice(0, -":has".length);
                asks += inside;
                deep ||= deepIn(inside.slice(1, -1));
              } else if (inside.includes(":has(")) {
                // `:not(:has())` and its like: the element is the one with it.
                has = true;
                kept = kept.replace(/:[\w-]+$/, "");
                const args = inside.slice(inside.indexOf(":has(") + 4);
                asks += args.slice(0, close(args, 0) + 1);
                deep ||= deepIn(args.slice(1, close(args, 0)));
              } else kept += inside;
              at = to;
            }
            end(part.length);
          }
          return out;
        };

        // The list of rows and everything it stands in, up to the document.
        const around: Element[] = [];
        for (
          let element = document.querySelector(".core-worktree-list");
          element;
          element = element.parentElement
        )
          around.push(element);
        const matches = (element: Element, selector: string) => {
          try {
            return element.matches(selector);
          } catch {
            return false;
          }
        };
        const goes = (selector: string, number: number) => {
          if (take === "nothing" || take === "old") return false;
          if (take === "all") return true;
          // What listens to `disabled` inside a `:has()`.
          if (take === "disabled")
            return (
              !selector.includes(".palette-row") &&
              anchors(selector).some(({ asks }) =>
                /disabled|:enabled/.test(asks),
              )
            );
          // What looks at any descendant of something the list stands in.
          if (take === "wide")
            return anchors(selector).some(
              ({ anchor, deep }) =>
                deep && around.some((element) => matches(element, anchor)),
            );
          return ((number >> take.bit) & 1) === take.value;
        };
        const selectors = found.map(({ rule }) => rule.selectorText);
        const taken: string[] = [];
        found.forEach(({ rule, owner, selector }, number) => {
          if (!goes(selector, number)) return;
          taken.push(rule.selectorText);
          owner.deleteRule([...owner.cssRules].indexOf(rule));
        });
        // What the build's own stylesheet has of the two forms.
        const marked = selectors.filter((selector) =>
          selector.includes("button[data-disabled]"),
        ).length;
        const unmarked = selectors.filter((selector) =>
          /:disabled[^~]*~\s*\.role-action-reason/.test(selector),
        ).length;
        const added = take === "old" ? oldRules : [];
        if (added.length) {
          const style = document.createElement("style");
          style.textContent = added
            .map((selector) => `${selector} { --ade-1238: 1; }`)
            .join("\n");
          document.head.append(style);
        }
        const sheets = [...document.styleSheets];
        return {
          selectors,
          taken,
          marked,
          unmarked,
          // As the engine read them back, so a rule it did not take shows.
          added: added.length
            ? [...(sheets[sheets.length - 1]?.cssRules ?? [])].map((rule) =>
                rule instanceof CSSStyleRule ? rule.selectorText : rule.cssText,
              )
            : [],
        };
      },
      { take: variant.take, oldRules },
    );
    const taken = rules.taken.length;
    // Once per kind: which rules the page had, and which a group took out.
    if (info.repeatEachIndex === 0 && variant.rows === 1084) {
      if (variant.take === "all")
        console.log(
          `ADE-1238 rules ${browserName} all ${JSON.stringify(rules.selectors)}`,
        );
      else if (variant.take === "old")
        console.log(
          `ADE-1238 rules ${browserName} old ${JSON.stringify(rules.added)}`,
        );
      else if (typeof variant.take === "string" && variant.take !== "nothing")
        console.log(
          `ADE-1238 rules ${browserName} ${variant.take} ${JSON.stringify(rules.taken)}`,
        );
    }

    const stopped = page.locator('[data-core="failed"]');
    await page.evaluate(() =>
      (window as unknown as { ADE_MEASURE: Measure }).ADE_MEASURE.stop(),
    );
    await expect(stopped).toHaveAttribute("data-cause", "stopped");
    // The window is at its next try, which waits for a core.
    await expect(stopped).toHaveAttribute("data-trying", "");

    const numbers = await measure(page);
    const state = await live.first().textContent();

    // What the terminal's view says of itself once the measure has ended.
    const screens = await page.locator(".terminal-screen").evaluateAll((all) =>
      all.map((each) => ({
        attachment: each.getAttribute("data-attachment"),
        renderer: each.getAttribute("data-renderer"),
        shown: (each as HTMLElement).offsetParent !== null,
        rows: each.querySelectorAll(".xterm-rows > div").length,
      })),
    );
    const metrics = {
      engine: browserName,
      variant: variant.name,
      history: variant.history,
      state,
      screens,
      take: variant.take,
      taken,
      added: rules.added.length,
      marked: rules.marked,
      unmarked: rules.unmarked,
      hasRules: rules.selectors.length,
      worktrees: variant.rows,
      run: info.repeatEachIndex,
      ...numbers,
      rows,
    };
    await writeFile(
      info.outputPath("metrics.json"),
      `${JSON.stringify(metrics, null, 2)}\n`,
    );
    console.log(`ADE-1238 metrics ${JSON.stringify(metrics)}`);
    // Without its stylesheets the page may show more than one such line.
    await expect(live.first()).toHaveText("Ядро: работает");
  });
