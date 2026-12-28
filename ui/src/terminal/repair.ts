import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Terminal } from "@xterm/xterm";
import type { TerminalRenderer } from "./renderer";

export type RepairCheck = {
  oldCols: number;
  newCols: number;
  elapsedMs: number;
  renderBefore: number;
  late: boolean;
};

const LATE_SIZE_MS = 2000;
const REDRAW_MS = 200;
const CHECK_MS = 350;

export function lateSize(elapsedMs: number | undefined): boolean {
  return elapsedMs !== undefined && elapsedMs > LATE_SIZE_MS;
}

export function terminalRepair(
  terminal: Terminal,
  host: HTMLElement,
  options: {
    connected(): boolean;
    hasDrawn(): boolean;
    hasOutputBytes(): boolean;
    renderer(): TerminalRenderer | undefined;
    snapshot(check: RepairCheck): void;
  },
) {
  let renders = 0;
  let intersects = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let waitingForVisibility: RepairCheck | undefined;
  let due: RepairCheck | undefined;
  let finishReset: (() => void) | undefined;

  const visible = () => intersects && document.visibilityState === "visible";
  const connected = () => visible() && options.connected();
  const protectedView = () => {
    const { viewportY, baseY } = terminal.buffer.active;
    return terminal.hasSelection() || viewportY !== baseY;
  };
  function hasText(first: number, end: number) {
    const buffer = terminal.buffer.active;
    for (let row = first; row < end; row++) {
      if (buffer.getLine(row)?.translateToString(true).trim()) return true;
    }
    return false;
  }

  function log(
    check: RepairCheck,
    result: "repaired" | "not repaired" | "late size",
  ) {
    const renderer = options.renderer();
    if (!renderer || !isTauri()) return;
    void invoke("terminal_view_repair", {
      result,
      renderer,
      oldCols: check.oldCols,
      newCols: check.newCols,
      elapsedMs: Math.ceil(check.elapsedMs),
    }).catch(() => undefined);
  }

  function releaseReset() {
    const resume = finishReset;
    finishReset = undefined;
    resume?.();
  }

  function useSnapshot() {
    if ((!due && !finishReset) || protectedView()) return;
    releaseReset();
    if (!due || !connected()) return;
    const check = due;
    due = undefined;
    options.snapshot(check);
  }

  function cancel() {
    clearTimeout(timer);
    waitingForVisibility = undefined;
    due = undefined;
  }

  function look(check: RepairCheck) {
    if (!connected()) return;
    const beforeRedraw = renders;
    terminal.refresh(0, terminal.rows - 1);
    if (check.late) {
      due = check;
      useSnapshot();
      return;
    }
    timer = setTimeout(() => {
      if (!connected() || terminal.modes.synchronizedOutputMode) return;
      const buffer = terminal.buffer.active;
      if (
        buffer.type === "normal" &&
        options.hasOutputBytes() &&
        !options.hasDrawn() &&
        !hasText(0, buffer.length)
      ) {
        due = check;
        useSnapshot();
      } else if (
        beforeRedraw === check.renderBefore &&
        hasText(buffer.viewportY, buffer.viewportY + terminal.rows)
      ) {
        log(check, renders > beforeRedraw ? "repaired" : "not repaired");
      }
    }, CHECK_MS);
  }

  function schedule(check: RepairCheck) {
    cancel();
    if (visible()) timer = setTimeout(() => look(check), REDRAW_MS);
    else waitingForVisibility = check;
  }

  function visibilityChanged() {
    if (!visible()) cancel();
    else if (waitingForVisibility) schedule(waitingForVisibility);
  }

  const intersection = new IntersectionObserver(([entry]) => {
    const before = visible();
    intersects = entry?.isIntersecting ?? false;
    if (before !== visible()) visibilityChanged();
  });
  intersection.observe(host);
  document.addEventListener("visibilitychange", visibilityChanged);
  const scroll = terminal.onScroll(useSnapshot);
  const selection = terminal.onSelectionChange(useSnapshot);

  return {
    schedule,
    cancel,
    renderCount: () => renders,
    rendered: () => renders++,
    // A user can start selecting or scrolling after the request left the page.
    // Keep the snapshot at the head of the existing display queue until they finish.
    waitForReset() {
      if (protectedView()) {
        return new Promise<void>((resume) => {
          finishReset = resume;
        });
      }
    },
    releaseReset,
    completed(check: RepairCheck, attached: boolean) {
      if (check.late) log(check, "late size");
      else if (visible() && !attached) log(check, "not repaired");
      else if (
        connected() &&
        attached &&
        hasText(0, terminal.buffer.active.length)
      )
        log(check, "repaired");
    },
    dispose() {
      cancel();
      releaseReset();
      intersection.disconnect();
      document.removeEventListener("visibilitychange", visibilityChanged);
      scroll.dispose();
      selection.dispose();
    },
  };
}
