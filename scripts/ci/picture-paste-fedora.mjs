// ADE-1206, disposable Fedora 44 proof. Run only after desktop-e2e.sh scenarios prepare.
// The window, loopback core, X11 key driver and Claude recorder all come from the product tree.
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

const scenario =
  "ADE-1206 Fedora Ctrl+V inserts one Claude picture path without Enter";
const read = (path) => readFileSync(path, "utf8");

function requireProof(condition, message) {
  if (!condition) throw new Error(message);
}

// A changed harness must fail before it can run a different scene.
function point(source, marker) {
  const at = source.indexOf(marker);
  requireProof(
    at >= 0 && at === source.lastIndexOf(marker),
    "Expected one edit site: " + marker,
  );
  return at;
}

function replace(source, from, to, replacement) {
  const start = point(source, from);
  const end = point(source, to);
  requireProof(start < end, "Edit sites are out of order");
  return source.slice(0, start) + replacement + source.slice(end);
}

function copy(original, scratch, source) {
  writeFileSync(scratch, source, { flag: "wx" });
  const diff = spawnSync(
    "git",
    ["diff", "--no-index", "--", original, scratch],
    {
      stdio: "inherit",
    },
  );
  requireProof(diff.status === 1, "Expected a diff for " + original);
}

function page(source) {
  // Keep the real F9 clipboard write and xdotool pressKey. Never synthesize a paste.
  const scene = String.raw`    await check("ADE-1206 clipboard picture in the attached Claude tab", async () => {
      const field = await shellInput();
      await until("the enabled paperclip", () =>
        terminalPanel()?.querySelector(".terminal-attach-file:enabled"),
      );
      await until("the recorder's bracketed paste mode", () =>
        all(".xterm-rows > div", terminalPanel()).some((row) => text(row).includes(word)),
      );
      field.focus();
      const before = await call("e2e_wait", { name: "keys-role", timeoutMs: 2000 });
      await call("e2e_note", { name: "paste-offset", text: String(before.length) });
      await hold("a picture");
      const pixels = canvas.getContext("2d").getImageData(0, 0, 2, 2).data;
      await call("e2e_note", { name: "paste-pixels", text: JSON.stringify([...pixels]) });

      const pastes = [];
      window.addEventListener("paste", (event) => {
        const data = event.clipboardData;
        const files = Array.from(data?.files ?? []);
        pastes.push({
          trusted: event.isTrusted,
          focused: event.target === field,
          types: Array.from(data?.types ?? []),
          text: Boolean(data?.getData("text/plain")),
          files: files.map(({ type, size }) => ({ type, size })),
        });
      }, { capture: true });

      const first = seen.length;
      await pressKey("ctrl+v");
      await until("the clipboard event", () => pastes.length);
      const key = seen[first];
      const event = pastes[0];
      await log("ADE-1206 clipboard " + JSON.stringify(event));
      if (!key?.isTrusted || !key.ctrlKey || key.key.toLowerCase() !== "v")
        throw new Error("No trusted Ctrl+V reached the window");
      if (!event.trusted || !event.focused || event.text || event.files.length !== 1 ||
          event.files[0].type !== "image/png" || event.files[0].size === 0)
        throw new Error("WebKitGTK did not deliver a picture alone to the terminal");
      await until("the attachment inserted notice", () =>
        text(terminalPanel()?.querySelector(".owner-attachments")).includes(
          "Вложение добавлено в строку ввода. Отправьте сообщение агенту",
        ),
      );
      if (document.activeElement !== field) throw new Error("Terminal lost focus");
      const end = Date.now() + 5000;
      while ((await call("e2e_wait", { name: "keys-role", timeoutMs: 2000 })).length === before.length) {
        if (Date.now() >= end) throw new Error("The recorder received no input");
        await sleep(100);
      }
      if (pastes.length !== 1 || seen.length !== first + 1)
        throw new Error("Expected one key and one paste");
    });
  }

`;
  return replace(
    source,
    '    await expectKeys("role", "Shift+Enter"',
    "  /**\n   * ADE-65: single-agent mode.",
    scene,
  );
}

function harness(source, pagePath) {
  const guard = 'bash "$(dirname "${BASH_SOURCE[0]}")/local-test-guard.sh"';
  const start = point(source, guard);
  source =
    source.slice(0, start) +
    'bash "$PWD/scripts/local-test-guard.sh"' +
    source.slice(start + guard.length);

  // Keep the standing loopback setup, synthetic account, and keys_window only.
  const account = source.slice(
    point(source, "  claude_home=$(node --input-type=module"),
    point(source, "  # Only this window uses a responding Codex."),
  );
  source = replace(
    source,
    "# The LAN run: the window's part",
    "# ADE-459: real key presses",
    account + "\nADE_E2E_SCRIPT=" + JSON.stringify(pagePath) + "\n\n",
  );
  const end = point(source, "# ADE-114: «Новый проект» on the real core");
  return (
    source.slice(0, end) +
    String.raw`((status == 0)) || exit "$status"
node "$repo/scripts/ci/picture-paste-fedora.mjs" verify "$projects/keys" "$out/lan"
`
  );
}

function verify(project, notes) {
  const { PNG } = createRequire(import.meta.url)(
    "playwright-core/lib/utilsBundle",
  );
  const hex = read(join(notes, "keys-role"));
  const offset = Number(read(join(notes, "paste-offset")));
  requireProof(
    Number.isSafeInteger(offset) &&
      offset >= 0 &&
      offset % 2 === 0 &&
      offset < hex.length &&
      /^(?:[0-9a-f]{2})+$/.test(hex),
    "Invalid recorder data",
  );
  const bytes = Buffer.from(hex.slice(offset), "hex");
  const raw = bytes.toString("utf8");
  const prefix = "\x1b[200~" + join(project, ".adehq/attachments/attachment-");
  const suffix = ".png\x1b[201~ ";
  const id = raw.slice(prefix.length, -suffix.length);
  requireProof(
    raw.startsWith(prefix) &&
      raw.endsWith(suffix) &&
      /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(
        id,
      ),
    "Expected exactly one raw image path in bracketed paste and a space, with no other bytes",
  );
  const file = join(project, ".adehq/attachments", "attachment-" + id + ".png");
  const image = PNG.sync.read(readFileSync(file));
  const pixels = Buffer.from(JSON.parse(read(join(notes, "paste-pixels"))));
  requireProof(
    image.width === 2 && image.height === 2 && image.data.equals(pixels),
    "The stored picture differs from the clipboard fixture",
  );
  console.log(
    "ADE-1206 recorder: one bracketed path, " +
      bytes.length +
      " bytes, no Ctrl+V or Enter, stored PNG matches all four pixels",
  );
  console.log("ADE_E2E pass " + scenario);
}

function run() {
  const scratch = mkdtempSync(join(tmpdir(), "ade-1206-"));
  const script = "scripts/desktop-e2e.sh";
  const realCore = "ui/e2e/desktop/real-core.js";
  const window = join(scratch, "real-core.js");
  const shell = join(scratch, "desktop-e2e.sh");
  try {
    copy(realCore, window, page(read(realCore)));
    copy(script, shell, harness(read(script), window));
    const result = spawnSync("bash", ["-n", shell], { stdio: "inherit" });
    requireProof(result.status === 0, "Invalid scratch shell");
    const session = spawnSync("bash", [shell, "scenarios", "run-prepared"], {
      stdio: "inherit",
    });
    requireProof(
      session.status === 0,
      "The Fedora picture paste scenario failed",
    );
    const log = read("artifacts/desktop-e2e/keys.log");
    requireProof(
      log
        .split("\n")
        .includes(
          "ADE_E2E pass ADE-1206 clipboard picture in the attached Claude tab",
        ) && log.split("\n").includes("ADE_E2E finished failures=0"),
      "The window did not report a successful paste",
    );
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

if (process.argv[2] === "verify") verify(process.argv[3], process.argv[4]);
else run();
