// ADE-1206 probe, branch real/ade-1206-native-drop only. Runs in the e2e window as ADE_E2E_SCRIPT.
//
// It listens for drag events on the page and reports each through e2e_log, so the shell's output
// holds the page's lines beside the shell's own "native-drop" lines. A listener that wants a drop
// has to refuse the default of dragenter and dragover, as a product handler would; without that
// the page gets no drop at all and the probe would show nothing about the webview.
//
// Order: "ready", then the driver drags a real file onto the window and writes the note
// "drop-done"; after it the page dispatches a drop of its own, marked phase=synthetic, and ends.
// A synthetic line has trusted=false and is never proof of a native drop.
(async () => {
  const internals = window.__TAURI_INTERNALS__;
  const call = (command, args) => internals.invoke(command, args);
  const log = (line) => call("e2e_log", { line: `drop-probe ${line}` });
  let phase = "native";
  let overs = 0;
  const pending = [];

  const hex = (buffer) =>
    [...new Uint8Array(buffer)].map((byte) => byte.toString(16).padStart(2, "0")).join("");
  const describe = async (file) => {
    let hash = "unavailable";
    try {
      hash = hex(await crypto.subtle.digest("SHA-256", await file.arrayBuffer()));
    } catch (error) {
      hash = `failed:${String(error).replace(/\s+/g, "_").slice(0, 60)}`;
    }
    return ` name=${file.name} size=${file.size} sha256=${hash}`;
  };
  const under = (event) => {
    const element = document.elementFromPoint(event.clientX, event.clientY);
    if (!element) return "none";
    const classes = typeof element.className === "string" ? element.className : "";
    return `${element.tagName.toLowerCase()}.${classes.trim().split(/\s+/).slice(0, 2).join(".")}`;
  };
  const report = (event) => {
    if (event.type === "dragover" && ++overs > 3) {
      event.preventDefault();
      return;
    }
    const transfer = event.dataTransfer;
    const files = transfer ? [...transfer.files] : [];
    const head =
      `dom phase=${phase} kind=${event.type} trusted=${event.isTrusted}` +
      ` x=${event.clientX} y=${event.clientY} under=${under(event)}` +
      ` types=${transfer ? [...transfer.types].join(",") || "none" : "no-transfer"}` +
      ` items=${transfer ? transfer.items.length : 0} files=${files.length}`;
    if (event.type !== "dragleave") event.preventDefault();
    // The files of a drop are read at once: the transfer is empty after the handler returns.
    pending.push(
      Promise.all(event.type === "drop" ? files.map(describe) : []).then((described) =>
        log(head + described.join("")),
      ),
    );
  };
  for (const kind of ["dragenter", "dragover", "drop", "dragleave"]) {
    window.addEventListener(kind, report, true);
  }

  try {
    await log(
      `ready inner=${innerWidth}x${innerHeight} ratio=${devicePixelRatio}` +
        ` agent=${navigator.userAgent.replace(/\s+/g, "_")}`,
    );
    const note = await call("e2e_wait", { name: "drop-done", timeoutMs: 120_000 }).then(
      (text) => `note:${String(text).trim()}`,
      (error) => `no-note:${String(error).slice(0, 80)}`,
    );
    await Promise.all(pending);
    await log(`native-phase-over ${note}`);

    phase = "synthetic";
    overs = 0;
    const transfer = new DataTransfer();
    transfer.items.add(new File([new Uint8Array([1, 2, 3, 4])], "synthetic.bin"));
    const target = document.elementFromPoint(innerWidth / 2, innerHeight / 2) ?? document.body;
    for (const kind of ["dragenter", "dragover", "drop"]) {
      target.dispatchEvent(
        new DragEvent(kind, {
          bubbles: true,
          cancelable: true,
          clientX: innerWidth / 2,
          clientY: innerHeight / 2,
          dataTransfer: transfer,
        }),
      );
    }
    await Promise.all(pending);
    // Time for a native line to show up, if a page's own event could ever cause one.
    await new Promise((resolve) => setTimeout(resolve, 1_000));
    await log("synthetic-phase-over");
    await call("e2e_finish", { failures: 0 });
  } catch (error) {
    await log(`failed ${String(error).slice(0, 200)}`);
    await call("e2e_finish", { failures: 1 });
  }
})();
