// ADE-1206 proof, branch real/ade-1206-window-drop-x11 only. Runs in the e2e window as
// ADE_E2E_SCRIPT under Xvfb, with the product's own shell and page and a real test core.
//
// It opens the project attach-x11.sh registered, starts its one agent with the button on the
// overview (the stand-in Claude Code of ui/e2e-phone/fake-claude.mjs, as scripts/desktop-e2e.sh
// does), opens its terminal and tells the driver where the middle of that terminal is. The
// driver drags a real file there from another X11 client. The script reports the frame with its
// words while the file is held, and the line that says the attachment stands in the input line.
// It touches nothing of the drop itself: the product page does all of it.
(async () => {
  const internals = window.__TAURI_INTERNALS__;
  const call = (command, args) => internals.invoke(command, args);
  const log = (line) => call("e2e_log", { line: `drop-attach ${line}` });
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const project = "drop-fixture";
  const all = (selector, scope = document) => [
    ...scope.querySelectorAll(selector),
  ];
  const shown = (element) =>
    element instanceof Element && element.getClientRects().length > 0;
  const text = (element) => element?.textContent?.trim() ?? "";
  const words = (value) => value.replace(/\s+/g, "_").slice(0, 200) || "none";
  // A card that is not on the page yet has no buttons: its scope is null then.
  const button = (label, scope = document) =>
    all("button", scope ?? document.createElement("div")).find(
      (element) =>
        shown(element) &&
        (text(element) === label ||
          element.getAttribute("aria-label") === label),
    );
  async function until(label, probe, timeout = 30_000) {
    for (const end = Date.now() + timeout; ; await sleep(100)) {
      const value = probe();
      if (value) return value;
      if (Date.now() > end) throw new Error(`timed out waiting for ${label}`);
    }
  }
  async function press(label, scope) {
    const target = await until(`button «${label}»`, () => {
      const found = button(label, scope());
      return found &&
        !found.disabled &&
        found.getAttribute("aria-disabled") !== "true"
        ? found
        : null;
    });
    target.click();
  }
  const agent = () => document.querySelector(".single-agent");
  const header = () => agent()?.querySelector(".role-tab-header");
  const reported = () =>
    header()?.querySelector(".role-tab-state")?.getAttribute("data-state") ??
    "";

  let prompt;
  const watch = setInterval(() => {
    const frame = document.querySelector(".owner-attachment-drop");
    if (frame && !prompt) {
      prompt = text(frame);
      void log(`prompt text=${words(prompt)}`);
    }
  }, 50);

  try {
    const item = await until(
      "the project in the list",
      () =>
        all("#projects .project-item").find(
          (each) =>
            shown(each) &&
            text(each.querySelector(".project-item-name")) === project,
        ),
      60_000,
    );
    item.click();
    const open = await until("the agent's «Запустить агента»", () =>
      button("Запустить агента", agent()),
    );
    if (open.getAttribute("aria-expanded") !== "true") open.click();
    await press("Запустить Claude Code", agent);
    await until(
      "the agent waiting for its line",
      () => reported() === "waiting_input",
      60_000,
    );
    await press("Диалог", header);
    const region = await until("the agent's terminal", () => {
      const found = all(".project-terminals .role-view-terminal").find(shown);
      return found?.querySelector(
        '.terminal-screen[data-attachment="attached"]',
      )
        ? found
        : null;
    });
    await until("«Прикрепить файл» to work", () => {
      const attach = button("Прикрепить файл");
      return attach && !attach.disabled;
    });
    const box = region.getBoundingClientRect();
    await log(
      `ready x=${Math.round(box.left + box.width / 2)} y=${Math.round(box.top + box.height / 2)}` +
        ` region=${Math.round(box.width)}x${Math.round(box.height)}` +
        ` inner=${innerWidth}x${innerHeight} ratio=${devicePixelRatio}`,
    );
    const note = await call("e2e_wait", {
      name: "drop-done",
      timeoutMs: 120_000,
    }).then(
      (value) => `note:${String(value).trim()}`,
      (error) => `no-note:${String(error).slice(0, 80)}`,
    );
    await log(`driver ${note} prompt=${prompt ? "shown" : "never"}`);
    const strip = () => text(document.querySelector(".owner-attachments"));
    const inserted = await until(
      "the attachment in the input line",
      () => strip().includes("Вложение добавлено в строку ввода"),
      60_000,
    ).then(
      () => true,
      () => false,
    );
    await log(`strip text=${words(strip())}`);
    // The stand-in reports "running" once a line is sent: an Enter would show here.
    await sleep(1_500);
    const state =
      document
        .querySelector(".project-terminals .role-tab-state")
        ?.getAttribute("data-state") ?? "unread";
    await log(
      `verdict prompt=${prompt ? "shown" : "never"} state=${state} inserted=${inserted ? "yes" : "no"}`,
    );
    clearInterval(watch);
    await call("e2e_finish", {
      failures: prompt && inserted && state === "waiting_input" ? 0 : 1,
    });
  } catch (error) {
    clearInterval(watch);
    await log(`failed ${String(error).slice(0, 200)}`);
    await call("e2e_finish", { failures: 1 });
  }
})();
