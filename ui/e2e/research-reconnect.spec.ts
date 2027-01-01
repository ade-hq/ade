// ADE-1238, a measurement and no more: what the page costs after a restart of
// the core, with 3 and with 1,084 worktrees in the open project. Each case
// measures in the page itself, so the numbers come from the engine and not
// from the test driver:
// - to live: from the moment the new core's snapshot is given to the page to
//   the first frame that has no banner of a stopped or connecting core;
// - the longest stretch without a frame, and the longest delay of a 50 ms
//   timer, from that same moment until a second after the last event;
// - in Chromium, the five longest animation frames with their script and
//   layout parts.
// The scene is the one that was seen: the tab of a role in «Терминалы», seven
// terminals, two tasks, and 60 `terminal.updated` in the six seconds after the
// snapshot. Every read is answered. The case writes metrics.json beside its
// output and prints it to the log. It fails only when the window does not come
// back; it judges no number. This file is for the measurement branch alone.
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

/** How many worktrees the open project has, the few and the many. */
const sizes = [3, 1084];
/** The core that comes after the first one. */
const next = "01a254bc-f780-7000-8000-5eed000012b1";

type Scene = {
  first: string;
  next: string;
  project: string;
  worktrees: number;
  /** The tabs whose `terminal.updated` the new core sends, in turn. */
  terminals: Common_Terminal[];
  events: number;
  everyMs: number;
  quietMs: number;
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
  /** Chromium only; empty elsewhere. */
  longFrames: LongFrame[];
};

type Measure = {
  /** The core says that it stops, and no other answers yet. */
  stop: () => void;
  /** Another core takes the next connection; the numbers come when all is quiet. */
  start: () => Promise<Numbers>;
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
  const frameGap = { ms: 0, at: 0 };
  const timerLate = { ms: 0, at: 0 };
  const longFrames: LongFrame[] = [];
  const frame = () => {
    const now = performance.now();
    if (snapshotAt) {
      frames++;
      if (now - lastFrame > frameGap.ms)
        Object.assign(frameGap, {
          ms: now - lastFrame,
          at: lastFrame - snapshotAt,
        });
      if (!liveAt && !document.querySelector(banner)) liveAt = now;
      if (
        liveAt &&
        sent === scene.events &&
        now - lastEventAt > scene.quietMs
      ) {
        done = true;
        finish({
          toLiveMs: liveAt - snapshotAt,
          frameGapMs: frameGap.ms,
          frameGapAt: frameGap.at,
          timerLateMs: timerLate.ms,
          timerLateAt: timerLate.at,
          eventsMs: lastEventAt - snapshotAt,
          frames,
          harnessMs,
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
    }
    const frame = encoder.encode(said.replaceAll(scene.first, name));
    const message = new Uint8Array(frame.length + 1);
    message.set(frame, 1);
    return [message, snapshot];
  };
  /** A frame of the page as the fake core knows its own name. */
  const toCore = (body: Uint8Array) => {
    if (name === scene.first || body[0] !== 0) return body;
    const frame = encoder.encode(
      decoder.decode(body.subarray(1)).replaceAll(name, scene.first),
    );
    const message = new Uint8Array(frame.length + 1);
    message.set(frame, 1);
    return message;
  };
  bridge.transformCallback = (callback) => {
    let following = 0;
    const id = transformCallback((raw) => {
      const { index, message } = raw as Message;
      following = index + 1;
      if (!(message instanceof Uint8Array)) {
        callback(raw);
        return;
      }
      const began = performance.now();
      const [body, snapshot] = fromCore(message);
      // The clock starts as the page is given the new core's snapshot.
      if (snapshot && name !== scene.first && !snapshotAt) {
        snapshotAt = lastFrame = lastBeat = performance.now();
        publish();
      } else if (snapshotAt && !done) harnessMs += performance.now() - began;
      callback({ index, message: body });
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
      callback({ index: following, message: new Uint8Array([0, ...said]) });
    });
    return id;
  };
  bridge.invoke = async (command, args) => {
    if (command === "core_open") {
      await started;
      goodbye = goodbyes.get((args as { channel: { id: number } }).channel.id);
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
  };
  Object.assign(window, { ADE_MEASURE: measure });
}

const measure = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as { ADE_MEASURE: Measure }).ADE_MEASURE.start(),
  );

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

for (const worktrees of sizes)
  test(`a restart of the core with ${String(worktrees)} worktrees`, async ({
    page,
    browserName,
  }, info) => {
    // The bound of a window that never comes back; nothing else ends the case.
    test.setTimeout(180_000);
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
      worktrees,
      terminals: tabs,
      events: 60,
      everyMs: 100,
      quietMs: 1_000,
    } satisfies Scene);
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    await expect(
      page.locator(".project-terminals .role-tab-header"),
    ).toBeVisible();
    await expect(page.locator(".system-state:visible")).toHaveText(
      "Ядро: работает",
    );

    const stopped = page.locator('[data-core="failed"]');
    await page.evaluate(() =>
      (window as unknown as { ADE_MEASURE: Measure }).ADE_MEASURE.stop(),
    );
    await expect(stopped).toHaveAttribute("data-cause", "stopped");
    // The window is at its next try, which waits for a core.
    await expect(stopped).toHaveAttribute("data-trying", "");

    const numbers = await measure(page);
    await expect(page.locator(".system-state:visible")).toHaveText(
      "Ядро: работает",
    );
    const metrics = {
      engine: browserName,
      worktrees,
      run: info.repeatEachIndex,
      ...numbers,
    };
    await writeFile(
      info.outputPath("metrics.json"),
      `${JSON.stringify(metrics, null, 2)}\n`,
    );
    console.log(`ADE-1238 metrics ${JSON.stringify(metrics)}`);
  });
