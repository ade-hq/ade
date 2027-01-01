#!/usr/bin/env node
// ADE-1206 probe, branch real/ade-1206-native-drop only. Hosted runners only: it refuses without CI.
//
//   node macos.mjs <ade-desktop, current setting> <ade-desktop, dragDropEnabled false> <ade-core>
//
// Drags a real file on the runner's screen from an AppKit drag source (DragSource.swift) with
// posted mouse events, the way scripts/macos-launch.mjs drags the window's bar, and reports what
// arrives:
//   A  on the control's own AppKit drop target: shows that this runner carries a real drop;
//   B  on the adehq window built with the current setting;
//   C  on the adehq window built with dragDropEnabled false;
//   D  the page's own synthetic drop, dispatched by page.js after B and after C.
// One "ARM macos ..." line per arm. The log names the fixture by file name, size and hash only.
import { execFile, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { createWriteStream, existsSync, mkdirSync, mkdtempSync, readFileSync } from "node:fs";
import { rename, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";

if (!process.env.CI) {
  console.error("This probe runs on hosted runners only");
  process.exit(2);
}
if (process.argv.length !== 5) {
  console.error("Usage: macos.mjs <ade-desktop B> <ade-desktop C> <ade-core>");
  process.exit(2);
}
const [desktopB, desktopC, core] = process.argv.slice(2).map((path) => resolve(path));
const here = dirname(fileURLToPath(import.meta.url));
const out = resolve("artifacts/native-drop");
mkdirSync(out, { recursive: true });
const work = mkdtempSync(join(process.env.RUNNER_TEMP || tmpdir(), "ade-drop-"));
const run = promisify(execFile);
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const children = [];
let status = 0;

function start(name, program, args, env = process.env) {
  const log = join(out, `${name}.log`);
  const child = spawn(program, args, { env, stdio: ["ignore", "pipe", "pipe"] });
  const file = createWriteStream(log);
  child.stdout.pipe(file, { end: false });
  child.stderr.pipe(file, { end: false });
  child.exited = new Promise((done) => child.once("exit", done));
  children.push(child);
  return { child, log };
}
const text = (log) => (existsSync(log) ? readFileSync(log, "utf8") : "");
async function awaitLine(log, wanted, ms) {
  for (const end = Date.now() + ms; Date.now() < end; await sleep(100)) {
    if (text(log).includes(wanted)) return true;
  }
  return false;
}
async function jxa(script) {
  const { stdout } = await run("/usr/bin/osascript", ["-l", "JavaScript", "-e", script]);
  return stdout.trim();
}
async function post(events) {
  await jxa(`
    ObjC.import("CoreGraphics");
    for (const { type, x, y, wait } of ${JSON.stringify(events)}) {
      const event = $.CGEventCreateMouseEvent($(), $[type], { x, y }, $.kCGMouseButtonLeft);
      $.CGEventSetIntegerValueField(event, 1, 1);
      $.CGEventPost($.kCGHIDEventTap, event);
      delay(wait);
    }
  `);
}
const shot = (name) =>
  run("/usr/sbin/screencapture", ["-x", join(out, `${name}.png`)]).catch(() => undefined);
// Press on the source, move as a hand does, and let go on the target.
async function drag(from, to, name) {
  const moves = Array.from({ length: 30 }, (_, i) => {
    const share = ((i + 1) / 30) ** 2;
    return {
      type: "kCGEventLeftMouseDragged",
      x: from.x + (to.x - from.x) * share,
      y: from.y + (to.y - from.y) * share,
      wait: 0.04,
    };
  });
  await post([
    { type: "kCGEventMouseMoved", ...from, wait: 0.3 },
    { type: "kCGEventLeftMouseDown", ...from, wait: 0.3 },
    ...moves,
    ...[3, -3, 1, 0].map((by) => ({
      type: "kCGEventLeftMouseDragged",
      x: to.x + by,
      y: to.y + by,
      wait: 0.15,
    })),
  ]);
  await sleep(500);
  await shot(`${name}-held`);
  await post([{ type: "kCGEventLeftMouseUp", ...to, wait: 0.5 }]);
  await shot(`${name}-after`);
}
const windowsOf = async (pid) =>
  JSON.parse(
    await jxa(`
      ObjC.import("CoreGraphics");
      JSON.stringify(ObjC.deepUnwrap(ObjC.castRefToObject(
        $.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)))
        .filter((each) => each.kCGWindowOwnerPID === ${pid} && each.kCGWindowLayer === 0)
        .map((each) => each.kCGWindowBounds));
    `),
  );

function verdict(arm, log, fixture) {
  const lines = text(log).split("\n");
  const over = lines.findIndex((line) => line.includes("drop-probe native-phase-over"));
  const before = lines.slice(0, over < 0 ? lines.length : over);
  const after = over < 0 ? [] : lines.slice(over);
  const field = (line, key) => new RegExp(` ${key}=(\\S+)`).exec(line)?.[1];
  let [native, dom, identity, trusted] = ["no", "no", "none", "n/a"];
  const nativeDrop = before.find((line) => line.includes("ADE_E2E native-drop kind=drop"));
  if (nativeDrop) {
    native = "yes";
    const hex = field(nativeDrop, "hex") ?? "";
    const same =
      field(nativeDrop, "name") === fixture.name &&
      field(nativeDrop, "size") === String(fixture.size) &&
      /^[0-9a-f]+$/.test(hex) &&
      createHash("sha256").update(Buffer.from(hex, "hex")).digest("hex") === fixture.hash;
    identity = same ? "match" : "differs";
  }
  const domDrop = before.find((line) => line.includes("drop-probe dom phase=native kind=drop "));
  if (domDrop) {
    trusted = field(domDrop, "trusted");
    if (field(domDrop, "files") === "0") dom = "empty";
    else {
      dom = "yes";
      const same =
        field(domDrop, "name") === fixture.name &&
        field(domDrop, "size") === String(fixture.size) &&
        field(domDrop, "sha256") === fixture.hash;
      identity = same && identity !== "differs" ? "match" : "differs";
    }
  }
  console.log(`ARM macos ${arm} native=${native} dom=${dom} identity=${identity} trusted=${trusted}`);
  const synthetic = after.find((line) =>
    line.includes("drop-probe dom phase=synthetic kind=drop "),
  );
  console.log(
    `ARM macos D(after ${arm}) synthetic` +
      ` native=${after.some((line) => line.includes("ADE_E2E native-drop")) ? "yes" : "no"}` +
      ` dom=${synthetic ? "yes" : "no"} trusted=${synthetic ? field(synthetic, "trusted") : "n/a"}`,
  );
}

async function main() {
  // The fixture: a 1x1 PNG from fixed bytes, made here and never committed.
  const bytes = Buffer.from(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==",
    "base64",
  );
  const path = join(work, "ade-1206-drop.png");
  await writeFile(path, bytes);
  const fixture = {
    name: basename(path),
    size: bytes.length,
    hash: createHash("sha256").update(bytes).digest("hex"),
  };
  console.log(`FIXTURE name=${fixture.name} size=${fixture.size} sha256=${fixture.hash}`);

  const helper = join(work, "DragSource");
  await run("/usr/bin/swiftc", ["-O", join(here, "DragSource.swift"), "-o", helper]);
  const screen = JSON.parse(
    await jxa(`
      ObjC.import("CoreGraphics");
      JSON.stringify({ width: $.CGDisplayPixelsWide($.CGMainDisplayID()),
        height: $.CGDisplayPixelsHigh($.CGMainDisplayID()) });
    `),
  );
  console.log(`screen ${screen.width}x${screen.height}`);
  const corner = { x: screen.width - 200, y: 60 };
  const grip = { x: corner.x + 90, y: corner.y + 90 };
  const source = start("source", helper, ["source", path, String(corner.x), String(corner.y)]);
  if (!(await awaitLine(source.log, "READY source", 15_000))) {
    console.log(text(source.log));
    console.log("ARM macos A control=failed reason=no-drag-source");
    return 1;
  }

  console.log("--- arm A: the control target");
  const control = start("control", helper, ["target", String(corner.x), "300"]);
  await awaitLine(control.log, "READY target", 15_000);
  await sleep(500);
  await drag(grip, { x: corner.x + 90, y: 390 }, "control");
  await awaitLine(control.log, "CONTROL drop", 10_000);
  console.log(text(source.log) + text(control.log));
  control.child.kill();
  const wanted = `CONTROL drop name=${fixture.name} size=${fixture.size} sha256=${fixture.hash}`;
  if (!text(control.log).split("\n").includes(wanted)) {
    console.log("ARM macos A control=failed");
    console.log("The control received no drop: nothing is concluded about adehq on this system");
    return 1;
  }
  console.log("ARM macos A control=received identity=match");

  // A test core of its own, as scripts/desktop-e2e.sh starts one.
  const root = join(work, "root");
  mkdirSync(join(root, "config"), { recursive: true, mode: 0o700 });
  mkdirSync(join(work, "project"), { recursive: true });
  await writeFile(
    join(root, "config", "config.toml"),
    `config_version = 1\nprojects_root = '${join(work, "project")}'\n` +
      `relay_url = "http://127.0.0.1:47399"\napp_url = "http://127.0.0.1:47398"\n`,
  );
  const suffix = `drop${process.pid}`;
  const port = join(root, "port.json");
  const service = start("core", core, [
    "--service",
    "--test-loopback",
    port,
    "--test-origin",
    "http://127.0.0.1",
    "--test-root",
    root,
    "--test-instance",
    suffix,
  ]);
  for (const end = Date.now() + 30_000; Date.now() < end && !existsSync(port); await sleep(100));
  if (!existsSync(port)) {
    console.log(text(service.log).split("\n").slice(-40).join("\n"));
    console.log("ARM macos B adehq=not-started reason=no-test-core");
    return 1;
  }

  for (const [arm, program] of [
    ["B", desktopB],
    ["C", desktopC],
  ]) {
    console.log(`--- arm ${arm}: the adehq window`);
    const notes = join(out, `notes-${arm}`);
    mkdirSync(join(notes, "lan"), { recursive: true });
    const window = start(`adehq-${arm}`, program, [], {
      ...process.env,
      ADE_E2E_ROOT: root,
      ADE_E2E_INSTANCE: suffix,
      ADE_E2E_OUT: notes,
      ADE_E2E_SCRIPT: join(here, "page.js"),
    });
    if (!(await awaitLine(window.log, "drop-probe ready", 90_000))) {
      console.log(text(window.log).split("\n").slice(-40).join("\n"));
      console.log(`ARM macos ${arm} adehq=not-started reason=page-not-ready`);
      await shot(`adehq-${arm}-not-ready`);
      window.child.kill();
      status = 1;
      continue;
    }
    await sleep(1_000);
    const [bounds] = await windowsOf(window.child.pid);
    console.log(`adehq window: ${JSON.stringify(bounds)}`);
    if (!bounds) {
      console.log(`ARM macos ${arm} adehq=not-started reason=no-window-on-screen`);
      window.child.kill();
      status = 1;
      continue;
    }
    // A place inside the window that is on the screen and left of the source.
    const to = {
      x: Math.min(bounds.X + bounds.Width / 2, corner.x - 120),
      y: Math.min(bounds.Y + bounds.Height / 2, screen.height - 150),
    };
    await drag(grip, to, `adehq-${arm}`);
    await sleep(3_000);
    await writeFile(join(notes, "lan", "drop-done.tmp"), "driver\n");
    await rename(join(notes, "lan", "drop-done.tmp"), join(notes, "lan", "drop-done"));
    await Promise.race([window.child.exited, sleep(30_000)]);
    window.child.kill();
    const lines = text(window.log).split("\n");
    console.log(
      lines
        .filter((line) => line.startsWith("ADE_E2E ") && !line.includes("native-drop kind=over"))
        .join("\n"),
    );
    console.log(
      `over lines: ${lines.filter((line) => line.includes("native-drop kind=over")).length}`,
    );
    if (!lines.includes("ADE_E2E finished failures=0")) {
      console.log(`ARM macos ${arm} adehq=unfinished`);
      status = 1;
      continue;
    }
    verdict(arm, window.log, fixture);
  }
  console.log(text(source.log));
  return status;
}

let code = 1;
try {
  code = await main();
} catch (error) {
  console.error(error);
  await shot("failure");
} finally {
  for (const child of children) child.kill();
}
process.exit(code);
