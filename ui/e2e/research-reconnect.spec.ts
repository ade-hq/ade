// ADE-1238, a measurement and no more: what the page costs after a restart of
// the core with 1,084 worktrees in the open project, in two builds of the same
// page that `ui/src/ade-1238.ts` switches:
// - V0: the page as it is;
// - R: the repair, in which an unchanged worktree keeps its object and an
//   unchanged list its array, and the rows of «Worktree» are built when the
//   tab is first shown.
// Each build meets the restart twice: with «Терминалы» shown, and with
// «Worktree» shown. Each case measures in the page itself, so the numbers come
// from the engine and not from the test driver:
// - to live: from the moment the new core's snapshot is given to the page to
//   the first frame that has no banner of a stopped or connecting core;
// - the longest stretch without a frame, and the longest delay of a 50 ms
//   timer, from that same moment until a second after the last event;
// - what the page spent in the marked pieces of its work in that time;
// - what the core sent, so that the builds can be seen to get the same.
// Each case also measures the first opening of the project from the list
// after the window's start, and a press on the «Worktree» tab until its rows
// stand.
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
  teamProject,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { everythingWaits, nothingWaits } from "./support/waiting-core";

/** The builds of the page, and what is shown when the core restarts. */
const variants = [
  // Where the time goes between the page's script and the engine's own work:
  // the repair with «Worktree» shown and no event after the snapshot, as it
  // is, and with one thing taken away just before the core stops.
  { name: "R", take: "nothing" },
  // The rules of the stylesheets that have `:has()`.
  { name: "R-has", take: "has" },
  // Every stylesheet.
  { name: "R-css", take: "css" },
  // The list of rows out of the document: the page's script goes on writing
  // to the rows, and the engine has nothing of them to style or lay out.
  { name: "R-list", take: "list" },
].map((variant) => ({
  ...variant,
  repair: true,
  stable: false,
  shown: "worktree",
  events: 0,
}));
/** How many worktrees the open project has. */
const worktrees = 1084;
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
  };
  /** The sum of the handlers' own time for all frames of the core. */
  handledMs: number;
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
  const longest = {
    kind: "",
    at: 0,
    returnedMs: 0,
    nextTaskMs: 0,
    nextFrameMs: 0,
  };
  let handledMs = 0;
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
      Object.assign(longest, mine, { nextTaskMs, nextFrameMs: 0 });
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
      if (!liveAt && !document.querySelector(banner)) liveAt = now;
      if (
        liveAt &&
        sent === scene.events &&
        now - Math.max(lastEventAt, liveAt) > scene.quietMs
      ) {
        done = true;
        finish({
          toLiveMs: liveAt - snapshotAt,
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
      builtAtStop = built();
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
    // The bound of a window that never comes back; nothing else ends the case.
    test.setTimeout(300_000);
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
      repair: variant.repair,
      stableNow: variant.stable,
      terminals: tabs,
      events: variant.events,
      everyMs: 100,
      quietMs: 1_000,
    } satisfies Scene);
    const live = page.locator(".system-state:visible");
    const head = page.locator(".project-head");
    const tablist = page.getByRole("tablist", { name: "Разделы проекта" });
    const folders = () =>
      pressed(
        page,
        () =>
          tablist.getByRole("tab", { name: "Worktree", exact: true }).click(),
        ".core-worktree-list .wt-item",
        worktrees - 1,
      );
    const failed = (error: unknown) => ({
      error: error instanceof Error ? error.message : String(error),
    });

    // The first opening of the project after the window's start. What goes
    // wrong here is written down and loses no number from below.
    type First = {
      /** What the window showed before the press, if a project at all. */
      before: string | null;
      open: Pressed | null;
      openedTab: string | null;
    };
    let first: First | { error: string };
    try {
      await page.goto("/");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      // The card is there once the core's snapshot is.
      const card = page.locator(`.project-item[data-project-id="${teamId}"]`);
      await expect(card).toBeVisible({ timeout: 60_000 });
      const before =
        (await head.count()) > 0 ? await head.first().textContent() : null;
      const open = await pressed(
        page,
        () => card.click(),
        ".project-head",
        1,
        teamProject.name,
      );
      const openedTab = await tablist
        .locator('[role="tab"][aria-selected="true"]')
        .textContent({ timeout: 60_000 });
      first = { before, open, openedTab };
    } catch (error) {
      first = failed(error);
    }

    // The window starts again, on the tab of the role in «Терминалы».
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    await expect(
      page.locator(".project-terminals .role-tab-header"),
    ).toBeVisible();
    await expect(live).toHaveText("Ядро: работает");

    // A press on «Worktree» until its rows stand, before the restart. The
    // restart finds the tab shown, or hidden again behind «Терминалы».
    const rows: Pressed | null = await folders();
    // What the first showing started has ended before the core stops.
    await page.waitForTimeout(2_000);
    if (variant.shown === "hidden") {
      const terminalsTab = tablist.getByRole("tab", {
        name: "Терминалы",
        exact: true,
      });
      await terminalsTab.click();
      await expect(terminalsTab).toHaveAttribute("aria-selected", "true");
      await expect(
        page.locator(".project-terminals .role-tab-header"),
      ).toBeVisible();
    }

    // What this build takes away, and how much of it there was.
    const taken = await page.evaluate((take) => {
      if (take === "list") {
        const list = document.querySelector(".core-worktree-list");
        const rows = list?.querySelectorAll(".wt-item").length ?? 0;
        list?.remove();
        // The rows stay the page's: its script writes to them as before.
        Object.assign(window, { ADE_TAKEN_LIST: list });
        return rows;
      }
      if (take === "css") {
        for (const sheet of document.styleSheets) sheet.disabled = true;
        return document.styleSheets.length;
      }
      if (take !== "has") return 0;
      let removed = 0;
      const clear = (rules: CSSRuleList, drop: (index: number) => void) => {
        for (let index = rules.length - 1; index >= 0; index--) {
          const rule = rules[index];
          if (
            rule instanceof CSSStyleRule &&
            rule.selectorText.includes(":has(")
          ) {
            drop(index);
            removed++;
          } else if (rule instanceof CSSGroupingRule)
            clear(rule.cssRules, (at) => rule.deleteRule(at));
        }
      };
      for (const sheet of document.styleSheets)
        clear(sheet.cssRules, (at) => sheet.deleteRule(at));
      return removed;
    }, variant.take);

    const stopped = page.locator('[data-core="failed"]');
    await page.evaluate(() =>
      (window as unknown as { ADE_MEASURE: Measure }).ADE_MEASURE.stop(),
    );
    await expect(stopped).toHaveAttribute("data-cause", "stopped");
    // The window is at its next try, which waits for a core.
    await expect(stopped).toHaveAttribute("data-trying", "");

    const numbers = await measure(page);
    // Without its stylesheets the page may show more than one such line.
    await expect(live.first()).toHaveText("Ядро: работает");

    const metrics = {
      engine: browserName,
      variant: variant.name,
      shown: variant.shown,
      events: variant.events,
      take: variant.take,
      taken,
      worktrees,
      run: info.repeatEachIndex,
      ...numbers,
      first,
      rows,
    };
    await writeFile(
      info.outputPath("metrics.json"),
      `${JSON.stringify(metrics, null, 2)}\n`,
    );
    console.log(`ADE-1238 metrics ${JSON.stringify(metrics)}`);
  });
