// PROBE ADE-630, not for main: what start at login does when the Mac app gets
// another name. Two packages with one identifier, /Applications/ADE.app and
// /Applications/adehq.app; it only logs. A login itself cannot be made on the
// runner, so "as a login starts it" is launchd starting the registered job.
//
//   node scripts/probe-login.mjs <ADE-macos-arm64.zip> <output directory>
import { execFile, spawn } from "node:child_process";
import { appendFileSync, mkdirSync, readFileSync } from "node:fs";
import { createConnection } from "node:net";
import { homedir } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

if (process.env.GITHUB_ACTIONS !== "true" || process.platform !== "darwin") {
  console.error("Only on a GitHub-hosted macOS runner");
  process.exit(1);
}
const [archive, output] = process.argv.slice(2);
mkdirSync(output, { recursive: true });
const socketPath = join(
  homedir(),
  "Library/Application Support/ADE/run/core.sock",
);
const LABEL = "io.github.dxvsi.ade.core";
const JOB = `gui/${process.getuid()}/${LABEL}`;
const OLD = "/Applications/ADE.app";
const NEW = "/Applications/adehq.app";
const KEPT = join(homedir(), "probe-packages");

function say(line) {
  console.log(line);
  appendFileSync(join(output, "launch.log"), `${line}\n`);
}

/** What a tool printed, and its code; it never throws. */
function run(program, ...args) {
  return new Promise((resolve) => {
    execFile(
      program,
      args,
      { encoding: "utf8", timeout: 20_000, maxBuffer: 16 * 1024 * 1024 },
      (error, out, err) =>
        resolve({ code: error ? (error.code ?? "stopped") : 0, out, err }),
    );
  });
}

/** The same for a step the scenes stand on: a failure is written down. */
async function must(program, ...args) {
  const { code, err } = await run(program, ...args);
  if (code) say(`  ${program} ${args.join(" ")}: ${code} ${err.trim()}`);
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
    const bound = 5_000;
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

  async request(op, args) {
    if (this.#closed) throw this.#closed;
    const id = this.#next++;
    const bound = 60_000;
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

/** The app's processes with the file each one runs. */
async function programs() {
  const { out } = await run("/bin/ps", "-axo", "pid=,args=");
  const lines = out
    .split("\n")
    .filter((line) => /ade-(core|desktop)/.test(line));
  const list = [];
  for (const line of lines) {
    const [, pid, args] = line.match(/^\s*(\d+)\s+(.*)$/) ?? [];
    if (!pid || /probe-login|lsof|pgrep/.test(args)) continue;
    const files = await run(
      "/usr/sbin/lsof",
      "-a",
      "-p",
      pid,
      "-d",
      "txt",
      "-Fn",
    );
    const file = files.out.split("\n").find((each) => each.startsWith("n"));
    list.push({ pid: Number(pid), file: file?.slice(1) ?? "?", args });
  }
  return list;
}
const isCore = ({ file, args }) => /ade-core/.test(file + args);

/** Ends the window, or the core too, in order. */
async function end(which) {
  for (const each of await programs())
    if (which === "all" || !isCore(each)) process.kill(each.pid, "SIGTERM");
  for (let i = 0; i < 100; i++) {
    const left = await programs();
    if (!left.some((each) => which === "all" || !isCore(each))) return;
    await sleep(300);
  }
  say("  something did not end within 30 s");
}

/** Opens a package and waits for a ready core. */
async function start(app) {
  const { code, err } = await run("/usr/bin/open", app);
  if (code) say(`  open ${app}: ${err.trim()}`);
  const core = await ready();
  if (!core) say(`  no core answered after ${app} was opened`);
  await sleep(2_000);
  return core;
}

async function ready() {
  for (let i = 0; i < 60; i++) {
    try {
      const { core } = await Core.connect();
      const status = await core.request("core.status", {});
      if (status.core.state === "ready") return core;
      core.close();
    } catch {
      // Not yet.
    }
    await sleep(500);
  }
  return null;
}

async function ask(core, op, args) {
  try {
    return JSON.stringify(await core.request(op, args));
  } catch (error) {
    return `error: ${error.message}`;
  }
}

/**
 * Takes the registration away between two scenes. The app refuses that while
 * launchd runs its core, so this core is started by hand. No person does this.
 */
async function forget(app) {
  await end("all");
  spawn(join(app, "Contents/MacOS/ade-core"), ["--service"], {
    detached: true,
    stdio: "ignore",
  }).unref();
  const core = await ready();
  if (!core) return say("  no core to take the registration away with");
  const answer = await ask(core, "core.set_autostart", { enabled: false });
  say(`  (between scenes, registration taken away: ${answer})`);
  core.close();
  await end("all");
}

let read = 0;
/**
 * What SMAppService answered the core since the last look: 0 not registered,
 * 1 enabled, 2 needs approval, 3 not found (crates/ade-platform, launchd.rs).
 */
function service() {
  let lines = [];
  try {
    lines = readFileSync(
      join(homedir(), "Library/Logs/ADE/smappservice.log"),
      "utf8",
    )
      .split("\n")
      .filter(Boolean);
  } catch {
    say("  SMAppService: nothing written yet");
  }
  const fresh = lines.slice(read);
  read = lines.length;
  for (const [i, line] of fresh.entries())
    if (line !== fresh[i - 1]) say(`  SMAppService: ${line}`);
}

/** What launchd, the list of login items and the processes say. */
async function look(core) {
  if (core) say(`  the setting: ${await ask(core, "core.autostart", {})}`);
  service();
  for (const { pid, file, args } of await programs())
    say(`  runs: ${pid} ${file} (${args})`);
  const job = await run("/bin/launchctl", "print", JOB);
  const facts = job.out
    .split("\n")
    .filter((line) =>
      /^\t(path|program|state|pid|bundle id|parent bundle|last exit code|runs|managed_by) ?/.test(
        line,
      ),
    )
    .map((line) => line.trim());
  say(
    `  launchd: ${job.code ? `no such job (${job.code})` : facts.join("; ")}`,
  );
  const items = await run("/usr/bin/sudo", "-n", "/usr/bin/sfltool", "dumpbtm");
  const ours = items.out
    .split(/\n(?=\s*#\d+:)/)
    .filter((item) => item.includes("dxvsi"))
    .map((item) =>
      item
        .split("\n")
        .filter((line) =>
          /(Name|Type|Disposition|Identifier|URL|Executable Path|Parent Identifier):/.test(
            line,
          ),
        )
        .map((line) => line.trim().replace(/\s+/g, " "))
        .join("; "),
    );
  for (const item of ours) say(`  login item: ${item}`);
  if (!ours.length) say(`  login items: none of ours (${items.code})`);
}

/** Starts the registered job as a login does, and says which file runs. */
async function asLogin() {
  const { code, err } = await run("/bin/launchctl", "kickstart", JOB);
  await sleep(4_000);
  const cores = (await programs()).filter(isCore);
  say(
    `  as a login starts it: launchctl ${code}${err ? ` ${err.trim()}` : ""}; ` +
      (cores.map(({ file }) => file).join(", ") || "NOTHING runs"),
  );
  const found = await run(
    "/usr/bin/pgrep",
    "-fl",
    "(ADE|adehq)\\.app/Contents/MacOS/",
  );
  say(`  pgrep by the package's name sees: ${found.out.trim() || "nothing"}`);
}

async function scene(name, action) {
  say(`== ${name}`);
  try {
    await action();
  } catch (error) {
    say(`  FAILED: ${error.stack}`);
    await end("all");
  }
}

const put = (name) =>
  must("/usr/bin/ditto", join(KEPT, name), join("/Applications", name));
const remove = (app) => must("/bin/rm", "-rf", app);

await scene("two packages with one identifier", async () => {
  mkdirSync(KEPT, { recursive: true });
  await must("/usr/bin/ditto", "-x", "-k", archive, KEPT);
  const [from, to] = [join(KEPT, "ADE.app"), join(KEPT, "adehq.app")];
  await must("/usr/bin/ditto", from, to);
  const plist = join(to, "Contents/Info.plist");
  for (const key of ["CFBundleName", "CFBundleDisplayName"]) {
    const set = await run(
      "/usr/libexec/PlistBuddy",
      "-c",
      `Set :${key} adehq`,
      plist,
    );
    if (set.code)
      await run(
        "/usr/libexec/PlistBuddy",
        "-c",
        `Add :${key} string adehq`,
        plist,
      );
  }
  const signed = await run("/usr/bin/codesign", "--force", "--sign", "-", to);
  const right = await run(
    "/usr/bin/codesign",
    "--verify",
    "--deep",
    "--strict",
    to,
  );
  say(`  signed ${signed.code}, verified ${right.code} ${right.err.trim()}`);
  say(
    `  macOS ${(await run("/usr/bin/sw_vers", "-productVersion")).out.trim()}`,
  );
});

/** Waits until launchd's job is at rest: it holds one back after it ended. */
async function atRest() {
  const from = Date.now();
  for (let i = 0; i < 60; i++) {
    const { code, out } = await run("/bin/launchctl", "print", JOB);
    if (code || out.includes("\n\tstate = not running")) {
      const waited = Math.round((Date.now() - from) / 1000);
      return say(`  the job is ${code ? "gone" : "at rest"} after ${waited} s`);
    }
    await sleep(500);
  }
  say("  the job did not come to rest within 30 s");
}

const turn = async (core, enabled) => {
  const from = Date.now();
  const answer = await ask(core, "core.set_autostart", { enabled });
  say(`  turned ${enabled ? "on" : "off"}: ${answer}, ${Date.now() - from} ms`);
};

/** Pictures of the settings, where the switch stands. */
async function settings() {
  const window = (await programs()).find((each) => !isCore(each));
  const keys = [
    ["settings-1.png", 'keystroke "," using command down'],
    ["settings-2.png", "key code 121"],
    ["settings-3.png", "key code 119"],
  ];
  for (const [name, key] of keys) {
    const { code, err } = await run(
      "/usr/bin/osascript",
      "-e",
      `tell application "System Events"
set adehq to first process whose unix id is ${window?.pid ?? 0}
set frontmost of adehq to true
delay 0.3
${key}
end tell`,
    );
    if (code) say(`  ${name}: ${err.trim()}`);
    await sleep(2_000);
    await run("/usr/sbin/screencapture", "-x", join(output, name));
  }
}

async function trash() {
  await must("/bin/mv", OLD, join(homedir(), `.Trash/ADE ${Date.now()}.app`));
}

/** ADE.app alone again, as on the first day of an old install. */
async function old() {
  await forget(NEW);
  await remove(NEW);
  await remove(OLD);
  await put("ADE.app");
}

await scene("1. a fresh ADE.app", async () => {
  await put("ADE.app");
  const core = await start(OLD);
  await look(core);
  await settings();
  await turn(core, true);
  await sleep(2_000);
  await look(core);
  await turn(core, false);
  await sleep(2_000);
  await look(core);
  core.close();
});

await scene("2. on and off again at once", async () => {
  const core = await start(OLD);
  for (let i = 0; i < 5; i++) {
    await turn(core, true);
    await turn(core, false);
  }
  service();
  await sleep(12_000);
  say("  12 s later, when launchd holds nothing back");
  await turn(core, true);
  await turn(core, false);
  await look(core);
  core.close();
  await end("all");
});

await scene(
  "3. an old install: adehq.app opened, then ADE.app to the Trash",
  async () => {
    const before = await start(OLD);
    await turn(before, true);
    before.close();
    await end("all");
    await atRest();
    await put("adehq.app");
    const core = await start(NEW);
    core.close();
    await end("all");
    await trash();
    await atRest();
    await asLogin();
    await look();
    await end("all");
  },
);

await scene("4. ADE.app to the Trash first, the job at rest", async () => {
  await old();
  const before = await start(OLD);
  await turn(before, true);
  before.close();
  await end("all");
  await atRest();
  await trash();
  await put("adehq.app");
  const core = await start(NEW);
  await look(core);
  core.close();
  await end("all");
  await asLogin();
  await look();
  await end("all");
});

await scene(
  "5. ADE.app gone while launchd holds the job back, and the way out",
  async () => {
    await old();
    const before = await start(OLD);
    await turn(before, true);
    before.close();
    await end("all");
    const again = await start(OLD);
    await look(again);
    again.close();
    await end("all");
    await remove(OLD);
    await put("adehq.app");
    const stuck = await start(NEW);
    await look(stuck);
    stuck.close();
    await end("all");
    await asLogin();
    await end("all");
    say("  the way out: off and on in adehq.app");
    const core = await start(NEW);
    await turn(core, false);
    await look(core);
    await turn(core, true);
    await sleep(2_000);
    await look(core);
    core.close();
    await end("all");
    await atRest();
    await asLogin();
    await look();
    await end("all");
  },
);

await scene("the end: nothing is left", async () => {
  await forget(NEW);
  await look();
});
await run(
  "/usr/bin/ditto",
  join(homedir(), "Library/Logs/ADE"),
  join(output, "logs"),
);
process.exit(0);
