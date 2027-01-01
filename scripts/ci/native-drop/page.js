// ADE-1206 proof, branch real/ade-1206-window-drop-x11 only. Runs in the e2e window as
// ADE_E2E_SCRIPT, on macOS and Windows, with the product's own shell and no agent.
//
// It takes the window's drop channel (window_watch_drops), so the product page hears nothing in
// this run, and lays a grid of 40px cells over the page. The driver drags a real file onto the
// window, then clicks at the very point it let go at. The click tells where that point is for the
// web view itself; the shell's drop has to name the same point and the same cell. Nothing is
// claimed: no file is read.
(async () => {
  const internals = window.__TAURI_INTERNALS__;
  const call = (command, args) => internals.invoke(command, args);
  const log = (line) => call("e2e_log", { line: `drop-position ${line}` });
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const size = 40;
  const grid = document.createElement("div");
  grid.style.cssText =
    "position:fixed;inset:0;z-index:2147483647;overflow:hidden";
  for (let row = 0; row * size < innerHeight; row++) {
    for (let column = 0; column * size < innerWidth; column++) {
      const cell = document.createElement("div");
      cell.dataset.cell = `${column},${row}`;
      cell.style.cssText =
        `position:absolute;left:${column * size}px;top:${row * size}px;` +
        `width:${size}px;height:${size}px;outline:1px solid rgba(128,128,128,0.4)`;
      grid.append(cell);
    }
  }
  const cellOf = (element) =>
    element instanceof HTMLElement && element.dataset.cell
      ? element.dataset.cell
      : "none";
  let overs = 0;
  let drop;
  let click;

  try {
    document.body.append(grid);
    const channel = internals.transformCallback((raw) => {
      const signal =
        raw && typeof raw === "object" && "message" in raw ? raw.message : raw;
      if (!signal || typeof signal !== "object") return;
      if (signal.kind === "over") overs += 1;
      if (signal.kind === "drop") {
        drop = {
          x: signal.x,
          y: signal.y,
          count: signal.count,
          under: cellOf(document.elementFromPoint(signal.x, signal.y)),
        };
      }
    });
    await call("window_watch_drops", { channel: `__CHANNEL__:${channel}` });
    window.addEventListener(
      "mousedown",
      (event) => {
        if (drop)
          click = {
            x: event.clientX,
            y: event.clientY,
            under: cellOf(event.target),
          };
      },
      true,
    );
    await log(
      `ready inner=${innerWidth}x${innerHeight} ratio=${devicePixelRatio}`,
    );
    const note = await call("e2e_wait", {
      name: "drop-done",
      timeoutMs: 120_000,
    }).then(
      (text) => `note:${String(text).trim()}`,
      (error) => `no-note:${String(error).slice(0, 80)}`,
    );
    for (let i = 0; i < 50 && !(drop && click); i++) await sleep(100);
    await log(`driver ${note} overs=${overs}`);
    await log(
      drop
        ? `drop x=${drop.x} y=${drop.y} count=${drop.count} under=${drop.under}`
        : "drop none",
    );
    await log(
      click
        ? `click x=${click.x} y=${click.y} under=${click.under}`
        : "click none",
    );
    const dx = drop && click ? drop.x - click.x : NaN;
    const dy = drop && click ? drop.y - click.y : NaN;
    const same =
      Boolean(drop && click) &&
      Math.abs(dx) <= 2 &&
      Math.abs(dy) <= 2 &&
      drop.under !== "none" &&
      drop.under === click.under;
    await log(
      `verdict position=${same ? "match" : drop && click ? "differs" : "unknown"}` +
        ` dx=${dx} dy=${dy} ratio=${devicePixelRatio}`,
    );
    await call("e2e_finish", { failures: same ? 0 : 1 });
  } catch (error) {
    await log(`failed ${String(error).slice(0, 200)}`);
    await call("e2e_finish", { failures: 1 });
  }
})();
