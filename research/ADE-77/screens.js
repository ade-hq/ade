(() => {
  const emit = (row) => window.webkit.messageHandlers.adeResearch.postMessage(JSON.stringify(row));
  const now = () => performance.now();
  const measurements = [];
  const pending = new Map();
  const callbacks = window.__TAURI_INTERNALS__.callbacks;
  const set = callbacks.set;
  const decode = new TextDecoder();

  function frame(value) {
    let data;
    if (typeof value === "string") data = Uint8Array.from(atob(value), (c) => c.charCodeAt(0));
    else if (value instanceof ArrayBuffer) data = new Uint8Array(value);
    else if (ArrayBuffer.isView(value) || Array.isArray(value)) data = new Uint8Array(value);
    if (data?.[0] !== 0) return null;
    return { json: JSON.parse(decode.decode(data.subarray(1))), bytes: data.length - 1 };
  }

  const fetch = window.fetch;
  window.fetch = function (url, init) {
    const command = String(url).split("/").at(-1);
    if (command === "core_send") {
      const request = frame(init.body);
      if (request?.json.t === "req") {
        pending.set(request.json.id, { op: request.json.op, send: now(), requestBytes: request.bytes });
      }
    }
    return fetch.call(this, url, init);
  };

  callbacks.set = function (id, handler) {
    return set.call(this, id, (value) => {
      if (value && typeof value === "object" && value.message) {
        const incoming = frame(value.message);
        if (incoming?.json.t === "res" && pending.has(incoming.json.id)) {
          const request = pending.get(incoming.json.id);
          pending.delete(incoming.json.id);
          const result = incoming.json.result;
          measurements.push({
            ...request,
            receive: now(),
            responseBytes: incoming.bytes,
            ok: incoming.json.ok,
            state: result?.state,
          });
        }
      }
      return handler(value);
    });
  };

  const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const raf = () => new Promise((resolve) => requestAnimationFrame(resolve));
  const matches = (selector) => [...document.querySelectorAll(selector)].filter((node) => node.getClientRects().length);
  const pick = (selector, label) => matches(selector).find((node) => label === undefined || node.textContent.trim() === label);
  async function until(predicate, label, limit = 4000) {
    const deadline = now() + limit;
    for (;;) {
      const result = predicate();
      if (result) return result;
      if (now() >= deadline) throw new Error(label);
      await pause(2);
    }
  }

  async function transition(screen, turn, control, target, settled = target) {
    const button = await until(control, screen + ": control");
    const begin = now();
    button.click();
    await until(target, screen + ": target");
    const dom = now() - begin;
    await raf();
    const firstFrame = now() - begin;
    await until(settled, screen + ": settled");
    const settledDom = now() - begin;
    await raf();
    const settledFrame = now() - begin;
    await pause(180);
    emit({
      kind: "transition", screen, turn, dom, firstFrame, settledDom, settledFrame,
      requests: measurements.filter((p) => p.send >= begin).map((p) => ({
        op: p.op, sendMs: p.send - begin, receiveMs: p.receive - begin,
        requestBytes: p.requestBytes, responseBytes: p.responseBytes, ok: p.ok, state: p.state,
      })),
    });
  }

  async function run() {
    const project = () => matches(".project-item").find((node) => node.querySelector(".project-item-name")?.textContent.trim() === "Песочница ADE");
    const tab = (id) => () => pick('[role=tab][id$="-tab-' + id + '"]');
    const selected = (id) => () => pick('[role=tab][aria-selected=true][id$="-tab-' + id + '"]');
    const settings = () => pick("[data-rail-end] .section-link");
    const list = () => pick("#projects .project-item");
    const projects = () => matches(".section-link").find((node) =>
      !new URL(node.href).searchParams.has("section"));
    const overviewReady = () => matches(".ov-ci").some((card) => !card.textContent.includes("Loading"));
    const nativeProjects = () => matches(".project-item").find((node) => node.querySelector(".project-item-name")?.textContent.trim() === "fixture-alpha");
    await until(nativeProjects, "Projects initial list", 12000);
    await raf();
    emit({ kind: "initial", at: now(), requests: [...measurements] });
    for (let turn = 1; turn <= 5; turn++) {
      if (turn > 1) {
        nativeProjects()?.click();
        await until(() => pick("#project-title", "fixture-alpha"), "switch fixture project");
        await pause(120);
      }
      await transition("Overview", turn, project, selected("overview"), overviewReady);
      if (project()) {
        await transition("Agents", turn, tab("agents"), selected("agents"), () => pick(".agent-row") || pick(".region-empty"));
      }
      await transition("Worktree", turn, tab("worktree"), selected("worktree"), () => pick(".core-worktree"));
      if (project()) {
        const terminal = () => matches(".project-terminals button[aria-pressed]").at(-1);
        if (terminal()) {
          await transition("Terminal", turn, terminal,
            () => terminal()?.getAttribute("aria-pressed") === "true", () => pick(".xterm-screen"));
        }
      }
      tab("overview")()?.click();
      await transition("Settings", turn, settings, () => pick(".settings"));
      await transition(
        "Accounts", turn,
        () => pick('[data-settings-section="accounts"]'),
        () => pick(".accounts"),
        () => pick(".accounts-install") && !pick(".accounts .core-progress"),
      );
      await transition("Projects", turn, projects, list);
    }
    emit({ kind: "complete" });
  }

  setTimeout(() => {
    void run().catch((error) => {
      emit({
        kind: "error",
        reason: error.message,
        counts: { projects: matches(".project-item").length, tabs: matches(".project-tab").length },
        requests: measurements.map(({ op, ok, state }) => ({ op, ok, state })),
      });
    });
  }, 0);
})();
