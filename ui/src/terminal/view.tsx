import { FitAddon } from "@xterm/addon-fit";
import { Terminal } from "@xterm/xterm";
import { createSignal, onSettled } from "solid-js";
import type { CoreClient } from "../ipc/client";
import { utf8 } from "../ipc/wire";
import { themeToken } from "../shell/themes";
import { strings } from "../strings";
import { TerminalAttachment } from "./attachment";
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
const fontFamily = '"JetBrains Mono", monospace';
const fontSize = 13;

export function TerminalView(props: {
  terminalId: string;
  client: CoreClient;
  label: string;
}) {
  const [status, setStatus] = createSignal<Status>("attaching");
  const [inputError, setInputError] = createSignal(false);
  const [size, setSize] = createSignal({ cols: 32, rows: 14 });
  const [renderer, setRenderer] = createSignal<TerminalRenderer>();
  let host!: HTMLDivElement;
  let attachButton!: HTMLButtonElement;
  let attachment: TerminalAttachment | undefined;

  function mountTerminal() {
    const terminal = new Terminal({
      cols: 32,
      rows: 14,
      fontFamily,
      fontSize,
      scrollback: 1000,
      // xterm draws on a canvas, so it takes the theme's colours as values,
      // read from the tokens when the terminal mounts.
      theme: {
        background: themeToken("--terminal-background"),
        foreground: themeToken("--terminal-foreground"),
        cursor: themeToken("--terminal-cursor"),
        selectionBackground: themeToken("--terminal-selection"),
      },
      screenReaderMode: true,
    });
    suppressTerminalReplies(terminal.parser);
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(host);
    terminal.textarea?.setAttribute("aria-label", props.label);
    terminal.textarea?.setAttribute(
      "aria-description",
      strings.terminal.keyboardExit,
    );
    terminal.attachCustomKeyEventHandler(
      (event) => event.key !== "Tab" || !event.shiftKey,
    );

    let disposed = false;
    const buildRenderer =
      typeof ADE_BUILD_RENDERER === "string" ? ADE_BUILD_RENDERER : "";
    void selectRenderer(
      window.ADE_RENDERER === "dom" ? "dom" : buildRenderer,
      async (onContextLoss) => {
        const { WebglAddon } = await import("@xterm/addon-webgl");
        if (disposed) return;
        const gl = new WebglAddon();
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
          status() !== "attached" ||
          !proposed ||
          !attachment ||
          !Number.isFinite(proposed.cols) ||
          !Number.isFinite(proposed.rows)
        )
          return;
        const cols = Math.min(500, Math.max(2, proposed.cols));
        const rows = Math.min(500, Math.max(1, proposed.rows));
        if (cols === terminal.cols && rows === terminal.rows) return;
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
    attachment = new TerminalAttachment(props.terminalId, terminal, (state) => {
      setStatus(state);
      terminal.options.disableStdin = state !== "attached";
      if (state === "attached") scheduleFit();
    });

    const input = terminal.onData((data) => {
      // xterm can also emit focus and mouse reports through onData. The
      // terminal input operation receives keyboard, IME and paste only.
      if (
        data === "\x1b[I" ||
        data === "\x1b[O" ||
        (data.startsWith("\x1b[") &&
          /^(?:M[\s\S]{3}|<\d+;\d+;\d+[Mm]|\d+;\d+;\d+M)$/.test(data.slice(2)))
      )
        return;
      void attachment
        ?.input(utf8.encode(data))
        .catch(() => setInputError(true));
    });
    terminal.attachCustomWheelEventHandler((event) => {
      // Leave ordinary scrollback available without synthesizing cursor keys
      // from the wheel while an application uses the alternate buffer.
      return terminal.buffer.active.type === "normal" && event.deltaY !== 0;
    });
    const resizeObserver = new ResizeObserver(scheduleFit);
    resizeObserver.observe(host);
    void attachment.attach(props.client);
    return () => {
      disposed = true;
      cancelAnimationFrame(resizeFrame);
      resizeObserver.disconnect();
      input.dispose();
      resizeListener.dispose();
      attachment?.dispose();
      terminal.dispose();
    };
  }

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
    if (status() === "attached") void attachment?.detach();
    else void attachment?.attach(props.client);
    attachButton.focus();
  }

  return (
    <>
      <div class="terminal-toolbar">
        <p class="terminal-status" role="status">
          {strings.terminal.state[status()]}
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
      {inputError() && (
        <p role="alert" class="terminal-error">
          {strings.terminal.inputError}
        </p>
      )}
    </>
  );
}
