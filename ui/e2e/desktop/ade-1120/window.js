(async () => {
  const invoke = (command, args) =>
    window.__TAURI_INTERNALS__.invoke(command, args);
  const log = (record) => invoke("e2e_log", { line: "ADE-1120 " + record });
  const note = (name, text = "") => invoke("e2e_note", { name, text });
  const waitNote = (name) => invoke("e2e_wait", { name, timeoutMs: 20000 });
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const all = (selector) => Array.from(document.querySelectorAll(selector));
  const visible = (element) => element?.getClientRects().length > 0;
  const text = (element) => element?.textContent?.trim();
  const find = (selector, label) =>
    all(selector).find(
      (element) =>
        visible(element) &&
        (text(element) === label ||
          element.getAttribute("aria-label") === label),
    );
  async function waitFor(label, condition, timeout = 20000) {
    const deadline = performance.now() + timeout;
    do {
      const found = condition();
      if (found) return found;
      await sleep(30);
    } while (performance.now() < deadline);
    throw Error("Timed out waiting for " + label);
  }
  async function click(label) {
    (
      await waitFor(label, () => {
        const button = find("button", label);
        return button && !button.disabled && button;
      })
    ).click();
  }

  let ack = null;
  window.addEventListener("ade-1120-ack", (event) => {
    ack = { ...event.detail, at: Date.now() };
  });
  const screen = () => all(".terminal-screen").find(visible);
  const host = () => screen()?.querySelector(".terminal-mount");
  const terminal = () => host()?.ade1120;
  const input = () => screen()?.querySelector("textarea.xterm-helper-textarea");
  const attached = () => screen()?.dataset.attachment === "attached";
  function paste(line) {
    const data = new DataTransfer();
    data.setData("text/plain", line);
    input().dispatchEvent(
      new ClipboardEvent("paste", { clipboardData: data, bubbles: true }),
    );
  }
  function key(name, code, number, control = false) {
    const event = new KeyboardEvent("keydown", {
      key: name,
      code,
      ctrlKey: control,
      cancelable: true,
      bubbles: true,
    });
    Object.defineProperty(event, "keyCode", { value: number });
    input().dispatchEvent(event);
  }
  function fit(cols) {
    if (!terminal()?.fitColumns(cols))
      throw Error("Could not fit probe viewport to " + cols + " columns");
  }
  async function createAgent(mode) {
    await click("Новый терминал");
    await waitFor(
      "shell attached and renderer selected",
      () => attached() && input() && terminal() && screen().dataset.renderer,
    );
    fit(290);
    input().focus();
    // A newly opened view must claim the size before the real PTY is resized.
    host().dispatchEvent(new MouseEvent("mousedown", { bubbles: true }));
    await waitFor(
      "the initial 290-column grid",
      () => terminal()?.read().cols === 290,
    );
    paste(window.ADE_1120_AGENT_COMMAND + " " + mode);
    key("Enter", "Enter", 13);
    await waitFor(
      "the stand-in's first frame",
      () =>
        terminal()?.read().tick !== null &&
        terminal()?.read().tick !== undefined,
    );
  }

  async function snapshot(scene, label, epoch) {
    const node = screen();
    const current = terminal();
    const box = host()?.querySelector(".xterm-screen")?.getBoundingClientRect();
    const record = {
      scene,
      label,
      epoch,
      at: Date.now(),
      status: node?.dataset.attachment ?? "hidden",
      renderer: node?.dataset.renderer,
      requested: node?.dataset.cols,
      ack,
      buffer: current?.read(),
      rendered: current?.rendered,
      parsed: current?.parsed,
      parsedBytes: current?.parsedBytes,
      renders: current?.renders,
      rect: box ? [box.x, box.y, devicePixelRatio] : null,
    };
    const name = scene + "-" + label;
    // Record the observation even if capture fails.
    await log("SAMPLE " + JSON.stringify(record));
    try {
      if ((await invoke("e2e_shot", { name })) !== true)
        throw Error("Screenshot helper unavailable");
    } catch (error) {
      await log("PICTURE " + name + " " + String(error));
    }
  }

  async function samples(scene, epoch) {
    for (const seconds of [1, 5, 30, 60]) {
      await sleep(Math.max(0, epoch + seconds * 1000 - Date.now()));
      await snapshot(scene, seconds + "s", epoch);
    }
  }

  async function standingDraft() {
    const scene = "wide-draft";
    await createAgent("idle");
    const wideAck = ack;
    // Reattach the already wide PTY. Capture the first paste while the page
    // still reports attachment in progress and does not yet accept live input.
    await click("Отключить");
    await waitFor(
      "the detached agent",
      () => screen()?.dataset.attachment === "detached",
    );
    let queued = false;
    const observed = new MutationObserver(() => {
      if (!queued && screen()?.dataset.attachment === "attaching" && input()) {
        queued = true;
        paste("first paste");
      }
    });
    observed.observe(document.body, {
      attributes: true,
      childList: true,
      subtree: true,
      attributeFilter: ["data-attachment"],
    });
    try {
      await click("Подключить");
      await waitFor(
        "the reattached wide PTY",
        () =>
          attached() &&
          ack?.stream !== wideAck?.stream &&
          terminal()?.read().cols === 290,
      );
    } finally {
      observed.disconnect();
    }
    if (!queued) throw Error("The first paste missed attachment");
    paste("second paste");
    const counters = () => terminal()?.read().input;
    await waitFor("both initial pastes", () => counters()?.pastes === 2);
    for (let i = 0; i < 3; i++) key("u", "KeyU", 85, true);
    await waitFor("three Ctrl+U on the PTY", () => counters()?.clears === 3);
    // Width changes alone. Leave six wrapped rows below the stand-in's
    // input viewport when the live PTY reaches 64 columns.
    const wrappedRows = Math.max(1, terminal().read().rows - 4) + 6;
    const firstRows = Math.ceil(wrappedRows / 2);
    const first = "Draft long input ".repeat(wrappedRows * 4);
    const second = "Draft second line ".repeat(wrappedRows * 4);
    const draft =
      first.slice(0, firstRows * 64 - 4) +
      "\n" +
      second.slice(0, (wrappedRows - firstRows) * 64 - 4);
    paste(draft);
    await waitFor(
      "the long draft standing at 290 columns",
      () => counters()?.draft === draft.length,
    );
    await snapshot(scene, "wide", Date.now());
    await note("delay-resize");
    const requested = Date.now();
    fit(64);
    await waitFor(
      "the delayed 64-column resize",
      () => terminal()?.read().cols === 64,
      23000,
    );
    const epoch = Date.now();
    await log(
      "RESIZED " + scene + " request_to_grid_ms=" + (epoch - requested),
    );
    await samples(scene, epoch);
  }

  async function locked(scene, attaching) {
    await createAgent("steady");
    const previous = ack;
    if (attaching) {
      await click("Отключить");
      await waitFor(
        "the detached agent",
        () => screen()?.dataset.attachment === "detached",
      );
      ack = null;
    }
    await snapshot(scene, "before", Date.now());
    await note(scene + "-hold");
    await waitNote(scene + "-held");
    const epoch = Date.now();
    if (attaching) await click("Подключить");
    else fit(64);
    await samples(scene, epoch);
    const holdMs = await waitNote(scene + "-released");
    await log(
      "LOCK " +
        scene +
        " held_ms=" +
        holdMs +
        " previous_stream=" +
        previous?.stream,
    );
  }

  let failures = 0;
  try {
    await waitFor(
      "the project list and core",
      () =>
        visible(document.getElementById("projects")) &&
        !document.querySelector("[data-core]"),
      30000,
    );
    await click("Добавить alpha в adehq");
    (
      await waitFor("the scratch project", () =>
        all("#projects .project-item").find(
          (item) =>
            visible(item) &&
            text(item.querySelector(".project-item-name")) === "alpha",
        ),
      )
    ).click();
    (
      await waitFor("the terminal tab", () => find('[role="tab"]', "Терминалы"))
    ).click();
    for (const [scene, run] of [
      ["wide-draft", standingDraft],
      ["attach-locked", () => locked("attach-locked", true)],
      ["resize-locked", () => locked("resize-locked", false)],
    ]) {
      await log("BEGIN " + scene);
      try {
        await run();
        await log("END " + scene);
      } catch (error) {
        failures++;
        await log("FAILED " + scene + " " + String(error));
        await snapshot(scene, "failed", Date.now());
      }
      try {
        await click("Завершить терминал");
      } catch (error) {
        failures++;
        await log("CLEANUP " + scene + " " + String(error));
      }
    }
  } catch (error) {
    failures++;
    await log("START FAILED " + String(error));
  } finally {
    await invoke("e2e_finish", { failures });
  }
})();
