// The desktop window's own header controls (ADE-19), shown only where the
// window has no system frame: minimize, maximize or restore, and close,
// drawn like KDE Breeze's (an 18 px circle, its glyphs in an 18 px grid).
// macOS keeps its traffic lights instead (ADE-199). The top bar's empty space
// moves the window and a double-click on it maximizes or restores, there too.
// The commands are app/src-tauri/src/window_frame.rs; edges resize without
// code here.
import { invoke } from "@tauri-apps/api/core";
import { createSignal, onCleanup } from "solid-js";
import type { JSX } from "@solidjs/web";
import { strings } from "../strings";

const text = strings.shell.window;

type WindowAction = "minimize" | "toggle-maximize" | "close" | "drag";

function act(action: WindowAction) {
  invoke("window_action", { action }).catch((error: unknown) =>
    console.error(`window ${action} failed`, error),
  );
}

/** Empty header space and the wordmark; never a control or text to read. */
const dragAreas =
  ".topbar, .topbar-demo, .topbar-actions, .window-controls, .demo-switch, .demo-switch-label";

function inDragArea(target: EventTarget | null) {
  return (
    target instanceof Element &&
    (target.matches(dragAreas) || target.closest(".wordmark") !== null)
  );
}

/** A press becomes a move once the pointer leaves this radius, so a click
 *  and the first click of a double-click never start one. */
const dragThreshold = 4;

/** The header's mousedown: arms a window move from its empty space. */
export function pressHeader(event: MouseEvent) {
  if (event.button !== 0 || !inDragArea(event.target)) return;
  // No text selection and no focus change, as on a system title bar.
  event.preventDefault();
  if (event.detail > 1) return;
  const { clientX: x, clientY: y } = event;
  const stop = () => {
    removeEventListener("mousemove", move);
    removeEventListener("mouseup", stop);
  };
  const move = (next: MouseEvent) => {
    if ((next.buttons & 1) === 0) return stop();
    if (Math.hypot(next.clientX - x, next.clientY - y) < dragThreshold) return;
    stop();
    act("drag");
  };
  addEventListener("mousemove", move);
  addEventListener("mouseup", stop);
}

/** The header's double-click: maximize or restore, as KDE's title bar does. */
export function doubleClickHeader(event: MouseEvent) {
  if (event.button === 0 && inDragArea(event.target)) act("toggle-maximize");
}

/** Milliseconds after activation in which a press is the activating one. */
const activationGrace = 200;

/**
 * macOS (ADE-199 fix round 2, B1; platform.md 8): the window takes the first
 * press while it is inactive, so a move from the header's empty space starts
 * on that press, as from a system title bar (tauri#4316). Anywhere else that
 * press only activates the window: it moves no focus and reaches no control.
 */
export function guardActivationPress() {
  let activatedAt = Number.NEGATIVE_INFINITY;
  let swallowing = false;
  addEventListener("focus", (event) => {
    activatedAt = event.timeStamp;
  });
  const swallow = (event: Event) => {
    if (!swallowing) return;
    event.preventDefault();
    event.stopPropagation();
  };
  addEventListener(
    "pointerdown",
    (event) => {
      const activating =
        !document.hasFocus() || event.timeStamp - activatedAt < activationGrace;
      swallowing =
        activating && event.button === 0 && !inDragArea(event.target);
      if (swallowing) event.stopPropagation();
    },
    { capture: true },
  );
  addEventListener("mousedown", swallow, { capture: true });
  addEventListener("mouseup", swallow, { capture: true });
  addEventListener(
    "click",
    (event) => {
      swallow(event);
      swallowing = false;
    },
    { capture: true },
  );
}

function Glyph(props: { children: JSX.Element }) {
  return (
    <svg
      class="window-glyph"
      viewBox="0 0 18 18"
      width="18"
      height="18"
      fill="none"
      stroke="currentColor"
      stroke-width="1.25"
      stroke-linecap="round"
      stroke-linejoin="round"
      aria-hidden="true"
    >
      {props.children}
    </svg>
  );
}

export function WindowControls() {
  const [maximized, setMaximized] = createSignal(false);
  // Maximizing, restoring and tiling all resize the page; read the state
  // once per frame after that.
  let frame = 0;
  const read = () => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => {
      invoke<boolean>("window_maximized").then(
        (value) => setMaximized(value),
        (error: unknown) => console.error("window state unread", error),
      );
    });
  };
  read();
  addEventListener("resize", read);
  onCleanup(() => {
    removeEventListener("resize", read);
    cancelAnimationFrame(frame);
  });

  return (
    <div class="window-controls" role="group" aria-label={text.label}>
      <button
        type="button"
        class="window-button"
        aria-label={text.minimize}
        title={text.minimize}
        onClick={() => act("minimize")}
      >
        <Glyph>
          <path d="M4 7l5 5 5-5" />
        </Glyph>
      </button>
      <button
        type="button"
        class="window-button"
        aria-label={maximized() ? text.restore : text.maximize}
        title={maximized() ? text.restore : text.maximize}
        onClick={() => act("toggle-maximize")}
      >
        <Glyph>
          {maximized() ? (
            <path d="M9 4l5 5-5 5-5-5z" />
          ) : (
            <path d="M4 11l5-5 5 5" />
          )}
        </Glyph>
      </button>
      <button
        type="button"
        class="window-button"
        data-window="close"
        aria-label={text.close}
        title={text.close}
        onClick={() => act("close")}
      >
        <Glyph>
          <path d="M5 5l8 8M13 5l-8 8" />
        </Glyph>
      </button>
    </div>
  );
}
