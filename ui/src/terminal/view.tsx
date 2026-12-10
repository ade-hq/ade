import { isTauri } from "@tauri-apps/api/core";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import {
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { CoreClient } from "../ipc/client";
import { utf8 } from "../ipc/wire";
import { themeToken } from "../shell/themes";
import { strings } from "../strings";
import type { AgentProgram } from "./agents";
import { TerminalAttachment } from "./attachment";
import { screenReaderMode } from "./preferences";
import { suppressTerminalReplies } from "./queries";
import { selectRenderer, type TerminalRenderer } from "./renderer";
import "@xterm/xterm/css/xterm.css";
import "./terminal.css";

declare const ADE_BUILD_RENDERER: string;
declare global {
  interface Window {
    /** Desktop initialization can supply the process environment value. */
    ADE_RENDERER?: "dom";
  }
}

type Status = "detached" | "attaching" | "attached" | "ended" | "error";
// The bundled JetBrains Mono first; a glyph it lacks (a few agent TUI
// symbols) comes from a common Linux mono or symbol font before any other.
const fontFamily =
  '"JetBrains Mono", "DejaVu Sans Mono", "Noto Sans Mono", "Noto Sans Symbols 2", monospace';
// The references draw no terminal: the size and the line height stay as
// before, so a phone-width screen keeps its rows and columns.
const fontSize = 13;

export function TerminalView(props: {
  terminalId: string;
  generation?: number;
  agent?: AgentProgram;
  client: CoreClient;
  label: string;
  ended?: boolean;
  initiallyDetached?: boolean;
  onDetachChange?: (detached: boolean) => void;
}) {
  const [status, setStatus] = createSignal<Status>(
    props.initiallyDetached ? "detached" : "attaching",
  );
  const ended = () => props.ended || status() === "ended";
  const [inputError, setInputError] = createSignal(false);
  const [size, setSize] = createSignal({ cols: 32, rows: 14 });
  const [renderer, setRenderer] = createSignal<TerminalRenderer>();
  const [mounted, setMounted] = createSignal<{
    terminal: Terminal;
    scheduleFit: () => void;
  }>();
  const keyboardHelp = createUniqueId();
  let host!: HTMLDivElement;
  let attachButton!: HTMLButtonElement;
  let statusText!: HTMLParagraphElement;
  let attachment: TerminalAttachment | undefined;
  let handoff: Promise<void> | undefined;
  let attachWhileLoading: string | undefined;
  const retiring = new Set<TerminalAttachment>();

  function mountTerminal() {
    const terminal = new Terminal({
      cols: 32,
      rows: 14,
      fontFamily,
      fontSize,
      fontWeight: "400",
      fontWeightBold: "700",
      scrollback: 1000,
      disableStdin: true,
      // xterm draws on a canvas, so it takes the theme's colours as values,
      // read from the tokens when the terminal mounts.
      theme: {
        background: themeToken("--terminal-background"),
        foreground: themeToken("--terminal-foreground"),
        cursor: themeToken("--terminal-cursor"),
        selectionBackground: themeToken("--terminal-selection"),
      },
      screenReaderMode: screenReaderMode(),
    });
    suppressTerminalReplies(terminal.parser);
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(host);
    terminal.textarea?.setAttribute("aria-label", props.label);
    terminal.textarea?.setAttribute("aria-describedby", keyboardHelp);
    terminal.attachCustomKeyEventHandler((event) => {
      if (
        event.type !== "keydown" ||
        event.isComposing ||
        event.keyCode === 229 ||
        !event.shiftKey ||
        event.altKey ||
        event.metaKey
      )
        return true;

      if (event.ctrlKey && event.key === "F6") {
        event.preventDefault();
        (attachButton.disabled ? statusText : attachButton).focus();
        return false;
      }
      if (
        event.ctrlKey &&
        (event.code === "KeyK" || event.key.toLowerCase() === "k")
      ) {
        event.preventDefault();
        terminal.input("\x0b", true);
        return false;
      }
      if (props.agent && !event.ctrlKey && event.key === "Enter") {
        event.preventDefault();
        // The agent TUIs bind Alt+Enter to a newline.
        terminal.input("\x1b\r", true);
        return false;
      }
      // Screen-reader mode otherwise lets the browser move focus on back-tab.
      if (!event.ctrlKey && event.key === "Tab") event.preventDefault();
      return true;
    });

    let disposed = false;
    const buildRenderer =
      typeof ADE_BUILD_RENDERER === "string" ? ADE_BUILD_RENDERER : "";
    void selectRenderer(
      window.ADE_RENDERER === "dom" ? "dom" : buildRenderer,
      async (onContextLoss) => {
        const { WebglAddon } = await import("@xterm/addon-webgl");
        if (disposed) return;
        // WebKitGTK can leave the last frame unpresented on its non-DMABUF path.
        // Keep the drawing buffer for the idle frame of a newly attached terminal.
        // https://bugs.webkit.org/show_bug.cgi?id=324549
        const preserveDrawingBuffer =
          isTauri() && navigator.userAgent.includes("Linux");
        const gl = new WebglAddon(preserveDrawingBuffer);
        try {
          gl.onContextLoss(() => {
            gl.dispose();
            onContextLoss();
          });
          terminal.loadAddon(gl);
        } catch (error) {
          gl.dispose();
          throw error;
        }
      },
      (selected) => {
        if (!disposed) setRenderer(selected);
      },
    );

    let resizeFrame = 0;
    let resizing = false;
    let fitAgain = false;
    function scheduleFit() {
      if (disposed) return;
      if (resizing) {
        fitAgain = true;
        return;
      }
      cancelAnimationFrame(resizeFrame);
      resizeFrame = requestAnimationFrame(() => {
        const proposed = fit.proposeDimensions();
        if (
          disposed ||
          (status() !== "attached" && !ended()) ||
          !proposed ||
          !attachment ||
          !Number.isFinite(proposed.cols) ||
          !Number.isFinite(proposed.rows)
        )
          return;
        const cols = Math.min(500, Math.max(2, proposed.cols));
        const rows = Math.min(500, Math.max(1, proposed.rows));
        if (cols === terminal.cols && rows === terminal.rows) return;
        // An ended stream has no PTY to resize. Fit its last screen locally.
        if (ended()) {
          terminal.resize(cols, rows);
          return;
        }
        resizing = true;
        void attachment
          .resize({ cols, rows })
          .catch(() => setInputError(true))
          .finally(() => {
            resizing = false;
            if (fitAgain) {
              fitAgain = false;
              scheduleFit();
            }
          });
      });
    }

    const resizeListener = terminal.onResize((dimensions) =>
      setSize(dimensions),
    );
    function send(bytes: Uint8Array) {
      if (props.ended) return;
      void attachment?.input(bytes).catch(() => setInputError(true));
    }
    const input = terminal.onData((data) => {
      // The core owns terminal replies. While switching, mouse coordinates
      // may describe the old screen; only queue input that can follow focus.
      if (
        data === "\x1b[I" ||
        data === "\x1b[O" ||
        (status() !== "attached" &&
          data.startsWith("\x1b[") &&
          /^(?:<\d+;\d+;\d+[Mm]|\d+;\d+;\d+M)$/.test(data.slice(2)))
      )
        return;
      send(utf8.encode(data));
    });
    const binary = terminal.onBinary((data) => {
      if (status() === "attached")
        send(Uint8Array.from(data, (byte) => byte.charCodeAt(0)));
    });
    terminal.attachCustomWheelEventHandler(
      () => status() === "attached" || terminal.buffer.active.type === "normal",
    );
    const resizeObserver = new ResizeObserver(scheduleFit);
    resizeObserver.observe(host);
    setMounted({ terminal, scheduleFit });
    return () => {
      disposed = true;
      cancelAnimationFrame(resizeFrame);
      resizeObserver.disconnect();
      input.dispose();
      binary.dispose();
      resizeListener.dispose();
      const current = attachment;
      attachment = undefined;
      current?.dispose();
      for (const previous of retiring) previous.dispose();
      terminal.dispose();
    };
  }

  createEffect(
    () => [mounted(), props.terminalId, props.generation] as const,
    ([emulator, id]) => {
      if (!emulator) return;
      const { terminal, scheduleFit } = emulator;
      const previous = attachment;
      if (previous) {
        // Keep the textarea and its focus. The old stream drains accepted
        // input before the new stream starts writing into the shared display.
        retiring.add(previous);
        handoff = (handoff ?? Promise.resolve())
          .then(() => previous.finish())
          .finally(() => retiring.delete(previous));
      }
      const next = new TerminalAttachment(id, terminal, (state) => {
        if (next !== attachment) return;
        setStatus(state);
        terminal.options.disableStdin =
          state !== "attaching" && state !== "attached";
        if (state === "attached" || state === "ended") scheduleFit();
      });
      attachment = next;
      setInputError(false);
      if (props.initiallyDetached && attachWhileLoading !== id) {
        setStatus("detached");
        terminal.options.disableStdin = true;
        void handoff?.then(() => {
          if (attachment === next) terminal.reset();
        });
      } else {
        void next.attach(props.client, handoff);
      }
      attachWhileLoading = undefined;
    },
  );
  createEffect(screenReaderMode, (enabled) => {
    const emulator = mounted();
    if (emulator) emulator.terminal.options.screenReaderMode = enabled;
  });

  onSettled(() => {
    let cancelled = false;
    let dispose: (() => void) | undefined;
    function start() {
      if (!cancelled) dispose = mountTerminal();
    }
    // xterm measures the cell when it opens. Load its font first so a later
    // font swap cannot change the fitted grid halfway through a resize.
    void document.fonts
      .load(`${fontSize}px ${fontFamily}`, "WЖ")
      .then(start, start);
    return () => {
      cancelled = true;
      dispose?.();
    };
  });

  function toggle() {
    setInputError(false);
    const detached = status() === "attached";
    props.onDetachChange?.(detached);
    if (detached) void attachment?.detach();
    else if (attachment) void attachment.attach(props.client, handoff);
    else {
      // A detached view can receive a click while its font is loading.
      attachWhileLoading = props.terminalId;
      setStatus("attaching");
    }
    attachButton.focus();
  }

  return (
    <>
      <div class="terminal-toolbar">
        <p
          class="terminal-status"
          role="status"
          tabindex="-1"
          ref={(element) => (statusText = element)}
        >
          {strings.terminal.state[ended() ? "ended" : status()]}
        </p>
        <button
          ref={(element) => {
            attachButton = element;
          }}
          class="quiet"
          type="button"
          disabled={status() === "attaching"}
          onClick={toggle}
        >
          {status() === "attached"
            ? strings.terminal.detach
            : strings.terminal.attach}
        </button>
      </div>
      <p id={keyboardHelp} class="terminal-shortcuts">
        {strings.terminal.keyboardExit} {strings.terminal.keyboardShell}
      </p>
      <div
        class="terminal-screen"
        data-renderer={renderer()}
        data-attachment={status()}
        data-cols={size().cols}
        data-rows={size().rows}
      >
        <div
          class="terminal-mount"
          ref={(element) => {
            host = element;
          }}
        />
      </div>
      {inputError() && !ended() && (
        <p role="alert" class="terminal-error">
          {strings.terminal.inputError}
        </p>
      )}
    </>
  );
}
