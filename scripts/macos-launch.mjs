#!/usr/bin/env node
// Starts the packaged ADE.app the way a person does and proves that it works.
//
//   node scripts/macos-launch.mjs <ADE-macos-arch.zip> <output directory>
//
// The app is the release build from the archive that CI uploads, so it has no
// test hooks. The check opens it with `open`, uses it through the keyboard and
// reads the result off the window's own picture. It asks the core's endpoint,
// where every process of the same user is the owner (core-ipc 3.1), only
// whether the core runs and which terminal the window opened. In order:
//
//   build     the app names the whole build id of this run: the version, the
//             release number and the commit;
//   window    a window of the app is on the screen and stays there;
//   core      the core that the window started welcomes a client within a
//             bound, names the same build id and is ready;
//   terminal  ⌘K opens a project and ⌘T a terminal in it, and the result of a
//             command typed into the window can be read in the window;
//   shot      window.png, the picture it was read from, is whole;
//   app menu  «New Terminal» in the File menu of the menu bar opens a terminal
//             in the window that is open, and «Command Palette…» in the View
//             menu, chosen while the window is closed in the Dock, opens the
//             window with the palette in it (platform.md 8); menu-window.png
//             and menu-dock.png show each result;
//   first click  with Finder in front, one click of the mouse on the search
//             field in the bar opens the palette in the window behind it, and
//             so does one click a moment after ⌘Tab brought the window to the
//             front (platform.md 8); click-finder.png and click-switch.png
//             show each result, and the same names with «before» the window
//             just before the click;
//   header    a drag of the bar's empty space moves the window and leaves its
//             size, a double-click there zooms it and another one brings it
//             back, and after full screen the window, the traffic lights and
//             the parts of the bar are where they were (platform.md 8); the
//             pictures header-*.png show each result, those of the drag and
//             the zoom the whole screen;
//   keep      the red button closes the window while the app, the core and the
//             terminal go on, a click on the Dock icon opens the window again,
//             and ⌘Q ends the app but neither the core nor the terminal;
//   stopped   with «stop» chosen, the red button also stops the core and leaves
//             the app in the Dock, a click there starts the core again, and ⌘Q
//             ends both;
//   ask       with «ask» chosen, the red button and ⌘Q ask in the window first,
//             Escape keeps the app, and each answer does what it says;
//   menu      «Quit» in the menu of the Dock icon asks like ⌘Q while the window
//             is open, and ends the app at once when it is not;
//   again     ⌘Q twice and «Quit» in the Dock before the answer ask once and
//             end nothing; after Escape the red button still closes the window
//             and the Dock brings back one window; with «stop» chosen, ⌘Q twice
//             ends the app only after its core;
//   stop      the app and its core end, and no process of the run is left.
//
// The output directory gets launch.log, the app's own output, the core's logs
// and, after a failure, a screenshot of the display. Logs never stand in for
// window.png. The run ends its processes whatever happened before, also when
// it is interrupted.
//
// ADE_LAUNCH_BREAK spoils one thing outside the product, on the unpacked copy
// or the running processes, to show that check going red on the same commit:
//
//   window    the app quits as soon as its interface is ready;
//   core      the unpacked app has no core executable;
//   welcome   the core is frozen: it takes a connection and never answers;
//   terminal  the terminal's shell is frozen;
//   blank     the command prints its result and clears the terminal at once;
//   late      the result is read from the window after the bound for it;
//   shot      window.png is cut in half;
//   hang      the check stops with everything open until the job interrupts it;
//   ps        the same, and there is no `ps` any more;
//   slow      the same, and `ps` and `pgrep` answer only after the time that an
//             interrupted run has to end its processes.
//
// The app uses the real folders of the user, so this runs on a GitHub-hosted
// macOS runner only, and refuses when ADE already has data there.
import { execFile } from "node:child_process";
import {
  appendFileSync,
  cpSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  realpathSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { createConnection } from "node:net";
import { homedir, tmpdir } from "node:os";
import { basename, join } from "node:path";
import { randomBytes } from "node:crypto";
import { setTimeout as sleep } from "node:timers/promises";
import { readPng } from "./ci/png.mjs";

if (process.env.GITHUB_ACTIONS !== "true" || process.platform !== "darwin") {
  console.error("Start the packaged app on a GitHub-hosted macOS runner");
  process.exit(1);
}
const [archive, output] = process.argv.slice(2);
if (!archive || !output) {
  console.error("Usage: macos-launch.mjs <archive> <output directory>");
  process.exit(2);
}

const broken = process.env.ADE_LAUNCH_BREAK || "none";
const breaks = [
  "none",
  "window",
  "core",
  "welcome",
  "terminal",
  "blank",
  "late",
  "shot",
  "hang",
  "ps",
  "slow",
];
if (!breaks.includes(broken)) {
  console.error(`Unknown ADE_LAUNCH_BREAK: ${broken}`);
  process.exit(2);
}
const { ADE_BUILD_RELEASE: release, ADE_BUILD_COMMIT: commit } = process.env;
if (!release || !commit) {
  console.error("Set ADE_BUILD_RELEASE and ADE_BUILD_COMMIT as for the build");
  process.exit(2);
}

/** No process of this run is older. */
const BEGAN = Date.now();
/** A name that no palette action matches, so the project is the first row. */
const PROJECT = "packaged-check";
const WINDOW_BOUND = 30_000;
/** A window that opens and goes away again is not an open window. */
const WINDOW_STAYS = 3_000;
/** `START_BOUND` and the login shell's environment (platform.md 3.2, 5.3). */
const CORE_BOUND = 45_000;
/** One connection's wait for the core's welcome; then the next one tries. */
const WELCOME_BOUND = 5_000;
const TERMINAL_BOUND = 20_000;
/** The first reading of a picture loads the system's text recognition. */
const READING_BOUND = 40_000;
/** A window closes, a question appears or the app quits. */
const CLOSE_BOUND = 15_000;
/** The page of a new window connects to the core and watches for its close. */
const PAGE_READY = 5_000;
/** The menu of the Dock icon opens; a slow machine takes more than a moment. */
const MENU_BOUND = 5_000;
/** ⌘Tab brings the app to the front. */
const SWITCH_BOUND = 5_000;
/**
 * A hand's time between the app being seen in front after ⌘Tab and the click.
 * Being in front is not enough, macOS itself drops an earlier click: TextEdit,
 * already in front, loses it too, up to 241 ms after the keys, and both take it
 * from about 350 ms (macOS 15, run 51533686691).
 */
const SWITCHER_TIME = 600;
/** The window rests after a move, a zoom or the way in or out of full screen. */
const MOVE_BOUND = 15_000;
/**
 * How far a dragged window may stay behind the pointer: the page starts the
 * move only after the first few pixels, and the system takes it from there.
 */
const DRAG_SLACK = 24;
/** Where the traffic lights stand in the bar, whose row is 56 px high. */
const LIGHTS = { top: 22, bottom: 34 };
/** The core's ordered stop takes at most 35 s (platform.md 3.2). */
const STOP_BOUND = 40_000;
/**
 * All checks together, out of the 6 minutes of the job's step: the ordered
 * stop, the logs and the last screenshot need the rest.
 */
const CHECKS_BOUND = 260_000;
const CLOSING_BOUND = 60_000;
/**
 * GitHub interrupts a step with SIGINT, SIGTERM 7.5 s later and SIGKILL after
 * 2.5 s more. The processes get this much of it and the logs the rest.
 */
const KILL_BOUND = 5_000;
/** One listing of the processes, so that a slow one leaves time for another. */
const LISTING_BOUND = 3_000;

const support = join(homedir(), "Library/Application Support/ADE");
const logs = join(homedir(), "Library/Logs/ADE");
const socketPath = join(support, "run/core.sock");
const repository = join(homedir(), "project", PROJECT);

function say(line) {
  console.log(line);
  appendFileSync(join(output, "launch.log"), `${line}\n`);
}

/** When the checks, or the shutdown after them, must be over. */
let finishBy = Date.now() + CHECKS_BOUND;
/** When the wait that now runs must be over. */
let waitBy = Infinity;
let interrupted = false;

/** A step's own bound, or the time that is left when that is less. */
function within(bound) {
  if (interrupted) throw new Error("the check was interrupted");
  const rest = Math.min(finishBy, waitBy) - Date.now();
  if (rest <= 0) throw new Error("no time is left for the check");
  return Math.min(bound, rest);
}

/** The tools that this check itself has running. */
const tools = new Set();

/** Runs a tool without blocking, so that an interrupt is handled at once. */
function tool(program, args, bound, env = process.env) {
  return new Promise((resolve, reject) => {
    const child = execFile(
      program,
      args,
      { encoding: "utf8", env },
      (error, printed) => {
        clearTimeout(timer);
        tools.delete(child);
        if (error) reject(error);
        else resolve(printed);
      },
    );
    tools.add(child);
    // Rejects by itself: a killed tool's own child can hold the output open.
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(new Error(`${program} took longer than ${Math.round(bound)} ms`));
    }, bound);
  });
}

async function run(program, args) {
  return tool(program, args, within(30_000));
}

let ps = "/bin/ps";
let pgrep = "/usr/bin/pgrep";

/**
 * The processes of this run that lived when they were last listed: those of
 * the bundle and those below them. A shell of a terminal runs outside the
 * bundle and outlives a killed core, so it is remembered from the time when
 * its parent still lived. A process id alone can come back for another
 * process, so the key holds the start time too.
 */
let ours = new Map();

/**
 * What the system's libproc told of the processes of this run while the core
 * lived: the start time to the microsecond, the user and the program's path.
 */
let identities = [];

/**
 * Runs inside `osascript` and needs neither `ps` nor `pgrep`: libproc names
 * the start time, the user and the program of each process. A process is of
 * this run when all three are right:
 *
 * - its program is in the bundle, a random folder made for this run, it is
 *   the user's and it started after the check did; or
 * - it is the user's and a living process of this run started it; or
 * - it still has the start time, the user and the program noted in `known`.
 *
 * One that is known by less than that and cannot be told from another process
 * is `unknown` and gets no signal. With `until` the others get SIGKILL right
 * after they were checked, again and again until none is left.
 */
function byIdentity({ programs, user, began, known, remembered, until }) {
  /* global ObjC, $, delay */
  ObjC.import("Foundation");
  const functions = {
    proc_listallpids: ["int", ["void *", "int"]],
    proc_pidinfo: [
      "int",
      ["int", "int", "unsigned long long", "void *", "int"],
    ],
    proc_pidpath: ["int", ["int", "void *", "unsigned int"]],
    kill: ["int", ["int", "int"]],
    __error: ["int *", []],
  };
  for (const name of Object.keys(functions))
    ObjC.bindFunction(name, functions[name]);
  // From <sys/proc_info.h>, <sys/proc.h>, <sys/errno.h> and <signal.h>.
  const PROC_PIDTBSDINFO = 3;
  const INFO_SIZE = 136;
  const PATH_SIZE = 4096;
  const SZOMB = 5;
  const ESRCH = 3;
  const SIGKILL = 9;
  const LATIN1 = 5;
  const UTF8 = 4;

  const buffer = $.NSMutableData.dataWithLength(1 << 18);
  const text = (length, encoding) =>
    ObjC.unwrap(
      $.NSString.alloc.initWithDataEncoding(
        buffer.subdataWithRange($.NSMakeRange(0, length)),
        encoding,
      ),
    );
  const number = (bytes, at) =>
    [3, 2, 1, 0].reduce((sum, i) => sum * 256 + bytes.charCodeAt(at + i), 0);

  /** Nothing for a process that ended, `{ pid }` for one that stays closed. */
  const look = (pid) => {
    const size = $.proc_pidinfo(
      pid,
      PROC_PIDTBSDINFO,
      1,
      buffer.mutableBytes,
      INFO_SIZE,
    );
    if (size !== INFO_SIZE)
      return $.__error()[0] === ESRCH ? undefined : { pid };
    const info = text(INFO_SIZE, LATIN1);
    if (number(info, 4) === SZOMB) return undefined;
    const length = $.proc_pidpath(pid, buffer.mutableBytes, PATH_SIZE);
    return {
      pid,
      parent: number(info, 16),
      user: number(info, 20),
      seconds: number(info, 120) + number(info, 124) * 2 ** 32,
      micros: number(info, 128),
      path: length > 0 ? text(length, UTF8) : "",
    };
  };
  const list = () => {
    const count = $.proc_listallpids(buffer.mutableBytes, buffer.length);
    if (count <= 0) throw new Error("libproc listed no processes");
    const bytes = text(count * 4, LATIN1);
    const all = [];
    for (let i = 0; i < count; i++) {
      const pid = number(bytes, i * 4);
      if (pid > 1) all.push(pid);
    }
    return all.map(look).filter((each) => each && each.path);
  };
  const started = (each) => each.seconds + each.micros / 1e6;
  const same = (a, b) =>
    a.pid === b.pid &&
    a.seconds === b.seconds &&
    a.micros === b.micros &&
    a.user === b.user &&
    a.path === b.path;

  const noted = [...known];
  const ended = [];
  for (;;) {
    const mine = list().filter((each) => each.user === user);
    const living = new Map();
    for (let size = -1; size !== living.size;) {
      size = living.size;
      for (const each of mine) {
        const parent = living.get(each.parent);
        if (
          (each.path.startsWith(programs) && started(each) >= began) ||
          (parent && started(each) >= started(parent)) ||
          noted.some((one) => same(one, each))
        )
          living.set(each.pid, each);
      }
    }
    // A shell outlives its core: from now on it is known by itself.
    for (const each of living.values())
      if (!noted.some((one) => same(one, each))) noted.push(each);
    if (until)
      for (const each of living.values()) {
        const now = look(each.pid);
        if (!now || !same(now, each)) continue;
        $.kill(each.pid, SIGKILL);
        if (!ended.some((one) => same(one, each))) ended.push(each);
      }
    if (!until || !living.size || Date.now() >= until) {
      const unknown = [...known, ...remembered]
        .filter(({ pid, seconds }) => {
          const now = look(pid);
          // Another start time: the number went to another process.
          return (
            now &&
            !living.has(pid) &&
            (now.seconds === undefined || now.seconds === seconds)
          );
        })
        .map(({ pid }) => pid);
      return {
        living: [...living.values()],
        ended,
        unknown: [...new Set(unknown)],
      };
    }
    delay(0.05);
  }
}

/** Asks libproc; kills what is surely of this run when `until` is given. */
async function checked(bound, until) {
  const input = {
    programs,
    user: process.getuid(),
    began: BEGAN / 1000,
    known: identities,
    remembered: [...ours].map(([key, pid]) => ({
      pid,
      seconds: Date.parse(`${key.slice(key.indexOf(" ") + 1)} UTC`) / 1000,
    })),
    until,
  };
  const script = `JSON.stringify((${byIdentity})(${JSON.stringify(input)}))`;
  try {
    return JSON.parse(
      await tool(
        "/usr/bin/osascript",
        ["-l", "JavaScript", "-e", script],
        bound,
      ),
    );
  } catch (error) {
    // The message of a failed tool repeats the whole script before the cause.
    const cause = error.message.trim().split("\n").at(-1);
    throw new Error(cause, { cause: error });
  }
}

/**
 * Lists the processes and remembers those of this run. One that ended and only
 * waits for its parent (state Z) is not listed.
 */
async function listed(bound) {
  const printed = await tool(
    ps,
    ["-axww", "-o", "pid=,ppid=,stat=,lstart=,command="],
    bound,
    { LC_ALL: "C", TZ: "UTC" },
  );
  const all = printed
    .split("\n")
    .map((line) =>
      /^\s*(\d+)\s+(\d+)\s+([^Z\s]\S*)\s+(\S+\s+\S+\s+\d+\s+\S+\s+\d+)\s+(.*)$/.exec(
        line,
      ),
    )
    .filter((match) => match !== null)
    .map(([, pid, parent, , since, command]) => ({
      pid: Number(pid),
      parent: Number(parent),
      key: `${pid} ${since}`,
      command,
    }));
  const living = new Map();
  const pids = new Set();
  for (let size = -1; size !== pids.size;) {
    size = pids.size;
    for (const { pid, parent, key, command } of all)
      if (ours.has(key) || command.startsWith(programs) || pids.has(parent)) {
        living.set(key, pid);
        pids.add(pid);
      }
  }
  ours = living;
  return all;
}

/** The processes started from this bundle, by the path of their program. */
async function processes(program) {
  return (await listed(within(LISTING_BOUND)))
    .filter(({ command }) => command.startsWith(program))
    .map(({ pid }) => pid);
}

/** The process ids that `pgrep` finds; it answers 1 when there are none. */
async function found(args, bound) {
  try {
    return (await tool(pgrep, args, bound))
      .split("\n")
      .filter(Boolean)
      .map(Number);
  } catch (error) {
    if (error.code === 1) return [];
    throw error;
  }
}

/**
 * The processes of this run without `ps`: those with the bundle's path, a
 * random folder made for this run, and the children of these. A process id
 * that is only remembered is not enough.
 */
async function foundByPath(bound) {
  const parents = [...ours.values()];
  const [bundle, ...children] = await Promise.all([
    found(["-f", `^${programs}`], bound),
    ...parents.map((pid) => found(["-P", `${pid}`], bound)),
  ]);
  const pids = new Set(bundle);
  for (const [index, parent] of parents.entries())
    if (pids.has(parent)) for (const pid of children[index]) pids.add(pid);
  return [...pids];
}

/**
 * Every process that is now known to be of this run. Both ways start at once,
 * so a slow or failed `ps` costs no second wait.
 */
async function left(bound) {
  const byPath = foundByPath(bound);
  byPath.catch(() => undefined);
  try {
    await listed(bound);
    return [...ours.values()];
  } catch {
    return byPath;
  }
}

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return error.code === "EPERM";
  }
}

function signal(pid, name) {
  try {
    process.kill(pid, name);
  } catch {
    // It ended between the listing and the signal.
  }
}

/**
 * Kills what `ps` or `pgrep` finds until nothing is found, `deadline` or
 * `over.now`. Returns whether one of them ever answered.
 */
async function killListed(deadline, over) {
  let answered = false;
  let problem;
  for (;;) {
    const rest = deadline - Date.now();
    if (rest <= 0 || over.now) break;
    try {
      const pids = await left(Math.min(LISTING_BOUND, rest));
      if (over.now) break;
      if (!answered && pids.length) say(`processes to end: ${pids.join(" ")}`);
      answered = true;
      if (!pids.length) break;
      for (const pid of pids) signal(pid, "SIGKILL");
    } catch (error) {
      if (over.now) break;
      if (!problem) say(`the processes could not be listed: ${error.message}`);
      problem = error;
    }
    await sleep(100);
  }
  return answered;
}

/**
 * Kills every process of the run, a frozen one too, within `KILL_BOUND` and
 * returns those that are left. libproc and the listings start at once, so
 * neither waits for the other to fail. A process that cannot be told for sure
 * is returned as unknown, never as ended.
 */
async function killAll() {
  const deadline = Date.now() + KILL_BOUND;
  const over = { now: false };
  const listing = killListed(deadline, over);
  try {
    let answer;
    try {
      // It stops earlier than its bound, so that it can still tell the rest.
      answer = await checked(KILL_BOUND, deadline - 500);
      const ended = answer.ended.map(
        ({ pid, path }) => `${pid} (${basename(path)})`,
      );
      say(`ended without ps and pgrep: ${ended.join(", ") || "none"}`);
      if (!answer.living.length && !answer.unknown.length) return [];
    } catch (error) {
      say(`libproc gave no answer: ${error.message}`);
    }
    const answered = await listing;
    const unknown = answer ? answer.unknown : [...ours.values()];
    const rest = [
      ...(answer?.living ?? []).map(({ pid }) => pid).filter(alive),
      ...unknown.filter(alive).map((pid) => `${pid} (unknown)`),
    ];
    return rest.length || answer || answered ? rest : ["unknown"];
  } finally {
    // A tool that still runs has the bundle's path among its arguments.
    over.now = true;
    for (const child of tools) child.kill("SIGKILL");
  }
}

const late = new Error("no answer came in time");

/** What `probe` answers before `deadline`; a later answer does not count. */
async function inTime(probe, deadline) {
  let timer;
  try {
    const value = await Promise.race([
      probe(),
      new Promise((_, reject) => {
        timer = setTimeout(
          () => reject(late),
          Math.max(0, deadline - Date.now()),
        );
      }),
    ]);
    if (Date.now() >= deadline) throw late;
    return value;
  } finally {
    clearTimeout(timer);
  }
}

async function until(what, bound, probe) {
  const limit = within(bound);
  const deadline = Date.now() + limit;
  const outer = waitBy;
  // The tools and requests of the probe get no more than this wait has left.
  waitBy = Math.min(outer, deadline);
  let last;
  try {
    while (Date.now() < deadline) {
      try {
        const value = await inTime(probe, deadline);
        if (value) return value;
      } catch (error) {
        if (error !== late || !last) last = error;
      }
      await sleep(250);
    }
  } finally {
    waitBy = outer;
  }
  const cause = last instanceof Error ? `: ${last.message}` : "";
  throw new Error(`${what} within ${Math.round(limit / 1000)} s${cause}`);
}

/** What a script of the system's JavaScript for Automation answers. */
async function automation(script) {
  return JSON.parse(
    await run("/usr/bin/osascript", ["-l", "JavaScript", "-e", script]),
  );
}

/** The app's normal windows on the screen, the largest first. */
async function windowsOf(pid) {
  const script = `
    ObjC.import("CoreGraphics");
    const list = ObjC.deepUnwrap(ObjC.castRefToObject(
      $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)));
    JSON.stringify(list
      .filter((each) => each.kCGWindowOwnerPID === ${pid} && each.kCGWindowLayer === 0)
      .map((each) => ({
        id: each.kCGWindowNumber,
        x: each.kCGWindowBounds.X,
        y: each.kCGWindowBounds.Y,
        width: each.kCGWindowBounds.Width,
        height: each.kCGWindowBounds.Height,
      })));`;
  return (await automation(script))
    .filter(({ width, height }) => width >= 360 && height >= 320)
    .sort((a, b) => b.width * b.height - a.width * a.height);
}

/** The lines of text that the system recognizes in a picture. */
async function textIn(picture) {
  return (await linesIn(picture)).map(({ text }) => text);
}

/** The same lines with their places, as shares of the picture. */
function linesIn(picture) {
  return automation(`
    ObjC.import("Vision");
    const handler = $.VNImageRequestHandler.alloc.initWithURLOptions(
      $.NSURL.fileURLWithPath(${JSON.stringify(picture)}), $());
    const request = $.VNRecognizeTextRequest.alloc.init;
    request.recognitionLevel = 0;
    request.usesLanguageCorrection = false;
    if (!handler.performRequestsError($([request]), Ref()))
      throw new Error("the picture could not be read");
    const lines = [];
    for (let i = 0; i < request.results.count; i++)
    {
      const found = request.results.objectAtIndex(i);
      const { origin, size } = found.boundingBox;
      lines.push({
        text: ObjC.unwrap(found.topCandidates(1).objectAtIndex(0).string),
        x: origin.x,
        y: origin.y,
        width: size.width,
        height: size.height,
      });
    }
    JSON.stringify(lines);`);
}

async function systemEvents(...lines) {
  await run("/usr/bin/osascript", [
    "-e",
    ['tell application "System Events"', ...lines, "end tell"].join("\n"),
  ]);
}

/** Types into the app only: the keys go to whichever window is in front. */
async function type(pid, ...lines) {
  await systemEvents(
    `set adehq to first process whose unix id is ${pid}`,
    "set frontmost of adehq to true",
    "delay 0.3",
    'if not (frontmost of adehq) then error "the app is not in front"',
    ...lines,
  );
}

/** Presses the window's red button. */
function pressClose(pid) {
  return type(
    pid,
    'perform action "AXPress" of (first button of window 1 of adehq whose subrole is "AXCloseButton")',
  );
}

/** Presses ⌘Q, more than once at once when asked to. */
function pressQuit(pid, times = 1) {
  return type(
    pid,
    ...Array.from({ length: times }, () => 'keystroke "q" using command down'),
  );
}

/** Chooses «Quit» in the menu of the app's icon in the Dock. */
function quitFromDock() {
  return systemEvents(
    'tell process "Dock"',
    'tell (first UI element of list 1 whose name is "ADE")',
    'perform action "AXShowMenu"',
    "set waited to 0",
    "repeat",
    "try",
    'if exists menu item "Quit" of menu 1 then exit repeat',
    "end try",
    `if waited * 100 > ${MENU_BOUND} then error "the menu of the Dock icon has no Quit item"`,
    "delay 0.1",
    "set waited to waited + 1",
    "end repeat",
    'click menu item "Quit" of menu 1',
    "end tell",
    "end tell",
  );
}

/** Chooses an item of a menu in the menu bar while the app is in front. */
function chooseFromMenuBar(pid, menu, item) {
  return type(
    pid,
    `click menu item "${item}" of menu "${menu}" of menu bar item "${menu}" of menu bar 1 of adehq`,
  );
}

/** Keeps a picture of the app's window in the output directory. */
async function keepPicture(pid, name) {
  const [window] = await windowsOf(pid);
  if (!window) throw new Error("the app has no window");
  const picture = join(output, name);
  await run("/usr/sbin/screencapture", ["-x", "-o", `-l${window.id}`, picture]);
  return picture;
}

/** Clicks the app's icon in the Dock. */
function clickDock() {
  return systemEvents(
    'tell process "Dock" to perform action "AXPress" of (first UI element of list 1 whose name is "ADE")',
  );
}

/** Where a line of text is in the window of the app, on the screen. */
async function findText(pid, text) {
  const [window] = await windowsOf(pid);
  if (!window) throw new Error("the app has no window");
  const picture = join(work, "question.png");
  await run("/usr/sbin/screencapture", ["-x", "-o", `-l${window.id}`, picture]);
  const box = (await linesIn(picture)).find((line) => line.text.includes(text));
  // The box is a share of the picture, counted from the bottom left.
  return (
    box && {
      x: window.x + (box.x + box.width / 2) * window.width,
      y: window.y + (1 - box.y - box.height / 2) * window.height,
    }
  );
}

/** Clicks the button with this text in the window, as the mouse does. */
async function clickText(pid, text) {
  const { x, y } = await until(
    `the window does not show "${text}"`,
    READING_BOUND,
    () => findText(pid, text),
  );
  await automation(`
    ObjC.import("CoreGraphics");
    for (const type of [$.kCGEventMouseMoved, $.kCGEventLeftMouseDown, $.kCGEventLeftMouseUp]) {
      $.CGEventPost($.kCGHIDEventTap, $.CGEventCreateMouseEvent(
        $(), type, { x: ${x}, y: ${y} }, $.kCGMouseButtonLeft));
      delay(0.1);
    }
    "true";`);
}

/** Puts Finder in front of the app, whose window stays where it is. */
async function finderInFront() {
  await until("Finder did not come to the front", CLOSE_BOUND, async () => {
    await systemEvents('set frontmost of process "Finder" to true');
    const front = await automation(
      `JSON.stringify(Application("System Events").applicationProcesses
        .whose({ frontmost: true })[0].bundleIdentifier());`,
    );
    return front === "com.apple.finder";
  });
}

/**
 * Clicks a place in the app's window once, with the mouse, while Finder is in
 * front; with `switching`, SWITCHER_TIME after ⌘Tab brought the app to the front.
 * One script sees what is in front and clicks, so nothing comes in between.
 * Answers for the log how long after the keys the click came.
 */
async function clickOnce(pid, { x, y }, switching) {
  const script = `
    ObjC.import("CoreGraphics");
    const front = () => Application("System Events")
      .applicationProcesses.whose({ frontmost: true })[0];
    const post = (event, flags) => {
      $.CGEventSetFlags(event, flags);
      $.CGEventPost($.kCGHIDEventTap, event);
    };
    const mouse = (type) => post($.CGEventCreateMouseEvent(
      $(), type, { x: ${x}, y: ${y} }, $.kCGMouseButtonLeft), 0);
    const key = (code, down, flags) =>
      post($.CGEventCreateKeyboardEvent($(), code, down), flags);
    mouse($.kCGEventMouseMoved);
    delay(0.1);

    // The windows on the screen come from the front to the back.
    const top = ObjC.deepUnwrap(ObjC.castRefToObject(
      $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)))
      .filter((each) => each.kCGWindowLayer === 0)
      .find(({ kCGWindowBounds: { X, Y, Width, Height } }) =>
        ${x} >= X && ${x} < X + Width && ${y} >= Y && ${y} < Y + Height);
    if (!top || top.kCGWindowOwnerPID !== ${pid})
      throw new Error("the app's window is not on top at the place of the click");
    const before = front().bundleIdentifier();
    if (before !== "com.apple.finder")
      throw new Error("not Finder but " + before + " is in front");

    let released = null;
    if (${switching}) {
      // kCGEventFlagMaskCommand, and the codes of the keys ⌘ and Tab.
      const [command, commandKey, tabKey] = [0x100000, 55, 48];
      key(commandKey, true, command);
      delay(0.1);
      key(tabKey, true, command);
      delay(0.1);
      key(tabKey, false, command);
      delay(0.1);
      key(commandKey, false, 0);
      released = Date.now();
      const arrived = () => {
        try {
          return front().unixId() === ${pid};
        } catch {
          return false; // Nothing is in front for a moment.
        }
      };
      while (!arrived())
        if (Date.now() - released > ${SWITCH_BOUND})
          throw new Error("⌘Tab did not bring the app to the front");
      delay(${SWITCHER_TIME / 1000});
    }
    const waited = released === null ? null : Date.now() - released;
    mouse($.kCGEventLeftMouseDown);
    delay(0.1);
    mouse($.kCGEventLeftMouseUp);
    delay(0.1);
    JSON.stringify({ before, waited });`;
  try {
    return await automation(script);
  } catch (error) {
    // The message of a failed tool repeats the whole script before the cause.
    const cause = error.message.trim().split("\n").at(-1);
    throw new Error(cause, { cause: error });
  }
}

/** Posts mouse events on the app's window, which must be on top there. */
async function useMouse(pid, events) {
  const script = `
    ObjC.import("CoreGraphics");
    const events = ${JSON.stringify(events)};
    const [{ x, y }] = events;
    const send = ({ type, x, y, clicks }) => {
      const event = $.CGEventCreateMouseEvent(
        $(), $[type], { x, y }, $.kCGMouseButtonLeft);
      // kCGMouseEventClickState: 2 in the second click of a double-click.
      if (clicks) $.CGEventSetIntegerValueField(event, 1, clicks);
      $.CGEventPost($.kCGHIDEventTap, event);
    };
    send({ type: "kCGEventMouseMoved", x, y });
    delay(0.1);

    // The windows on the screen come from the front to the back.
    const top = ObjC.deepUnwrap(ObjC.castRefToObject(
      $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)))
      .filter((each) => each.kCGWindowLayer === 0)
      .find(({ kCGWindowBounds: { X, Y, Width, Height } }) =>
        x >= X && x < X + Width && y >= Y && y < Y + Height);
    if (!top || top.kCGWindowOwnerPID !== ${pid})
      throw new Error("the app's window is not on top at the place of the mouse");
    // The pace of a hand: the page hears of each event before the next.
    for (const event of events) {
      send(event);
      delay(0.03);
    }
    "true";`;
  try {
    await automation(script);
  } catch (error) {
    // The message of a failed tool repeats the whole script before the cause.
    const cause = error.message.trim().split("\n").at(-1);
    throw new Error(cause, { cause: error });
  }
}

/** A window's size and place, to compare and for the log. */
function boundsOf({ x, y, width, height }) {
  return `${width} by ${height} at ${x}, ${y}`;
}

/** The app's window once it is `right` and two readings of it agree. */
function settled(pid, what, right) {
  let last;
  return until(what, MOVE_BOUND, async () => {
    const [window] = await windowsOf(pid);
    if (!window) throw new Error("the app has no window");
    const rests = last === boundsOf(window);
    last = boundsOf(window);
    if (!right(window)) throw new Error(`it is ${last}`);
    return rests && window;
  });
}

/**
 * Gives the window a size and a place, as another program may. macOS may `cut`
 * the height of one that fills the screen by a pixel or so.
 */
async function placeWindow(pid, wanted, cut = 0) {
  const { x, y, width, height } = wanted;
  await type(
    pid,
    `set position of window 1 of adehq to {${x}, ${y}}`,
    `set size of window 1 of adehq to {${width}, ${height}}`,
  );
  return settled(
    pid,
    `the window did not become ${boundsOf(wanted)}`,
    (window) =>
      boundsOf({ ...window, height }) === boundsOf(wanted) &&
      window.height <= height &&
      window.height >= height - cut,
  );
}

/** Enters full screen or leaves it, by the item of the View menu. */
function toggleFullScreen(pid) {
  return type(
    pid,
    'click (first menu item of menu "View" of menu bar item "View" of menu bar 1 of adehq whose name contains "Full Screen")',
  );
}

/**
 * The first and the last row of each traffic light in a picture of a window
 * this wide, in the window's points. Only the lights have such strong colours
 * there; `null` stands for a light that is not there or is grey.
 */
function lightsIn(picture, width) {
  return automation(`
    ObjC.import("AppKit");
    const picture = $.NSBitmapImageRep.imageRepWithContentsOfFile(
      ${JSON.stringify(picture)});
    const scale = picture.pixelsWide / ${width};
    const coloured = (x, y) => {
      const colour = picture.colorAtXY(Math.round(x * scale), Math.round(y * scale));
      const parts = [colour.redComponent, colour.greenComponent, colour.blueComponent];
      return Math.max(...parts) - Math.min(...parts) > 0.35;
    };
    // The middles of the red, the yellow and the green one.
    JSON.stringify([27, 47, 67].map((x) => {
      const rows = Array.from({ length: 56 }, (_, y) => y).filter((y) => coloured(x, y));
      return rows.length ? { top: rows[0], bottom: rows.at(-1) + 1 } : null;
    }));`);
}

/** The traffic lights and the middles of the bar's parts in a new picture. */
async function barIn(pid, name) {
  const [window] = await windowsOf(pid);
  const picture = await keepPicture(pid, name);
  const lines = await linesIn(picture);
  if (lines.some(({ text }) => text.includes("Command palette")))
    throw new Error("the command palette is open");
  const parts = ["adehq", "Search and commands"].map((text) => {
    const line = lines.find((each) => each.text.includes(text));
    return line
      ? {
          x: Math.round((line.x + line.width / 2) * window.width),
          y: Math.round((1 - line.y - line.height / 2) * window.height),
        }
      : null;
  });
  return { lights: await lightsIn(picture, window.width), parts };
}

/** The bar once it is whole, with its parts where they were in `earlier`. */
function wholeBar(pid, name, earlier) {
  const near = (a, b) => Math.abs(a - b) <= 2;
  return until("the bar is not as it should be", CLOSE_BOUND, async () => {
    const bar = await barIn(pid, name);
    const right =
      bar.lights.every(
        (light) =>
          light &&
          Math.abs(light.top - LIGHTS.top) <= 1 &&
          Math.abs(light.bottom - LIGHTS.bottom) <= 1,
      ) &&
      bar.parts.every((part, i) => {
        const was = earlier ? earlier.parts[i] : part;
        return part && near(part.x, was.x) && near(part.y, was.y);
      });
    if (!right) throw new Error(JSON.stringify(bar));
    return bar;
  });
}

/** An operation id: a UUIDv7 (core-ipc 2.8). */
function operationId() {
  const bytes = randomBytes(16);
  bytes.writeUIntBE(Date.now(), 0, 6);
  bytes[6] = (bytes[6] & 0x0f) | 0x70;
  bytes[8] = (bytes[8] & 0x3f) | 0x80;
  const hex = bytes.toString("hex");
  return hex.replace(/^(.{8})(.{4})(.{4})(.{4})/, "$1-$2-$3-$4-");
}

/** One owner connection to the core's local endpoint (core-ipc 2.2 to 2.5). */
class Core {
  #socket;
  #buffer = Buffer.alloc(0);
  #waiting = new Map();
  #next = 1;
  #closed;
  #welcomed;

  constructor(socket) {
    this.#socket = socket;
    this.welcome = new Promise((resolve, reject) => {
      this.#welcomed = { resolve, reject };
    });
    socket.on("data", (chunk) => this.#read(chunk));
    socket.on("error", (error) => this.#end(error));
    socket.on("close", () => this.#end(new Error("the core closed")));
  }

  static async connect() {
    const bound = within(WELCOME_BOUND);
    const socket = createConnection(socketPath);
    const core = new Core(socket);
    // A core that takes the connection and stays silent counts as no answer.
    const timer = setTimeout(
      () =>
        socket.destroy(
          new Error(`no welcome within ${Math.round(bound / 1000)} s`),
        ),
      bound,
    );
    core.#send({
      t: "hello",
      protocol: { versions: [1] },
      client: { name: "ade-packaged-check", version: "0.1.0" },
      features: ["window_close"],
      auth: { scheme: "peer" },
    });
    try {
      return { core, welcome: await core.welcome };
    } finally {
      clearTimeout(timer);
    }
  }

  async request(op, args, operation = false) {
    if (this.#closed) throw this.#closed;
    const id = this.#next++;
    const bound = within(15_000);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.#waiting.delete(id);
        reject(new Error(`${op} did not answer`));
      }, bound);
      this.#waiting.set(id, { op, resolve, reject, timer });
      this.#send({
        t: "req",
        id,
        op,
        ...(operation ? { op_id: operationId() } : {}),
        args,
      });
    });
  }

  close() {
    this.#socket.destroy();
  }

  #send(message) {
    const payload = Buffer.from(JSON.stringify(message));
    const head = Buffer.alloc(5);
    head.writeUInt32BE(payload.length + 1, 0);
    this.#socket.write(Buffer.concat([head, payload]));
  }

  #read(chunk) {
    this.#buffer = Buffer.concat([this.#buffer, chunk]);
    while (this.#buffer.length >= 5) {
      const length = this.#buffer.readUInt32BE(0);
      if (this.#buffer.length < 4 + length) return;
      const payload = this.#buffer.subarray(5, 4 + length);
      if (this.#buffer[4] === 0) this.#message(JSON.parse(payload.toString()));
      this.#buffer = this.#buffer.subarray(4 + length);
    }
  }

  #message(message) {
    if (message.t === "welcome") this.#welcomed.resolve(message);
    if (message.t === "bye") this.#end(new Error(`bye ${message.code}`));
    if (message.t !== "res") return;
    const waiting = this.#waiting.get(message.id);
    if (!waiting) return;
    this.#waiting.delete(message.id);
    clearTimeout(waiting.timer);
    if (message.ok) waiting.resolve(message.result);
    else
      waiting.reject(
        new Error(`${waiting.op} answered ${message.error?.code}`),
      );
  }

  #end(error) {
    this.#closed ??= error;
    this.#welcomed.reject(this.#closed);
    for (const { reject, timer } of this.#waiting.values()) {
      clearTimeout(timer);
      reject(this.#closed);
    }
    this.#waiting.clear();
  }
}

async function step(name, action) {
  const started = Date.now();
  try {
    const value = await action();
    say(`pass ${name} (${Date.now() - started} ms)`);
    return value;
  } catch (error) {
    throw new Error(`${name}: ${error.message}`, { cause: error });
  }
}

async function stop(program, bound) {
  for (const pid of await processes(program)) signal(pid, "SIGTERM");
  await until(
    `${program} did not stop`,
    bound,
    async () => !(await processes(program)).length,
  );
}

for (const path of [support, logs, repository])
  if (existsSync(path)) {
    console.error("ADE already has data on this machine; nothing was started");
    process.exit(1);
  }

mkdirSync(output, { recursive: true });
say(`check ${archive}, deliberate break: ${broken}`);
const work = realpathSync(mkdtempSync(join(tmpdir(), "ade-packaged-")));
await run("/usr/bin/ditto", ["-x", "-k", archive, work]);
const app = join(work, "ADE.app");
const programs = join(app, "Contents/MacOS/");
function plist(key) {
  return run("/usr/libexec/PlistBuddy", [
    "-c",
    `Print :${key}`,
    join(app, "Contents/Info.plist"),
  ]).then((value) => value.trim());
}
const windowProgram = join(programs, await plist("CFBundleExecutable"));

/** `<version>-<release>+<commit>` (`crates/ade-platform/src/build_id.rs`). */
const { version } = JSON.parse(
  readFileSync(new URL("../app/src-tauri/tauri.conf.json", import.meta.url)),
);
const build = `${version}-${release}+${commit.slice(0, 12)}`;

if (broken === "core") rmSync(join(programs, "ade-core"));

function keepLogs() {
  try {
    if (existsSync(logs))
      cpSync(logs, join(output, "logs"), { recursive: true });
  } catch (error) {
    say(`the core's logs could not be copied: ${error.message}`);
  }
}

// A cancelled or timed-out step gets a few seconds: end the processes at once
// and keep the logs whatever comes of that.
for (const name of ["SIGINT", "SIGTERM"])
  process.on(name, async () => {
    if (interrupted) return;
    interrupted = true;
    const started = Date.now();
    try {
      say(`FAIL interrupted by ${name}`);
      for (const child of tools) child.kill("SIGKILL");
      say(`processes left: ${(await killAll()).join(", ") || 0}`);
    } finally {
      keepLogs();
      say(`ended ${Date.now() - started} ms after ${name}`);
      process.exit(1);
    }
  });

/** The interrupt's handler ends the run, so nothing else may go on. */
async function unlessInterrupted() {
  if (interrupted) await new Promise(() => undefined);
}

/** Starts the app, or brings the one that runs to the front. */
async function open(...options) {
  const appLog = join(output, "app.log");
  await run("/usr/bin/open", [
    "--stdout",
    appLog,
    "--stderr",
    appLog,
    ...options,
    app,
  ]);
}

/** Waits for a window of the app that stays. */
async function openWindow() {
  const shown = async () => {
    const [pid] = await processes(windowProgram);
    const [found] = pid ? await windowsOf(pid) : [];
    return found && { pid, windowId: found.id };
  };
  const first = await until(
    "no window of the app is on the screen",
    WINDOW_BOUND,
    shown,
  );
  await sleep(WINDOW_STAYS);
  const still = await shown();
  if (still?.pid !== first.pid) throw new Error("the window did not stay");
  return still;
}

const coreProgram = join(programs, "ade-core");

/** Connects to a core that is ready, and lets the window's page do the same. */
async function readyCore() {
  const { core } = await until("the core does not answer", CORE_BOUND, () =>
    Core.connect(),
  );
  await until("the core is not ready", CORE_BOUND, async () => {
    const status = await core.request("core.status", {});
    return status.core.state === "ready";
  });
  await sleep(PAGE_READY);
  return core;
}

/** The window is gone, and the app is still there a while later. */
async function closedIntoDock(pid) {
  await until(
    "the window did not close",
    STOP_BOUND,
    async () => !(await windowsOf(pid)).length,
  );
  await sleep(WINDOW_STAYS);
  if (!(await processes(windowProgram)).includes(pid))
    throw new Error("the app ended with its window");
}

/** A click on the Dock icon opens a window of the same app. */
async function reopen(pid) {
  await clickDock();
  const opened = await openWindow();
  if (opened.pid !== pid) throw new Error("the Dock started another app");
}

async function ended(program, bound) {
  await until(
    `${basename(program)} did not end`,
    bound,
    async () => !(await processes(program)).length,
  );
}

/** The core and its terminal are the ones from before. */
async function stillRuns(core, terminal) {
  const { terminals } = await core.request("terminal.list", {
    project_id: terminal.project_id,
  });
  const now = terminals.find(({ id }) => id === terminal.id);
  if (now?.state !== "running" || now.generation !== terminal.generation)
    throw new Error("the terminal did not go on");
}

const shot = join(output, "window.png");
let core;
let failure;
try {
  await step("build", async () => {
    const packaged = await plist("CFBundleShortVersionString");
    if (packaged !== version)
      throw new Error(`the app's version is ${packaged}, not ${version}`);
    const own = (await run(windowProgram, ["--version"])).trim();
    if (own !== `ade-desktop ${build}`)
      throw new Error(`the app is "${own}", not of build ${build}`);
    say(`the app is of build ${build}`);
  });

  const { pid, windowId } = await step("window", async () => {
    await open(...(broken === "window" ? ["--env", "ADE_SMOKE_TEST=1"] : []));
    return openWindow();
  });

  core = await step("core", async () => {
    if (broken === "welcome") {
      const program = join(programs, "ade-core");
      await until("the core did not start", CORE_BOUND, () =>
        existsSync(socketPath),
      );
      for (const pid of await processes(program)) signal(pid, "SIGSTOP");
    }
    const opened = await until("the core does not answer", CORE_BOUND, () =>
      Core.connect(),
    );
    const running = opened.welcome.core.build;
    if (running !== build)
      throw new Error(`the core is of build ${running}, not ${build}`);
    say(`the core is of build ${running}`);
    await until("the core is not ready", CORE_BOUND, async () => {
      const status = await opened.core.request("core.status", {});
      return status.core.state === "ready";
    });
    return opened.core;
  });

  const terminal = await step("terminal", async () => {
    mkdirSync(repository, { recursive: true });
    const git = ["-C", repository, "-c", "user.name=ade"];
    await run("git", [...git, "init", "--quiet", "--initial-branch=main"]);
    await run("git", [
      ...git,
      "-c",
      "user.email=ade@example.com",
      "commit",
      "--quiet",
      "--allow-empty",
      "--message=start",
    ]);
    const { project } = await core.request(
      "project.register",
      { path: repository },
      true,
    );
    // The window learns of the project from an event and then lists it.
    await sleep(2_000);
    await type(
      pid,
      'keystroke "k" using command down',
      "delay 1",
      `keystroke "${PROJECT}"`,
      "delay 1",
      "key code 36",
      "delay 2",
      'keystroke "t" using command down',
    );
    const opened = () =>
      core
        .request("terminal.list", { project_id: project.id })
        .then(({ terminals }) =>
          // `attached` counts the views, so the window shows this terminal.
          terminals.find(
            (each) => each.state === "running" && each.attached > 0,
          ),
        );
    const terminal = await until(
      "the window opened no terminal",
      TERMINAL_BOUND,
      opened,
    );
    // Remembers the shell while the core, its parent, lives.
    const { pid: shell } = terminal.process;
    await listed(within(LISTING_BOUND));
    await until(
      "the shell printed no prompt",
      TERMINAL_BOUND,
      async () => (await opened())?.seq_head > 0,
    );
    // Now the shell runs its own program, so this is what it is known by.
    identities = (await checked(within(15_000))).living;
    if (!identities.some((each) => each.pid === shell))
      throw new Error("the terminal's shell is not a process of this run");
    await sleep(1_000);
    if (broken === "terminal") signal(shell, "SIGSTOP");
    // The typed line holds no "packaged-42", so only the shell can print it.
    const command = "echo packaged-$((40 + 2))";
    await type(
      pid,
      `keystroke "${command}${broken === "blank" ? "; clear" : ""}"`,
      "key code 36",
    );
    // What the core sent proves nothing about the window, so the result is
    // read from the picture of the window, on a line of its own.
    let read = [];
    try {
      await until(
        "the window does not show the command's result",
        READING_BOUND,
        async () => {
          await sleep(500);
          await run("/usr/sbin/screencapture", [
            "-x",
            "-o",
            `-l${windowId}`,
            shot,
          ]);
          read = await textIn(shot);
          if (broken === "late") await sleep(READING_BOUND);
          return read.some((line) => line.trim() === "packaged-42");
        },
      );
    } finally {
      say(`text in the window: ${JSON.stringify(read)}`);
    }
    return { ...terminal, project_id: project.id };
  });

  if (["hang", "ps", "slow"].includes(broken)) {
    if (broken === "ps") ps = "/nonexistent/ps";
    if (broken === "slow") {
      const slowly = (program) => {
        const path = join(work, `slow-${basename(program)}`);
        const script = `#!/bin/sh\nsleep ${KILL_BOUND / 1000 + 1}\nexec ${program} "$@"\n`;
        writeFileSync(path, script, { mode: 0o755 });
        return path;
      };
      ps = slowly(ps);
      pgrep = slowly(pgrep);
    }
    say("hanging until the job interrupts the check");
    for (;;) await sleep(1_000);
  }

  await step("shot", () => {
    if (broken === "shot") {
      const whole = readFileSync(shot);
      writeFileSync(shot, whole.subarray(0, whole.length / 2));
    }
    const { width, height } = readPng(readFileSync(shot));
    if (width < 360 || height < 320)
      throw new Error(`window.png is only ${width} by ${height} pixels`);
    say(`window.png is ${width} by ${height} pixels`);
  });

  // The items of the menu bar run the page's own actions, with the window
  // open and from the Dock (platform.md 8).
  await step("app menu", async () => {
    await core.request("core.set_close_behavior", { behavior: "keep" });
    const attached = async () =>
      (
        await core.request("terminal.list", {
          project_id: terminal.project_id,
        })
      ).terminals.find(
        (each) =>
          each.id !== terminal.id &&
          each.state === "running" &&
          each.attached > 0,
      );
    await chooseFromMenuBar(pid, "File", "New Terminal");
    await until("«New Terminal» opened no terminal", TERMINAL_BOUND, attached);
    await sleep(PAGE_READY);
    await keepPicture(pid, "menu-window.png");
    await pressClose(pid);
    await closedIntoDock(pid);
    await chooseFromMenuBar(pid, "View", "Command Palette…");
    const opened = await openWindow();
    if (opened.pid !== pid) throw new Error("the menu started another app");
    let read = [];
    try {
      await until(
        "the window opened from the menu shows no command palette",
        READING_BOUND,
        async () => {
          await sleep(500);
          read = await textIn(await keepPicture(pid, "menu-dock.png"));
          return read.some((line) => line.includes("Command palette"));
        },
      );
    } finally {
      say(`text in the window: ${JSON.stringify(read)}`);
    }
    await type(pid, "key code 53");
    await stillRuns(core, terminal);
  });

  // PROBE ADE-199, not for main: which bounds a window has after full screen,
  // after each way that gave it the ones before. A wrong one stops nothing.
  await step("bounds", async () => {
    const main = process.env.ADE_PROBE_FRAME === "main";
    // The system's title bar on main, the empty space of the bar here.
    const grip = ({ x, y, width }) =>
      main
        ? { x: x + width - 120, y: y + 14 }
        : { x: x + width - 73, y: y + 28 };
    const drag = (from, way) =>
      useMouse(pid, [
        { type: "kCGEventLeftMouseDown", clicks: 1, ...from },
        ...Array.from({ length: 24 }, (_, i) => ({
          type: "kCGEventLeftMouseDragged",
          x: from.x + way.x * ((i + 1) / 24) ** 2,
          y: from.y + way.y * ((i + 1) / 24) ** 2,
        })),
        {
          type: "kCGEventLeftMouseUp",
          clicks: 1,
          x: from.x + way.x,
          y: from.y + way.y,
        },
      ]);
    const doubleClick = (on) =>
      useMouse(
        pid,
        [1, 2].flatMap((clicks) => [
          { type: "kCGEventLeftMouseDown", clicks, ...grip(on) },
          { type: "kCGEventLeftMouseUp", clicks, ...grip(on) },
        ]),
      );
    const zoomAndBack = async () => {
      const before = await placeWindow(pid, {
        x: 80,
        y: 60,
        width: 640,
        height: 480,
      });
      await doubleClick(before);
      const zoomed = await settled(
        pid,
        "a double-click did not zoom the window",
        ({ width, height }) => width > 640 && height > 480,
      );
      await doubleClick(zoomed);
      return settled(
        pid,
        "a second double-click did not bring the window back",
        (now) => boundsOf(now) === boundsOf(before),
      );
    };
    const free = { x: 12, y: 40, width: 1000, height: 600 };
    const ways = {
      "no zoom before, set by a program": () => placeWindow(pid, free),
      "zoom and back, nothing else": zoomAndBack,
      "zoom and back, set by a program": async () => {
        await zoomAndBack();
        return placeWindow(pid, free);
      },
      "zoom and back, edge drawn by the mouse": async () => {
        const { x, y, width } = await zoomAndBack();
        await drag({ x: x + width - 1, y: y + 300 }, { x: 200, y: 0 });
        return settled(
          pid,
          "the mouse did not draw the edge",
          (now) => now.width > width + 100,
        );
      },
      "zoom and back, moved by the mouse": async () => {
        const back = await zoomAndBack();
        await drag(grip(back), { x: 160, y: 110 });
        return settled(
          pid,
          "the mouse did not move the window",
          (now) => now.x > back.x + 100,
        );
      },
    };
    const { screen } = await automation(`
      ObjC.import("CoreGraphics");
      const { size } = $.CGDisplayBounds($.CGMainDisplayID());
      JSON.stringify({ screen: { x: 0, y: 0,
        width: Number(size.width), height: Number(size.height) } });`);
    const covers = (now) => boundsOf(now) === boundsOf(screen);
    /** Every bounds the window has for a while, with the time of each. */
    const track = () =>
      automation(`
        ObjC.import("CoreGraphics");
        const seen = [];
        const until = Date.now() + 4000;
        while (Date.now() < until) {
          const [now] = ObjC.deepUnwrap(ObjC.castRefToObject(
            $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)))
            .filter((each) => each.kCGWindowOwnerPID === ${pid} && each.kCGWindowLayer === 0)
            .map((each) => each.kCGWindowBounds)
            .filter(({ Width, Height }) => Width >= 360 && Height >= 320)
            .sort((a, b) => b.Width * b.Height - a.Width * a.Height)
            .map(({ X, Y, Width, Height }) => Width + " by " + Height + " at " + X + ", " + Y);
          if (now !== seen.at(-1)?.now) seen.push({ at: Date.now(), now });
          delay(0.03);
        }
        JSON.stringify(seen);`);
    const pageLog = join(logs, "desktop.log");
    const zoomedSince = (time) =>
      (existsSync(pageLog) ? readFileSync(pageLog, "utf8") : "")
        .split("\n")
        .map((line) => / probe (\S+) (\S+) (\d+)$/.exec(line))
        .filter((match) => match && Number(match[3]) >= time)
        .map(([, zoomed, size, at]) => `${at - time} ms ${zoomed} ${size}`)
        .join(", ");

    await type(pid);
    const results = [];
    for (const [name, make] of Object.entries(ways)) {
      let result;
      try {
        const before = await make();
        const entered = Date.now();
        await toggleFullScreen(pid);
        await settled(pid, "full screen does not cover the screen", covers);
        const left = Date.now();
        await toggleFullScreen(pid);
        const seen = await track();
        const after = await settled(
          pid,
          "the window stays in full screen",
          (now) => !covers(now),
        );
        const kept = boundsOf(after) === boundsOf(before);
        result = `${kept ? "KEPT" : "LOST"}, before ${boundsOf(before)}, after ${boundsOf(after)}`;
        say(
          `  on the way out: ${seen.map(({ at, now }) => `${at - left} ms ${now}`).join("; ")}`,
        );
        say(`  the page, from the way in: ${zoomedSince(entered)}`);
        say(`  the way out began ${left - entered} ms after the way in`);
      } catch (error) {
        result = `not measured, ${error.message}`;
        const [now] = await windowsOf(pid);
        if (now && covers(now)) {
          await toggleFullScreen(pid);
          await settled(pid, "no way out", (each) => !covers(each));
        }
      }
      results.push(`${name}: ${result}`);
      say(`probe ${results.at(-1)}`);
    }
    say(`probe summary, ${main ? "main" : "ours"}:\n${results.join("\n")}`);
  });

  if (!process.env.ADE_PROBE_FRAME) {
    // The page's bar is the header of the window, and the first press on the
    // window while another app is in front acts as any other (platform.md 8).
    await step("first click", async () => {
      // The palette's own title: the bar always has the words of the field.
      const title = "Command palette";
      const unopened = [];
      for (const way of ["finder", "switch"]) {
        const switching = way === "switch";
        await finderInFront();
        const field = await until(
          "the window does not show the search field with the palette closed",
          READING_BOUND,
          async () => {
            const before = await keepPicture(pid, `click-${way}-before.png`);
            const shown = await textIn(before);
            if (shown.some((line) => line.includes(title))) return undefined;
            return findText(pid, "Search and commands");
          },
        );
        const { before, waited } = await clickOnce(pid, field, switching);
        say(
          `one click at ${Math.round(field.x)}, ${Math.round(field.y)} with ${before} in front` +
            (switching ? ` before ⌘Tab, ${waited} ms after its keys` : ""),
        );
        let read = [];
        try {
          await until(
            `one click ${switching ? "after ⌘Tab" : "with Finder in front"} opened no command palette`,
            READING_BOUND,
            async () => {
              read = await textIn(await keepPicture(pid, `click-${way}.png`));
              return read.some((line) => line.includes(title));
            },
          );
        } catch (error) {
          // The other way is clicked too, so one run tells of both.
          unopened.push(error.message);
        } finally {
          say(`text in the window: ${JSON.stringify(read)}`);
        }
        await type(pid, "key code 53");
      }
      if (unopened.length) throw new Error(unopened.join("; "));
      await stillRuns(core, terminal);
    });

    // The page moves and zooms the window from the bar's empty space, and the
    // system draws the traffic lights over it (platform.md 8).
    await step("header", async () => {
      const missed = [];
      // Each part is tried, so one run tells of all.
      const tried = async (action) => {
        try {
          await action();
        } catch (error) {
          say(`missed: ${error.message}`);
          missed.push(error.message);
        }
      };
      const keepScreen = (name) =>
        run("/usr/sbin/screencapture", ["-x", join(output, name)]);
      // Empty in a narrow window, which shows no search field, and in one that
      // is wider than the field's longest: 13 px before the palette's button.
      const emptyPlace = ({ x, y, width }) => ({
        x: x + width - 73,
        y: y + 28,
      });

      const { setting, screen } = await automation(`
      ObjC.import("CoreGraphics");
      ObjC.import("Foundation");
      const { size } = $.CGDisplayBounds($.CGMainDisplayID());
      JSON.stringify({
        setting: ObjC.unwrap($.NSUserDefaults.standardUserDefaults
          .stringForKey("AppleActionOnDoubleClick")) ?? null,
        screen: { x: 0, y: 0, width: Number(size.width), height: Number(size.height) },
      });`);
      say(
        `AppleActionOnDoubleClick is ${setting ?? "not set, which means zoom"}, the screen ${boundsOf(screen)}`,
      );

      await type(pid);
      const first = await settled(pid, "the window does not rest", () => true);
      // On the runner the window fills the screen, where macOS has a say in its
      // size. This one stands free and has every part of the bar.
      const free = { x: 12, y: 40, width: 1000, height: 600 };
      await placeWindow(pid, free);
      const bar = await wholeBar(pid, "header-before.png");
      say(
        `the window was ${boundsOf(first)}; at ${boundsOf(free)} its bar is ${JSON.stringify(bar)}`,
      );
      // A smaller one has room to move and to zoom.
      let window = await placeWindow(pid, {
        x: 80,
        y: 60,
        width: 640,
        height: 480,
      });

      const way = { x: 160, y: 110 };
      await tried(async () => {
        const from = emptyPlace(window);
        // Slow at first, as a hand is, and then faster.
        const moves = Array.from({ length: 24 }, (_, i) => {
          const share = ((i + 1) / 24) ** 2;
          return {
            type: "kCGEventLeftMouseDragged",
            x: from.x + way.x * share,
            y: from.y + way.y * share,
          };
        });
        await useMouse(pid, [
          { type: "kCGEventLeftMouseDown", clicks: 1, ...from },
          ...moves,
          { ...moves.at(-1), type: "kCGEventLeftMouseUp", clicks: 1 },
        ]);
        const near = (moved, wanted) => Math.abs(moved - wanted) <= DRAG_SLACK;
        const moved = await settled(
          pid,
          "a drag of the bar did not move the window along",
          ({ x, y }) => near(x - window.x, way.x) && near(y - window.y, way.y),
        );
        say(
          `a drag by ${way.x}, ${way.y} moved the window by ${moved.x - window.x}, ${moved.y - window.y}: ${boundsOf(moved)}`,
        );
        if (moved.width !== window.width || moved.height !== window.height)
          throw new Error("a drag of the bar changed the window's size");
      });
      await keepScreen("header-drag.png");

      window = await settled(pid, "the window does not rest", () => true);
      const doubleClick = (on) =>
        useMouse(
          pid,
          [1, 2].flatMap((clicks) => [
            { type: "kCGEventLeftMouseDown", clicks, ...emptyPlace(on) },
            { type: "kCGEventLeftMouseUp", clicks, ...emptyPlace(on) },
          ]),
        );
      await tried(async () => {
        if (![null, "Maximize", "Fill"].includes(setting))
          throw new Error(
            `a zoom is not right where macOS is set to ${setting}`,
          );
        await doubleClick(window);
        const zoomed = await settled(
          pid,
          "a double-click on the bar did not zoom the window",
          ({ width, height }) => width > window.width && height > window.height,
        );
        say(`a double-click zoomed the window to ${boundsOf(zoomed)}`);
        await keepScreen("header-zoom.png");
        await doubleClick(zoomed);
        await settled(
          pid,
          "a second double-click did not bring the window back",
          (now) => boundsOf(now) === boundsOf(window),
        );
        say(`a second one brought it back to ${boundsOf(window)}`);
      });
      await keepScreen("header-zoom-back.png");

      await tried(async () => {
        await placeWindow(pid, free);
        await toggleFullScreen(pid);
        await settled(
          pid,
          "in full screen the window does not cover the screen",
          (now) => boundsOf(now) === boundsOf(screen),
        );
        // The room for the traffic lights stays empty there; that is known.
        const full = await barIn(pid, "header-full.png");
        say(`in full screen the bar is ${JSON.stringify(full)}`);
        await toggleFullScreen(pid);
        await settled(
          pid,
          "after full screen the window is not where it was",
          (now) => boundsOf(now) === boundsOf(free),
        );
        const back = await wholeBar(pid, "header-full-back.png", bar);
        say(`after full screen the bar is ${JSON.stringify(back)}`);
      });
      // For the steps that follow.
      await tried(() => placeWindow(pid, first, 4));
      if (missed.length) throw new Error(missed.join("; "));
      await stillRuns(core, terminal);
    });

    // The rest closes, reopens and quits the app under each choice of «When
    // closing the window» (core-ipc 4.10, platform.md 8).
    await step("keep", async () => {
      await core.request("core.set_close_behavior", { behavior: "keep" });
      await pressClose(pid);
      await closedIntoDock(pid);
      await stillRuns(core, terminal);
      await reopen(pid);
      await sleep(PAGE_READY);
      await pressQuit(pid);
      await ended(windowProgram, CLOSE_BOUND);
      await sleep(WINDOW_STAYS);
      await stillRuns(core, terminal);
    });

    await step("stopped", async () => {
      await core.request("core.set_close_behavior", { behavior: "stop" });
      await open();
      const { pid } = await openWindow();
      await sleep(PAGE_READY);
      await pressClose(pid);
      await closedIntoDock(pid);
      await ended(coreProgram, STOP_BOUND);
      core.close();
      await reopen(pid);
      core = await readyCore();
      await pressQuit(pid);
      await ended(windowProgram, STOP_BOUND);
      await ended(coreProgram, STOP_BOUND);
      core.close();
    });

    await step("ask", async () => {
      const [keep, stop] = ["Keep agents running", "Stop all agents"];
      await open();
      const { pid } = await openWindow();
      core = await readyCore();
      await core.request("core.set_close_behavior", { behavior: "ask" });
      await pressClose(pid);
      await clickText(pid, keep);
      await closedIntoDock(pid);
      if (!(await processes(coreProgram)).length)
        throw new Error("the core stopped although the agents were kept");
      await reopen(pid);
      await sleep(PAGE_READY);
      await pressQuit(pid);
      await until("⌘Q did not ask", READING_BOUND, () => findText(pid, keep));
      await type(pid, "key code 53");
      await until(
        "Escape did not take the question away",
        CLOSE_BOUND,
        async () => !(await findText(pid, keep)),
      );
      await sleep(WINDOW_STAYS);
      if (!(await windowsOf(pid)).length)
        throw new Error("Escape did not keep the window");
      await pressQuit(pid);
      await clickText(pid, stop);
      await ended(windowProgram, STOP_BOUND);
      await ended(coreProgram, STOP_BOUND);
    });

    const keepRunning = "Keep agents running";
    /** The core outlived the app, as «Keep agents running» wants. */
    const coreRuns = async () => {
      if (!(await processes(coreProgram)).length)
        throw new Error("the core stopped although the agents were kept");
    };

    await step("menu", async () => {
      await open();
      const { pid } = await openWindow();
      core = await readyCore();
      await core.request("core.set_close_behavior", { behavior: "ask" });
      await quitFromDock();
      await until("the Dock's «Quit» did not ask", READING_BOUND, () =>
        findText(pid, keepRunning),
      );
      await clickText(pid, keepRunning);
      await ended(windowProgram, CLOSE_BOUND);
      await coreRuns();
      await open();
      const reopened = await openWindow();
      await sleep(PAGE_READY);
      await core.request("core.set_close_behavior", { behavior: "keep" });
      await pressClose(reopened.pid);
      await closedIntoDock(reopened.pid);
      await quitFromDock();
      await ended(windowProgram, CLOSE_BOUND);
      await coreRuns();
    });

    await step("again", async () => {
      await open();
      const { pid } = await openWindow();
      await sleep(PAGE_READY);
      await core.request("core.set_close_behavior", { behavior: "ask" });
      // Before the page answers, and while its question is on the screen.
      await pressQuit(pid, 2);
      await quitFromDock();
      await until("⌘Q did not ask", READING_BOUND, () =>
        findText(pid, keepRunning),
      );
      await sleep(WINDOW_STAYS);
      if (!(await windowsOf(pid)).length)
        throw new Error("a repeated quit closed the window before the answer");
      if (!(await findText(pid, keepRunning)))
        throw new Error("a repeated quit took the question away");
      await type(pid, "key code 53");
      await until(
        "Escape did not take the question away",
        CLOSE_BOUND,
        async () => !(await findText(pid, keepRunning)),
      );
      await pressClose(pid);
      await clickText(pid, keepRunning);
      await closedIntoDock(pid);
      await coreRuns();
      await reopen(pid);
      await clickDock();
      await sleep(WINDOW_STAYS);
      const windows = (await windowsOf(pid)).length;
      if (windows !== 1)
        throw new Error(`the Dock brought back ${windows} windows`);
      await core.request("core.set_close_behavior", { behavior: "stop" });
      await sleep(PAGE_READY);
      await pressQuit(pid, 2);
      await ended(windowProgram, STOP_BOUND);
      // With «stop» chosen, the app ends only after its core.
      if ((await processes(coreProgram)).length)
        throw new Error("the app ended before its core");
      core.close();
    });
  }
} catch (error) {
  await unlessInterrupted();
  failure = error;
  say(`FAIL ${error.message}`);
  finishBy = Date.now() + 10_000;
  try {
    await run("/usr/sbin/screencapture", ["-x", join(output, "failure.png")]);
  } catch {
    console.error("Could not take a screenshot of the failure");
  }
}

core?.close();
finishBy = Date.now() + CLOSING_BOUND;
let remaining = [];
try {
  await step("stop", async () => {
    // A frozen process would hold up the ordered stop.
    for (const pid of await left(within(LISTING_BOUND))) signal(pid, "SIGCONT");
    // The window first, so that it does not start its core again.
    await stop(windowProgram, 10_000);
    await stop(programs, STOP_BOUND);
    await until(
      "a terminal's shell did not stop",
      5_000,
      async () => !(await left(within(LISTING_BOUND))).length,
    );
  });
} catch (error) {
  await unlessInterrupted();
  failure ??= error;
  say(`FAIL ${error.message}`);
  remaining = await killAll();
} finally {
  keepLogs();
}
say(`processes left: ${remaining.join(", ") || 0}`);
if (remaining.length) failure ??= new Error("processes of the run are left");
if (failure) process.exitCode = 1;
