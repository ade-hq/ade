#!/usr/bin/env node
// Starts the packaged ADE.app the way a person does and proves that it works.
//
//   node scripts/macos-launch.mjs <ADE-macos-arch.zip> <output directory>
//
// The app is the release build from the archive that CI uploads, so it has no
// test hooks. The check opens it with `open`, uses it through the keyboard and
// reads the result from the core's own endpoint, where every process of the
// same user is the owner (core-ipc 3.1). In order:
//
//   window    a window of the app is on the screen and stays there;
//   core      the core that the window started answers and is ready, and its
//             build id is the one this run packaged;
//   terminal  ⌘K opens a project and ⌘T a terminal in it, and a command typed
//             into the window prints its result;
//   shot      window.png is a whole picture of that window;
//   stop      the app and its core end, and no process of the run is left.
//
// The output directory gets launch.log, the app's own output, the core's logs
// and, after a failure, a screenshot of the display. Logs never stand in for
// window.png. The run ends its processes whatever happened before.
//
// ADE_LAUNCH_BREAK=window|core|terminal|shot spoils one thing outside the
// product, on the unpacked copy or the running processes, to show that check
// going red on the same commit:
//
//   window    the app quits as soon as its interface is ready;
//   core      the unpacked app has no core executable;
//   terminal  the terminal's shell is frozen;
//   shot      window.png is cut in half.
//
// The app uses the real folders of the user, so this runs on a GitHub-hosted
// macOS runner only, and refuses when ADE already has data there.
import { execFileSync } from "node:child_process";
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
import { join } from "node:path";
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
if (!["none", "window", "core", "terminal", "shot"].includes(broken)) {
  console.error(`Unknown ADE_LAUNCH_BREAK: ${broken}`);
  process.exit(2);
}

/** A name that no palette action matches, so the project is the first row. */
const PROJECT = "packaged-check";
const WINDOW_BOUND = 30_000;
/** A window that opens and goes away again is not an open window. */
const WINDOW_STAYS = 3_000;
/** `START_BOUND` and the login shell's environment (platform.md 3.2, 5.3). */
const CORE_BOUND = 45_000;
const TERMINAL_BOUND = 20_000;
/** The core's ordered stop takes at most 35 s (platform.md 3.2). */
const STOP_BOUND = 40_000;

const support = join(homedir(), "Library/Application Support/ADE");
const logs = join(homedir(), "Library/Logs/ADE");
const socketPath = join(support, "run/core.sock");
const repository = join(homedir(), "project", PROJECT);

function say(line) {
  console.log(line);
  appendFileSync(join(output, "launch.log"), `${line}\n`);
}

function run(program, args) {
  return execFileSync(program, args, { encoding: "utf8", timeout: 30_000 });
}

/** The processes started from this bundle, by the path of their program. */
function processes(program) {
  return run("/bin/ps", ["-axww", "-o", "pid=,command="])
    .split("\n")
    .map((line) => /^\s*(\d+)\s+(.*)$/.exec(line))
    .filter((match) => match?.[2].startsWith(program))
    .map((match) => Number(match[1]));
}

/** The terminals' shells, which run outside the bundle. */
const shells = new Set();

function alive(pid) {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function signal(pid, name) {
  try {
    process.kill(pid, name);
  } catch {
    // It ended between the listing and the signal.
  }
}

/** Every process of this run that still lives. */
function left() {
  return [...processes(programs), ...[...shells].filter(alive)];
}

async function until(what, bound, probe) {
  const deadline = Date.now() + bound;
  let last;
  while (Date.now() < deadline) {
    try {
      const value = await probe();
      if (value) return value;
    } catch (error) {
      last = error;
    }
    await sleep(250);
  }
  const cause = last instanceof Error ? `: ${last.message}` : "";
  throw new Error(`${what} within ${bound / 1000} s${cause}`);
}

/** The app's normal windows on the screen, the largest first. */
function windowsOf(pid) {
  const script = `
    ObjC.import("CoreGraphics");
    const list = ObjC.deepUnwrap(ObjC.castRefToObject(
      $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)));
    JSON.stringify(list
      .filter((each) => each.kCGWindowOwnerPID === ${pid} && each.kCGWindowLayer === 0)
      .map((each) => ({
        id: each.kCGWindowNumber,
        width: each.kCGWindowBounds.Width,
        height: each.kCGWindowBounds.Height,
      })));`;
  return JSON.parse(
    run("/usr/bin/osascript", ["-l", "JavaScript", "-e", script]),
  )
    .filter(({ width, height }) => width >= 360 && height >= 320)
    .sort((a, b) => b.width * b.height - a.width * a.height);
}

function systemEvents(...lines) {
  run("/usr/bin/osascript", [
    "-e",
    ['tell application "System Events"', ...lines, "end tell"].join("\n"),
  ]);
}

/** Types into the app only: the keys go to whichever window is in front. */
function type(pid, ...lines) {
  systemEvents(
    `set adehq to first process whose unix id is ${pid}`,
    "set frontmost of adehq to true",
    "delay 0.3",
    'if not (frontmost of adehq) then error "the app is not in front"',
    ...lines,
  );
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
  /** What the attached terminals printed, as text. */
  printed = "";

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
    const socket = createConnection(socketPath);
    const core = new Core(socket);
    core.#send({
      t: "hello",
      protocol: { versions: [1] },
      client: { name: "ade-packaged-check", version: "0.1.0" },
      features: [],
      auth: { scheme: "peer" },
    });
    return { core, welcome: await core.welcome };
  }

  request(op, args, operation = false) {
    if (this.#closed) return Promise.reject(this.#closed);
    const id = this.#next++;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.#waiting.delete(id);
        reject(new Error(`${op} did not answer`));
      }, 15_000);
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
      else this.printed += payload.subarray(16).toString();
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
  for (const pid of processes(program)) signal(pid, "SIGTERM");
  await until(
    `${program} did not stop`,
    bound,
    () => !processes(program).length,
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
run("/usr/bin/ditto", ["-x", "-k", archive, work]);
const app = join(work, "ADE.app");
const programs = join(app, "Contents/MacOS/");
const windowProgram = join(
  programs,
  run("/usr/libexec/PlistBuddy", [
    "-c",
    "Print :CFBundleExecutable",
    join(app, "Contents/Info.plist"),
  ]).trim(),
);

if (broken === "core") rmSync(join(programs, "ade-core"));

function keepLogs() {
  if (existsSync(logs)) cpSync(logs, join(output, "logs"), { recursive: true });
}

// A cancelled or timed-out step gets a few seconds: keep the logs and end the
// processes at once.
for (const name of ["SIGINT", "SIGTERM"])
  process.on(name, () => {
    say(`FAIL interrupted by ${name}`);
    for (const pid of left()) signal(pid, "SIGKILL");
    keepLogs();
    process.exit(1);
  });

let core;
let failure;
try {
  const { pid, windowId } = await step("window", async () => {
    const appLog = join(output, "app.log");
    run("/usr/bin/open", [
      "--stdout",
      appLog,
      "--stderr",
      appLog,
      ...(broken === "window" ? ["--env", "ADE_SMOKE_TEST=1"] : []),
      app,
    ]);
    const shown = () => {
      const [pid] = processes(windowProgram);
      const [found] = pid ? windowsOf(pid) : [];
      return found && { pid, windowId: found.id };
    };
    const first = await until(
      "no window of the app is on the screen",
      WINDOW_BOUND,
      shown,
    );
    await sleep(WINDOW_STAYS);
    const still = shown();
    if (still?.pid !== first.pid) throw new Error("the window did not stay");
    return still;
  });

  core = await step("core", async () => {
    const opened = await until("the core does not answer", CORE_BOUND, () =>
      Core.connect(),
    );
    const { build } = opened.welcome.core;
    const commit = process.env.ADE_BUILD_COMMIT?.slice(0, 12);
    if (commit && !build?.endsWith(`+${commit}`))
      throw new Error(`the core's build is ${build}, not of commit ${commit}`);
    await until("the core is not ready", CORE_BOUND, async () => {
      const status = await opened.core.request("core.status", {});
      return status.core.state === "ready";
    });
    return opened.core;
  });

  await step("terminal", async () => {
    mkdirSync(repository, { recursive: true });
    const git = ["-C", repository, "-c", "user.name=ade"];
    run("git", [...git, "init", "--quiet", "--initial-branch=main"]);
    run("git", [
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
    type(
      pid,
      'keystroke "k" using command down',
      "delay 1",
      `keystroke "${PROJECT}"`,
      "delay 1",
      "key code 36",
      "delay 2",
      'keystroke "t" using command down',
    );
    const terminal = await until(
      "the window opened no terminal",
      TERMINAL_BOUND,
      async () => {
        const { terminals } = await core.request("terminal.list", {
          project_id: project.id,
        });
        // `attached` counts the views, so the window shows this terminal.
        return terminals.find(
          (each) => each.state === "running" && each.attached > 0,
        );
      },
    );
    shells.add(terminal.process.pid);
    await core.request("terminal.attach", {
      terminal_id: terminal.id,
      mode: "view",
    });
    await until("the shell printed no prompt", TERMINAL_BOUND, () =>
      core.printed.trim(),
    );
    if (broken === "terminal") signal(terminal.process.pid, "SIGSTOP");
    // The typed line holds no "packaged-42", so only the shell can print it.
    type(pid, 'keystroke "echo packaged-$((40 + 2))"', "key code 36");
    await until("the typed command printed nothing", TERMINAL_BOUND, () =>
      core.printed.includes("packaged-42"),
    );
  });

  await step("shot", async () => {
    await sleep(500);
    const shot = join(output, "window.png");
    run("/usr/sbin/screencapture", ["-x", "-o", `-l${windowId}`, shot]);
    if (broken === "shot") {
      const whole = readFileSync(shot);
      writeFileSync(shot, whole.subarray(0, whole.length / 2));
    }
    const { width, height } = readPng(readFileSync(shot));
    if (width < 360 || height < 320)
      throw new Error(`window.png is only ${width} by ${height} pixels`);
    say(`window.png is ${width} by ${height} pixels`);
  });
} catch (error) {
  failure = error;
  say(`FAIL ${error.message}`);
  try {
    run("/usr/sbin/screencapture", ["-x", join(output, "failure.png")]);
  } catch {
    console.error("Could not take a screenshot of the failure");
  }
}

core?.close();
try {
  await step("stop", async () => {
    // A frozen shell would hold up the core's ordered stop.
    for (const pid of shells) signal(pid, "SIGCONT");
    // The window first, so that it does not start its core again.
    await stop(windowProgram, 10_000);
    await stop(programs, STOP_BOUND);
    await until("a terminal's shell did not stop", 5_000, () => !left().length);
  });
} catch (error) {
  failure ??= error;
  say(`FAIL ${error.message}`);
  for (const pid of left()) signal(pid, "SIGKILL");
  await sleep(1_000);
}
say(`processes left: ${left().length}`);
if (left().length) failure ??= new Error("processes of the run are left");
keepLogs();
if (failure) process.exitCode = 1;
