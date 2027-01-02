// ADE-1206, disposable Fedora 44 proof. Run only after desktop-e2e.sh scenarios prepare.
// The window, loopback core, X11 key driver and Claude recorder all come from the product tree.
import { spawnSync } from "node:child_process";
import {
  existsSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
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

function substitute(source, original, replacement) {
  point(source, original);
  return source.replace(original, replacement);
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

// The trace lives in the runner's archived copy. Log only state, local
// ordinals and guard results. Never log names, paths, input or file data.
function instrumentView(source) {
  source = substitute(
    source,
    'import { TerminalAttachment } from "./attachment";',
    `import { TerminalAttachment, pasteTrace } from "./attachment";
let viewNumber = 0;`,
  );
  source = substitute(
    source,
    "  const [cutOff, setCutOff]",
    `  const view = ++viewNumber;
  const record = (stage: string, flags: object = {}) =>
    pasteTrace(stage, { view, repair: repairRevision(), ...flags });
  const [cutOff, setCutOff]`,
  );
  source = substitute(
    source,
    '      if (!props.agentRuns || clipboard?.getData("text/plain")) return;',
    `      const text = Boolean(clipboard?.getData("text/plain"));
      record("view.onPaste", { fromKey, text, agent: Boolean(props.agentRuns),
        status: status(), ended: ended(), callback: Boolean(props.onPastePictures) });
      if (!props.agentRuns || text) return;`,
  );
  source = substitute(
    source,
    '      if (!attached && platform === "mac") return;',
    `      record("view.onPaste.result", { attached: Boolean(attached), files: files.length,
        pictures: files.every(file => file.type.startsWith("image/")),
        fallback: !attached && fromKey && platform !== "mac" });
      if (!attached && platform === "mac") return;`,
  );
  source = substitute(
    source,
    "        keyPastes = true;",
    `        record("view.agentKey", { status: status() });
        keyPastes = true;`,
  );
  source = substitute(
    source,
    "        pendingRepair = check;",
    `        record("view.repairRequested");
        pendingRepair = check;`,
  );
  source = substitute(
    source,
    "      let repairing = pendingRepair;",
    `      record("view.replace", { previous: attachment?.traceId, repairing: Boolean(pendingRepair) });
      let repairing = pendingRepair;`,
  );
  source = substitute(
    source,
    "      attachment = next;",
    `      attachment = next;
      record("view.stream", { stream: next.traceId });`,
  );
  // Hold the first repair only. Its old writer finishes as usual.
  source = substitute(
    source,
    "        void next.attach(props.client, handoff);",
    `        if (repairing && repairRevision() === 1) {
          const gap = new Promise<void>((resolve) => {
            document.addEventListener("ade-gap-release", () => {
              record("view.gapReleased");
              resolve();
            }, { once: true });
          });
          handoff = (handoff ?? Promise.resolve()).then(() => {
            record("view.gapHeld");
            return gap;
          });
        }
        void next.attach(props.client, handoff);`,
  );
  source = substitute(
    source,
    "          setStatus(state);",
    `          record("view.status", { previous, state, stream: next.traceId });
          setStatus(state);`,
  );
  source = substitute(
    source,
    "    if (!ready) return;",
    `    record("view.registration", { ready, stream: attachment?.traceId });
    if (!ready) return;`,
  );
  source = substitute(
    source,
    "    return props.onAttachmentInput?.(",
    `    const release = props.onAttachmentInput?.(`,
  );
  source = substitute(
    source,
    "        if (!stream || !takesKeys()) return Promise.resolve(false);",
    `        const writable = Boolean(stream && takesKeys());
        record("view.callback", { stream: stream?.traceId, writable, status: status(), ended: ended() });
        if (!stream || !writable) return Promise.resolve(false);`,
  );
  source = substitute(
    source,
    "        if (!sameTerminal()) return Promise.resolve(false);",
    `        if (!sameTerminal()) {
          record("view.callback.wrongTarget", { generationMatches: generation === props.generation });
          return Promise.resolve(false);
        }`,
  );
  source = substitute(
    source,
    "          () => current() && sameTerminal() && !ended(),",
    `          () => {
            const selected = current();
            const same = sameTerminal();
            const stopped = ended();
            record("view.callback.current", { selected, same, stopped, stream: stream.traceId,
              live: attachment?.traceId, generationMatches: generation === props.generation });
            return selected && same && !stopped;
          },`,
  );
  return substitute(
    source,
    "    );\n  });\n\n  const taps = questionTaps();",
    `    );
    if (release) return () => {
      record("view.unregister", { stream: attachment?.traceId });
      release();
    };
  });

  const taps = questionTaps();`,
  );
}

function instrumentStream(source) {
  source = substitute(
    source,
    "export class TerminalAttachment {",
    `const events: object[] = [];
export function pasteTrace(stage: string, flags: object = {}) {
  events.push({ order: events.length, stage, ...flags });
}
document.addEventListener("ade-paste-snapshot", () => {
  document.dispatchEvent(new CustomEvent("ade-paste-trace", { detail: events.slice() }));
});
let streamNumber = 0;
export class TerminalAttachment {
  readonly traceId = ++streamNumber;
  private trace(stage: string, flags: object = {}) {
    pasteTrace(stage, { stream: this.traceId, revision: this.revision,
      pending: Boolean(this.pendingInput), active: Boolean(this.active), ...flags });
  }`,
  );
  for (const [marker, event] of [
    ["    this.attaching(client);", "open"],
    [
      "    if (this.active !== active) return;\n    this.resume = undefined;",
      "recover",
    ],
    ["    this.pendingInput?.resolve(target);", "settle"],
    ["    this.revision++;", "clear"],
    ["  dispose() {", "dispose"],
    ["  async finish() {", "finish"],
  ]) {
    const line = `    this.trace("stream.${event}"${event === "settle" ? ", { resolved: Boolean(target) }" : ""});`;
    source = substitute(
      source,
      marker,
      marker.startsWith("  ") && !marker.startsWith("    ")
        ? marker + "\n" + line
        : line + "\n" + marker,
    );
  }
  source = substitute(
    source,
    "    const target = this.writable();\n    const revision = this.revision;",
    `    const target = this.writable();
    const revision = this.revision;
    this.trace("insertFile.call", { writable: Boolean(target), generationMatches: generation === target?.generation });`,
  );
  source = substitute(
    source,
    "      // A retiring view",
    `      this.trace("insertFile.queue", { captured: revision, waiting: Boolean(pending) });
      // A retiring view`,
  );
  source = replace(
    source,
    "      if (\n        !current() ||",
    "      writing();",
    `      const stillCurrent = current();
      const sameRevision = this.revision === revision;
      const sameGeneration = active?.generation === generation;
      const sameTarget = pending
        ? ready?.stream === active?.server.stream && ready?.generation === generation
        : target === active;
      this.trace("insertFile.guard", { captured: revision, waiting: Boolean(pending),
        resolved: Boolean(ready), writable: Boolean(active), stillCurrent, sameRevision,
        sameGeneration, sameTarget });
      if (!stillCurrent || !active || !sameRevision || !sameGeneration || !sameTarget)
        return false;
`,
  );
  source = substitute(
    source,
    "      writing();",
    `      this.trace("insertFile.write");
      writing();`,
  );
  return substitute(
    source,
    '      if (!("written" in result)',
    `      this.trace("insertFile.receipt");
      if (!("written" in result)`,
  );
}

function instrumentPanel(source) {
  source = substitute(
    source,
    "export function OwnerAttachments(props: {",
    `import { pasteTrace } from "./attachment";

export function OwnerAttachments(props: {`,
  );
  source = substitute(
    source,
    "    if (!current || !client || !props.insert) return false;",
    `    pasteTrace("panel.pastePictures", { target: Boolean(current), permitted: Boolean(client),
      insert: Boolean(props.insert), active: props.active, running: props.terminal?.state === "running" });
    if (!current || !client || !props.insert) return false;`,
  );
  source = substitute(
    source,
    "    if (!canChoose(state, (item) => item.current())) {",
    `    if (!canChoose(state, (item) => item.current())) {
      pasteTrace("panel.busy", { busy: busy(state), rows: Boolean(hasRows(state.selection, item => item.current())) });`,
  );
  source = substitute(
    source,
    "    checkBinding(current, target(), props.terminal, props.client, permitted());\n    panel.update({ selection: current, transferring: true });",
    `    checkBinding(current, target(), props.terminal, props.client, permitted());
    pasteTrace("panel.accept", { auto: current.autoInsert, insert: Boolean(current.insert) });
    panel.update({ selection: current, transferring: true });`,
  );
  source = substitute(
    source,
    "          if (!published) continue;",
    `          pasteTrace("panel.publish", { published, auto: current.autoInsert, live: Boolean(props.insert) });
          if (!published) continue;`,
  );
  source = substitute(
    source,
    "    const send = automatic ? (props.insert ?? current?.insert) : props.insert;",
    `    const send = automatic ? (props.insert ?? current?.insert) : props.insert;
    pasteTrace("panel.insert", { automatic, live: Boolean(props.insert), retained: Boolean(current?.insert),
      send: Boolean(send), published: Boolean(published), row: Boolean(current?.rows.includes(item)),
      inserting, transferring });`,
  );
  source = substitute(
    source,
    "      if (inserted) {",
    `      pasteTrace("panel.result", { inserted });
      if (inserted) {`,
  );
  source = substitute(
    source,
    '      const detail = error instanceof CoreError ? reason(error) : "uncertain";',
    `      const detail = error instanceof CoreError ? reason(error) : "uncertain";
      pasteTrace("panel.error", { detail });`,
  );
  source = substitute(
    source,
    "    return (\n      !state.removed &&\n      state.published &&",
    `    pasteTrace("panel.canInsert", { removed: state.removed, published: Boolean(state.published),
      send: Boolean(send), target: sameTarget(current.target, target()),
      permitted: permitted() === state.published?.client });
    return (
      !state.removed &&
      state.published &&`,
  );
  source = substitute(
    source,
    "      const row = item.current();\n      if (!row.removed && row.published && !row.notice)",
    `      const row = item.current();
      pasteTrace("panel.refused", { removed: row.removed, published: Boolean(row.published),
        notice: row.notice });
      if (!row.removed && row.published && !row.notice)`,
  );
  source = substitute(
    source,
    "        await cancel(upload, index);\n        return false;",
    `        await cancel(upload, index);
        pasteTrace("panel.sendFile.unreadable");
        return false;`,
  );
  for (const [before, stage] of [
    ["      const part = await upload.client.request", "beforePart"],
    ["    const receipt = await upload.client.request", "beforeFinish"],
    ["    item.update({\n      published: { receipt", "afterFinish"],
  ]) {
    const indent = before.startsWith("      ") ? "      " : "    ";
    source = substitute(
      source,
      indent + "if (item.current().removed) return false;\n" + before,
      indent +
        "if (item.current().removed) {\n" +
        indent +
        '  pasteTrace("panel.sendFile.' +
        stage +
        '");\n' +
        indent +
        "  return false;\n" +
        indent +
        "}\n" +
        before,
    );
  }
  source = substitute(
    source,
    "    function refused() {",
    `    function refused() {
      pasteTrace("panel.refusalCheck", { auto: current?.autoInsert,
        current: current === panel.current().selection, row: Boolean(current?.rows.includes(item)),
        target: Boolean(current && sameTarget(current.target, target())) });`,
  );
  return substitute(
    source,
    '                        <div class="owner-attachment-file">',
    `                        <div class="owner-attachment-file"
                          data-trace-row={rowView().notice ?? (rowView().writing ? "writing"
                            : rowView().published ? "published" : "uploading")}>`,
  );
}

function prepare(scratch) {
  for (const [file, instrument] of [
    ["ui/src/terminal/view.tsx", instrumentView],
    ["ui/src/terminal/OwnerAttachments.tsx", instrumentPanel],
    ["ui/src/terminal/attachment.ts", instrumentStream],
  ]) {
    const destination = join(scratch, file);
    const source = read(file);
    requireProof(
      read(destination) === source,
      "Scratch input differs from checkout",
    );
    writeFileSync(destination, instrument(source));
    const diff = spawnSync(
      "git",
      ["diff", "--no-index", "--", file, destination],
      { stdio: "inherit" },
    );
    requireProof(diff.status === 1, "Expected a scratch diagnostic diff");
  }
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
      let dispatched;
      let trace = [];
      document.addEventListener("ade-paste-trace", (event) => { trace = event.detail; });
      window.addEventListener("paste", (event) => {
        dispatched = event;
        const data = event.clipboardData;
        const files = Array.from(data?.files ?? []);
        pastes.push({
          trusted: event.isTrusted,
          focused: event.target === field,
          types: Array.from(data?.types ?? []),
          text: Boolean(data?.getData("text/plain")),
          items: Array.from(data?.items ?? [], ({ kind, type }) => ({ kind, type })),
          files: files.map(({ type, size }) => ({ type, size })),
        });
      }, { capture: true });

      const first = seen.length;
      try {
        try {
          await until("the first held repair with input registered", () => {
            document.dispatchEvent(new Event("ade-paste-snapshot"));
            const repair = trace.findIndex(event => event.stage === "view.repairRequested");
            const repairTrace = trace.slice(repair + 1);
            const held = repairTrace.find(event => event.stage === "view.gapHeld");
            const registration = repairTrace.findLast(event => event.stage === "view.registration");
            const adjacent = repairTrace.every((event, index) => {
              if (event.stage !== "view.unregister") return true;
              const next = repairTrace[index + 1];
              return next?.stage === "view.registration" && next.ready &&
                next.view === event.view && next.repair === event.repair;
            });
            return repair >= 0 && held && registration?.ready && adjacent &&
              field.closest(".terminal-screen")?.dataset.attachment === "attaching" &&
              document.activeElement === field &&
              terminalPanel()?.querySelector(".terminal-attach-file:enabled");
          });
          await pressKey("ctrl+v");
          await until("the clipboard event", () => pastes.length);
        } finally {
          document.dispatchEvent(new Event("ade-gap-release"));
        }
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
      } finally {
        document.dispatchEvent(new Event("ade-paste-snapshot"));
        const panel = terminalPanel();
        const rows = Array.from(panel?.querySelectorAll("[data-trace-row]") ?? [],
          row => row.dataset.traceRow);
        const feedback = Boolean(panel?.querySelector(".owner-attachment-notice"));
        await log("ADE-1206 state " + JSON.stringify({
          rows, feedback, focused: document.activeElement === field,
          enabled: Boolean(panel?.querySelector(".terminal-attach-file:enabled")),
          keys: seen.slice(first).map(key => ({ trusted: key.isTrusted,
            paste: key.ctrlKey && key.key.toLowerCase() === "v" })),
          pastes,
        }));
        for (const event of trace) await log("ADE-1206 trace " + JSON.stringify(event));
        await log("ADE-1206 diagnostic " + JSON.stringify({
          defaultPrevented: dispatched?.defaultPrevented ?? null,
          fileCount: pastes[0]?.files.length ?? 0,
          itemCount: pastes[0]?.items.length ?? 0,
        }));
        try {
          const record = await call("e2e_wait", { name: "keys-role", timeoutMs: 2000 });
          const delta = record.slice(before.length);
          const kind = delta === "" ? "empty" : delta === "16" ? "Ctrl+V" :
            delta.startsWith("1b5b3230307e") && delta.endsWith("1b5b3230317e20")
              ? "bracketed paste" : "other";
          const enter = (delta.match(/../g) ?? []).some((byte) => byte === "0d" || byte === "0a");
          await log("ADE-1206 recorder " + JSON.stringify({ bytes: delta.length / 2, kind, enter }));
        } catch {
          await log("ADE-1206 recorder unavailable");
        }
      }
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

// ownerRequest adds an op_id, which core.status forbids. Reuse the same
// connection as the phone harness, and leave the single account write intact.
function readyCheck() {
  const core = read("ui/e2e-phone/core.mjs");
  const connect = core.slice(point(core, "async function withOwner("));
  return String.raw`node --input-type=module - "$root/port.json" <<'READY'
import { once } from "node:events";
import { readFileSync } from "node:fs";
import { setTimeout as wait } from "node:timers/promises";
${connect}
const owner = JSON.parse(readFileSync(process.argv[2], "utf8"));
await withOwner(owner, "http://127.0.0.1", async (request) => {
  const deadline = Date.now() + 60_000;
  let backoff = 25;
  for (;;) {
    const { core } = await request("core.status", {});
    const remaining = deadline - Date.now();
    if (core.state === "ready" && remaining > 0) break;
    if (core.state !== "starting" || remaining <= 0)
      throw new Error("Core not ready for account setup: " + core.state);
    await wait(Math.min(remaining, backoff));
    backoff = Math.min(backoff * 2, 500);
  }
}, ["accounts"]);
console.log("ADE-1206 core ready before account setup");
READY
`;
}

function harness(source, pagePath) {
  // Each shell also creates a fresh core, home, project and Xvfb session.
  // A late WebKit cache write can race removal. Keep the EXIT status of the
  // key scenario and verifier even if the scratch directory stays nonempty.
  source = substitute(
    source,
    '  rm -rf -- "$work"',
    `  local attempt
  for attempt in 1 2 3; do
    if rm -rf -- "$work"; then break; fi
    echo "ADE-1206 $ADE_PROOF_ROUND cleanup failed attempt=$attempt directory=$work" >&2
    if ((attempt < 3)); then sleep 0.1; fi
  done`,
  );
  const output = 'out="$repo/artifacts/desktop-e2e"';
  point(source, output);
  source = source.replace(
    output,
    'out="$repo/artifacts/desktop-e2e/$ADE_PROOF_ROUND"',
  );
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
    readyCheck() +
      account +
      "\nADE_E2E_SCRIPT=" +
      JSON.stringify(pagePath) +
      "\n\n",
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

function round(shell, number) {
  const label = "round-" + String(number).padStart(2, "0");
  console.log("ADE-1206 " + label + " start");
  const session = spawnSync("bash", [shell, "scenarios", "run-prepared"], {
    env: { ...process.env, ADE_PROOF_ROUND: label },
    stdio: "inherit",
  });
  const path = join("artifacts", "desktop-e2e", label, "keys.log");
  const lines = existsSync(path) ? read(path).split("\n") : [];
  const passed =
    session.status === 0 &&
    lines.includes(
      "ADE_E2E pass ADE-1206 clipboard picture in the attached Claude tab",
    ) &&
    lines.includes("ADE_E2E finished failures=0");
  console.log(
    "ADE-1206 " +
      label +
      " " +
      (passed ? "pass" : "fail") +
      " exit=" +
      (session.status ?? session.signal ?? "no-start") +
      " windowLog=" +
      (lines.length > 0),
  );
  return passed;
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
    const passed = round(shell, 1) ? 1 : 0;
    console.log(
      "ADE-1206 rounds: " + passed + " passed, " + (1 - passed) + " failed",
    );
    requireProof(passed === 1, "The Fedora picture paste scenario failed");
  } finally {
    try {
      rmSync(scratch, {
        recursive: true,
        force: true,
        maxRetries: 2,
        retryDelay: 100,
      });
    } catch (error) {
      console.error("ADE-1206 driver cleanup failed", scratch, error);
    }
  }
}

if (process.argv[2] === "prepare") prepare(process.argv[3]);
else if (process.argv[2] === "verify") verify(process.argv[3], process.argv[4]);
else run();
