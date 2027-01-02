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

// These edits live only in the runner's scratch build. Emit booleans, MIME
// types and state labels, never a file name, path or clipboard contents.
function instrumentView(source) {
  source = instrumentLifecycle(source);
  const from =
    '      if (!props.agentRuns || clipboard?.getData("text/plain")) return;';
  const to = "      // Older WebKitGTK hides pictures.";
  const original = source.slice(point(source, from), point(source, to));
  const report = `      const agentRuns = Boolean(props.agentRuns);
      const text = agentRuns && Boolean(clipboard?.getData("text/plain"));
      const trace = { agentRuns, platform, text, fromKey };
      if (!agentRuns || text) {
        document.dispatchEvent(new CustomEvent("ade-paste-trace", {
          detail: { stage: "onPaste", ...trace, earlyReturn: true },
        }));
        return;
      }
`;
  const after = `      document.dispatchEvent(new CustomEvent("ade-paste-trace", {
        detail: { stage: "onPaste", ...trace, files: files.length,
          types: files.map((file) => file.type), attached: Boolean(attached) },
      }));
`;
  source = replace(
    source,
    from,
    to,
    report + original.slice(from.length + 1) + after,
  );
  return substitute(
    source,
    `            () =>
              current() &&
              stream === attachment &&
              status() === "attached" &&
              !ended(),`,
    `            () => {
              const panelCurrent = current();
              const sameStream = panelCurrent && stream === attachment;
              const attached = sameStream && status() === "attached";
              const live = attached && !ended();
              document.dispatchEvent(new CustomEvent("ade-paste-trace", {
                detail: { stage: "viewCurrent", panelCurrent, sameStream, attached, live },
              }));
              return live;
            },`,
  );
}

// The driver starts listening after the tab opens. Keep the earlier lifecycle
// decisions in memory until its existing snapshot, with local ordinals only.
function instrumentLifecycle(source) {
  const entry = "export function TerminalView(props: {";
  source = substitute(
    source,
    entry,
    `const lifecycle: object[] = [];
let viewCount = 0;
document.addEventListener("ade-paste-snapshot", () => {
  document.dispatchEvent(new CustomEvent("ade-paste-trace", {
    detail: { stage: "lifecycle", events: lifecycle },
  }));
});

` + entry,
  );
  const start = "  let attachment: TerminalAttachment | undefined;";
  source = substitute(
    source,
    start,
    start +
      `
  const view = ++viewCount;
  let revision = 0;
  let last: { emulator: ReturnType<typeof mounted>; id: string; generation: number | undefined; repair: number } | undefined;
  const record = (event: string, flags: object = {}) =>
    lifecycle.push({ view, revision, event, ...flags });
  record("view");
`,
  );
  source = substitute(
    source,
    "    setMounted({ terminal, scheduleFit, repair });",
    `    record("mount");
    setMounted({ terminal, scheduleFit, repair });`,
  );
  source = substitute(
    source,
    "      attachment = undefined;",
    `      record("dispose");
      attachment = undefined;`,
  );
  source = substitute(
    source,
    "        pendingRepair = check;",
    `        record("repair", { late: check.late, missedRedraw: Boolean(check.missedRedraw) });
        pendingRepair = check;`,
  );
  source = substitute(
    source,
    `    ([emulator, id]) => {
      if (!emulator) return;`,
    `    ([emulator, id, generation, repairNumber]) => {
      if (!emulator) return;
      ++revision;
      record("replace", {
        initial: !last, replacing: Boolean(attachment),
        mountChanged: Boolean(last && last.emulator !== emulator),
        terminalChanged: Boolean(last && last.id !== id),
        generationChanged: Boolean(last && last.generation !== generation),
        repairChanged: Boolean(last && last.repair !== repairNumber),
      });
      last = { emulator, id, generation, repair: repairNumber };`,
  );
  source = substitute(
    source,
    "          setStatus(state);",
    `          record("status", { previous, state });
          setStatus(state);`,
  );
  source = substitute(
    source,
    `    (ready) => {
      const stream = attachment;
      if (!ready || !stream) return;`,
    `    (ready) => {
      const stream = attachment;
      record("registration", { ready, stream: Boolean(stream) });
      if (!ready || !stream) return;
      const captured = revision;`,
  );
  source = substitute(
    source,
    `        (uploadId, index, generation, pathOnly, automatic, current, writing) =>
          stream.insertFile(`,
    `        (uploadId, index, generation, pathOnly, automatic, current, writing) => {
          record("call", { captured, sameStream: stream === attachment,
            attached: status() === "attached", ended: ended() });
          return stream.insertFile(`,
  );
  return substitute(
    source,
    `            writing,
          ),
      );
      if (release) onCleanup(release);`,
    `            writing,
          );
        },
      );
      if (release) onCleanup(() => {
        record("release", { captured });
        release();
      });`,
  );
}

function instrumentInsert(source) {
  const start = "  function canInsert(current: Selection, state: RowState)";
  const end = "  const pathOnly =";
  source = replace(
    source,
    start,
    end,
    `  function canInsert(current: Selection, state: RowState, stage?: string) {
    const present = !state.removed;
    const published = present && state.published;
    const insert = published && props.insert;
    const same = insert && sameTarget(current.target, target());
    const permittedClient = same && permitted() === published.client;
    if (stage) document.dispatchEvent(new CustomEvent("ade-paste-trace", {
      detail: { stage, present, published: Boolean(published), insert: Boolean(insert),
        sameTarget: Boolean(same), permittedClient: Boolean(permittedClient) },
    }));
    return permittedClient;
  }

`,
  );
  source = replace(
    source,
    "    if (\n      !send ||\n      !published ||",
    "    panel.update({ inserting: true });",
    `    const inSelection = Boolean(current?.rows.includes(item));
    const idle = !inserting;
    const transferAllowed = automatic || !transferring;
    const allowed = Boolean(send && published && current && inSelection &&
      idle && transferAllowed && canInsert(current, state, "canInsert"));
    document.dispatchEvent(new CustomEvent("ade-paste-trace", {
      detail: { stage: "insert", automatic, send: Boolean(send), published: Boolean(published),
        inSelection, idle, transferAllowed, allowed },
    }));
    if (!allowed || !send || !published || !current) return;
`,
  );
  source = substitute(
    source,
    `        () =>
          Boolean(
            canInsert(current, item.current()) &&
            (!automatic || current.autoInsert),
          ),`,
    `        () => {
          const allowed = Boolean(canInsert(current, item.current(), "canInsertCurrent"));
          const autoInsert = !automatic || current.autoInsert;
          document.dispatchEvent(new CustomEvent("ade-paste-trace", {
            detail: { stage: "panelCurrent", allowed, autoInsert },
          }));
          return allowed && autoInsert;
        },`,
  );
  return substitute(
    source,
    "      if (inserted) {",
    `      document.dispatchEvent(new CustomEvent("ade-paste-trace", {
        detail: { stage: "sendResult", inserted },
      }));
      if (inserted) {`,
  );
}

function instrumentStream(source) {
  source = replace(
    source,
    "    const target = this.writable();\n    return this.writer.afterInput",
    "      writing();",
    `    const target = this.writable("beforeInput");
    return this.writer.afterInput(async () => {
      const stillCurrent = current();
      const after = this.writable("afterInput");
      const sameWritable = target === after;
      const generationMatches = target?.generation === generation;
      document.dispatchEvent(new CustomEvent("ade-paste-trace", {
        detail: { stage: "insertFile", current: stillCurrent, target: Boolean(target),
          after: Boolean(after), sameWritable, generationMatches },
      }));
      if (!stillCurrent || !target || !sameWritable || !generationMatches) return false;
`,
  );
  source = substitute(
    source,
    "  private writable() {",
    '  private writable(stage?: "beforeInput" | "afterInput") {',
  );
  source = substitute(
    source,
    "    return active &&\n      !active.ended &&",
    "    const writable = active &&\n      !active.ended &&",
  );
  return substitute(
    source,
    "      ? active\n      : undefined;\n  }\n}",
    `      ? active
      : undefined;
    if (stage) {
      const server = active?.server;
      const starting = server?.state === "starting";
      const running = server?.state === "running";
      const generationMatches = Boolean(active && active.generation === active.server.generation);
      const newerGeneration = Boolean(active && active.generation > active.server.generation);
      const started = Boolean(active?.started);
      document.dispatchEvent(new CustomEvent("ade-paste-trace", {
        detail: { stage, active: Boolean(active), ended: Boolean(active?.ended),
          seqKnown: seq !== undefined, seq: seq ?? null, seqHead: server?.seq_head ?? null,
          caughtUp: Boolean(active && seq !== undefined && seq >= active.server.seq_head),
          control: server?.mode === "control", starting, running, started,
          generationMatches, newerGeneration,
          stateAllowed: starting ? started && generationMatches : running || newerGeneration,
          writable: Boolean(writable) },
      }));
    }
    return writable;
  }
}`,
  );
}

function instrumentPanel(source) {
  source = instrumentInsert(source);
  const start = "    if (!current || !client || !props.insert) return false;";
  const end = "    choosing = undefined;\n    setMenu(false);";
  const trace = `    const ready = { target: Boolean(current), client: Boolean(client), insert: Boolean(props.insert) };
    const report = (canChoose: boolean | null, result: boolean) => {
      document.dispatchEvent(new CustomEvent("ade-paste-trace", {
        detail: { stage: "pastePictures", ...ready, canChoose, result },
      }));
      return result;
    };
    if (!current || !client || !props.insert) return report(null, false);
    if (!canChoose(panel.current(), (item) => item.current())) return report(false, true);
`;
  source = replace(source, start, end, trace);
  const success =
    "    return true;\n  }\n\n  function selected(input: HTMLInputElement)";
  point(source, success);
  source = source.replace(
    success,
    success.replace("return true;", "return report(true, true);"),
  );
  const marker = "  const stopPaste = props.onPasteReady?.(pastePictures);";
  const at = point(source, marker);
  const snapshot = `  const snapshot = () => {
    const state = panel.current();
    document.dispatchEvent(new CustomEvent("ade-paste-trace", {
      detail: {
        stage: "panel",
        transferring: state.transferring,
        inserting: state.inserting,
        notice: notice() ?? null,
        feedback: state.feedback?.notice ?? null,
        autoInsert: state.selection?.autoInsert ?? null,
        uploaded: Boolean(state.selection?.upload),
        rows: state.selection?.rows.map((item) => {
          const row = item.current();
          return { notice: row.notice ?? null, progress: row.progress,
            prepared: Boolean(row.file), preview: Boolean(row.preview),
            published: Boolean(row.published), writing: row.writing, removed: row.removed };
        }) ?? [],
      },
    }));
  };
  document.addEventListener("ade-paste-snapshot", snapshot);
  onCleanup(() => document.removeEventListener("ade-paste-snapshot", snapshot));

`;
  return source.slice(0, at) + snapshot + source.slice(at);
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
      {
        stdio: "inherit",
      },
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
      const trace = [];
      let dispatched;
      document.addEventListener("ade-paste-trace", (event) => trace.push(event.detail));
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

      try {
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
      } finally {
        document.dispatchEvent(new Event("ade-paste-snapshot"));
        await log("ADE-1206 diagnostic " + JSON.stringify({
          defaultPrevented: dispatched?.defaultPrevented ?? null,
          fileCount: pastes[0]?.files.length ?? 0,
          itemCount: pastes[0]?.items.length ?? 0,
          trace,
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
    let passed = 0;
    for (let number = 1; number <= 20; number++) {
      if (round(shell, number)) passed++;
    }
    console.log(
      "ADE-1206 rounds: " + passed + " passed, " + (20 - passed) + " failed",
    );
    requireProof(passed === 20, "The Fedora picture paste scenario failed");
  } finally {
    rmSync(scratch, { recursive: true, force: true });
  }
}

if (process.argv[2] === "prepare") prepare(process.argv[3]);
else if (process.argv[2] === "verify") verify(process.argv[3], process.argv[4]);
else run();
