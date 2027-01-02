import type { Terminal } from "@xterm/xterm";

export const phoneReadyMarker = "ADE-1206 ready";
export const phoneProbeEvent = "ade-1263-terminal";
export const phoneProbeSample = "ade-1263-terminal-sample";

let nextView = 0;

export function probePhoneTerminal(terminal: Terminal, host: HTMLElement) {
  const view = ++nextView;
  let stream = 0;
  let intersection: {
    intersects: boolean;
    width: number;
    height: number;
    top: number;
  } | null = null;

  function record(stage: string, detail: object = {}) {
    document.dispatchEvent(
      new CustomEvent(phoneProbeEvent, {
        detail: { stage, view, stream, ...detail },
      }),
    );
  }

  function readRows() {
    const { active } = terminal.buffer;
    const viewportRows = [];
    const markerRows = [];
    for (let row = 0; row < active.length; row++) {
      const text = active.getLine(row)?.translateToString(true).trim() ?? "";
      const marker = text.includes(phoneReadyMarker);
      if (marker) markerRows.push(row);
      if (
        text &&
        row >= active.viewportY &&
        row < active.viewportY + terminal.rows
      )
        viewportRows.push({ row, chars: text.length, marker });
    }
    return {
      viewportRows,
      markerRows,
      base: active.baseY,
      top: active.viewportY,
    };
  }

  const screen = terminal.screenElement!;
  const panel = host.closest(".project-terminals");
  const header = panel?.querySelector(".terminal-head");
  const notice = () =>
    panel?.querySelector<HTMLElement>(".hook-status") ?? null;
  const observer = new IntersectionObserver((entries) => {
    const entry = entries.at(-1);
    if (!entry) return;
    intersection = {
      intersects: entry.isIntersecting,
      width: entry.intersectionRect.width,
      height: entry.intersectionRect.height,
      top: entry.boundingClientRect.top,
    };
    record("intersection", intersection);
  });
  observer.observe(screen);
  const headerObserver = new ResizeObserver((entries) => {
    const warning = notice();
    record("header-size", {
      height: entries[0]?.borderBoxSize[0]?.blockSize,
      noticeKind: warning?.dataset.hookStatus,
      noticeHeight: warning?.getBoundingClientRect().height,
      screenTop: screen.getBoundingClientRect().top,
    });
  });
  if (header) headerObserver.observe(header, { box: "border-box" });
  const terminalScroll = terminal.onScroll((top) =>
    record("xterm-scroll", { top }),
  );

  function tree() {
    const rows = Array.from(
      host.querySelectorAll(".xterm-accessibility-tree [role=listitem]"),
    );
    return {
      rows: rows.length,
      nonblank: rows.filter((row) => row.textContent?.trim()).length,
      marker: rows.findIndex((row) =>
        row.textContent?.includes(phoneReadyMarker),
      ),
    };
  }

  const treeElement = host.querySelector(".xterm-accessibility-tree");
  const mutations = new MutationObserver(() => record("tree", tree()));
  if (treeElement) {
    mutations.observe(treeElement, {
      childList: true,
      subtree: true,
      characterData: true,
    });
  }

  function sample() {
    const bounds = (element: Element | null) => {
      if (!element) return null;
      const { x, y, width, height } = element.getBoundingClientRect();
      return { x, y, width, height };
    };
    const warning = notice();
    const screenWrapper = host.closest<HTMLElement>(".terminal-screen");
    const ancestorScroll = [];
    for (
      let ancestor = screen.parentElement;
      ancestor;
      ancestor = ancestor.parentElement
    ) {
      ancestorScroll.push(ancestor.scrollTop);
    }
    record("sample", {
      intersection,
      viewport: { width: innerWidth, height: innerHeight },
      visibility: document.visibilityState,
      canvas: bounds(screen),
      status: screenWrapper?.dataset.attachment,
      grid: { cols: terminal.cols, rows: terminal.rows },
      renderer: screenWrapper?.dataset.renderer,
      notice: warning
        ? { kind: warning.dataset.hookStatus, bounds: bounds(warning) }
        : null,
      header: bounds(panel?.querySelector(".terminal-head") ?? null),
      attachments: bounds(panel?.querySelector(".owner-attachments") ?? null),
      pageScroll: scrollY,
      ancestorScroll,
      tree: tree(),
      ...readRows(),
    });
  }
  document.addEventListener(phoneProbeSample, sample);
  record("mount", { tree: tree() });

  return {
    record,
    readRows,
    replace(reason: object) {
      const previous = stream++;
      record("replace", { previous, ...reason });
      return stream;
    },
    dispose() {
      record("dispose");
      document.removeEventListener(phoneProbeSample, sample);
      observer.disconnect();
      headerObserver.disconnect();
      mutations.disconnect();
      terminalScroll.dispose();
    },
  };
}
