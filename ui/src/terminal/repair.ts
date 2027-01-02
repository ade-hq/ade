import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Terminal } from "@xterm/xterm";
import { isRendered } from "../format";
import type { TerminalRenderer } from "./renderer";

export type RepairCheck = {
  oldCols: number;
  newCols: number;
  elapsedMs: number;
  renderBefore: number;
  late: boolean;
  missedRedraw?: true;
};

const LATE_SIZE_MS = 2000;
const REDRAW_MS = 200;
const CHECK_MS = 350;
const RESET_WAIT_MS = 30_000;

export function lateSize(elapsedMs: number | undefined): boolean {
  return elapsedMs !== undefined && elapsedMs > LATE_SIZE_MS;
}

/** Only needed if a received snapshot has to apply while the reader is scrolled up. */
export function rememberRepairScroll(
  terminal: Terminal,
): (() => void) | undefined {
  const before = terminal.buffer.active;
  const top = before.viewportY;
  if (before.type !== "normal" || top === before.baseY) return;
  const visible = Array.from({ length: terminal.rows }, (_, offset) =>
    before.getLine(top + offset)?.translateToString(true),
  );
  return () => {
    const after = terminal.buffer.active;
    if (after.type !== "normal") return;
    let row = Math.min(top, after.baseY);
    const matches = (start: number) =>
      visible.every(
        (text, offset) =>
          after.getLine(start + offset)?.translateToString(true) === text,
      );
    if (!matches(row)) {
      for (let start = 0; start <= after.baseY; start++) {
        if (!matches(start)) continue;
        row = start;
        break;
      }
    }
    terminal.scrollToLine(row);
  };
}

export function terminalRepair(
  terminal: Terminal,
  host: HTMLElement,
  options: {
    connected(): boolean;
    hasDrawn(): boolean;
    hasOutputBytes(): boolean;
    renderer(): TerminalRenderer | undefined;
    diagnostic?(stage: string, check: RepairCheck): void;
    snapshot(check: RepairCheck): void;
  },
) {
  let renders = 0;
  let intersects = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let nextLook: { delay: number; run: () => void } | undefined;
  let due: RepairCheck | undefined;
  let finishReset: (() => void) | undefined;
  let resetTimeout: ReturnType<typeof setTimeout> | undefined;

  const visible = () =>
    intersects && document.visibilityState === "visible" && isRendered(host);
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
    clearTimeout(resetTimeout);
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
    timer = undefined;
    nextLook = undefined;
    due = undefined;
  }

  function look(check: RepairCheck) {
    const ready = connected();
    options.diagnostic?.(ready ? "repair-check" : "repair-hidden", check);
    if (!ready) return;
    const beforeRedraw = renders;
    terminal.refresh(0, terminal.rows - 1);
    if (check.late) {
      due = check;
      useSnapshot();
      return;
    }
    queueLook(CHECK_MS, () => {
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
        if (renders > beforeRedraw) log(check, "repaired");
        else {
          due = { ...check, missedRedraw: true };
          useSnapshot();
        }
      }
    });
  }

  function schedule(check: RepairCheck) {
    options.diagnostic?.("repair-scheduled", check);
    cancel();
    queueLook(REDRAW_MS, () => look(check));
  }

  function queueLook(delay: number, run: () => void) {
    nextLook = { delay, run };
    visibilityChanged();
  }

  function visibilityChanged() {
    if (!visible()) {
      clearTimeout(timer);
      timer = undefined;
      return;
    }
    if (timer !== undefined) return;
    const look = nextLook;
    if (!look) {
      useSnapshot();
      return;
    }
    timer = setTimeout(() => {
      timer = undefined;
      if (!visible()) return;
      nextLook = undefined;
      look.run();
    }, look.delay);
  }

  const intersection = new IntersectionObserver((entries) => {
    intersects = entries.at(-1)?.isIntersecting ?? false;
    visibilityChanged();
  });
  intersection.observe(host);
  document.addEventListener("visibilitychange", visibilityChanged);
  const scroll = terminal.onScroll(useSnapshot);
  const selection = terminal.onSelectionChange(useSnapshot);

  return {
    schedule,
    cancel,
    visibilityChanged,
    renderCount: () => renders,
    rendered() {
      renders++;
      if (nextLook && timer === undefined) visibilityChanged();
    },
    // A user can start selecting or scrolling after the request left the page.
    // Keep the snapshot at the head of the existing display queue until they finish.
    waitForReset() {
      if (protectedView()) {
        return new Promise<void>((resume) => {
          finishReset = resume;
          resetTimeout = setTimeout(releaseReset, RESET_WAIT_MS);
        });
      }
    },
    releaseReset,
    completed(check: RepairCheck, attached: boolean) {
      if (!attached) {
        if (visible()) log(check, "not repaired");
      } else if (check.late) log(check, "late size");
      else if (visible() && hasText(0, terminal.buffer.active.length)) {
        if (!check.missedRedraw || renders > check.renderBefore) {
          log(check, "repaired");
        } else {
          queueLook(CHECK_MS, () => {
            if (connected())
              log(
                check,
                renders > check.renderBefore ? "repaired" : "not repaired",
              );
          });
        }
      }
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
