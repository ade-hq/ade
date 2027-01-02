import {
  detectPlatform,
  type Keys,
  keysLabel,
  terminalKeys,
  terminalNeedsCtrlKHelp,
} from "../actions/keys";
import { isTauri } from "@tauri-apps/api/core";
import { FitAddon } from "@xterm/addon-fit";
import { Terminal, type IMarker } from "@xterm/xterm";
import {
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
  useContext,
} from "solid-js";
import { Portal } from "@solidjs/web";
import { ProjectsSourceContext, takesOver } from "../data/projects-source";
import { notConnected } from "../data/start-reason";
import { CoreSilent, type CoreClient } from "../ipc/client";
import { utf8 } from "../ipc/wire";
import type { Common_AdapterState, Common_Waits } from "../ipc/wire.generated";
import { OutputActions } from "../output/OutputActions";
import type { OutputAction } from "../output/detect";
import { ListIcon, UnplugIcon } from "../shell/icons";
import { TOUCH_PHONE_QUERY, createMedia } from "../shell/phone";
import { activeTheme } from "../shell/themes";
import { strings } from "../strings";
import type { AgentProgram } from "./agents";
import { AnswerStrip, offersAnswers, type Refused } from "./AnswerStrip";
import { TerminalAttachment } from "./attachment";
import type { AttachmentInsert } from "./OwnerAttachments";
import { leaveTerminal, takeLeft, type LeftTerminal } from "./given-away";
import { copyText, copyUnasked, programCopy } from "./clipboard";
import { adoptRefusedStyles } from "./dom-styles";
import {
  agentPaste,
  asksInTerminal,
  questionKeyData,
  questionTaps,
  terminalKey,
  type QuestionKey,
} from "./keys";
import { LinkActions } from "./LinkActions";
import { terminalOutput, type TerminalOutputAction } from "./output";
import { phoneReadyMarker, probePhoneTerminal } from "./phone-open-diagnostic";
import { optionAsMeta, screenReaderMode } from "./preferences";
import { QuestionKeys } from "./QuestionKeys";
import { suppressTerminalReplies } from "./queries";
import {
  lateSize,
  rememberRepairScroll,
  terminalRepair,
  type RepairCheck,
} from "./repair";
import { noteSubmitted } from "./submitted";
import { selectRenderer, type TerminalRenderer } from "./renderer";
import { useWideSigns } from "./sign-width";
import { MIN_FONT_SIZE, wantedAtBase } from "./size";
import {
  isTerminalFace,
  loadTerminalFaces,
  resizeByKey,
  terminalLook,
} from "./look";
import { terminalContrast, terminalTheme } from "./theme";
import { handleTouch } from "./touch";
import { wordMove } from "./word-keys";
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
type PanelAction = TerminalOutputAction & { marker?: IMarker };

/** How long a notice stays that asks nothing: a copy is made, a size taken. */
const NOTICE_MS = 2_000;

function actionKey(action: PanelAction) {
  const { kind, value, label } = action.item;
  return JSON.stringify([
    action.marker?.line ?? action.row,
    action.offsetInRow,
    kind,
    value,
    label,
  ]);
}

export function TerminalView(props: {
  terminalId: string;
  generation?: number;
  agent?: AgentProgram;
  role?: boolean;
  /** An agent, not a shell or another program, reads the keys now. */
  agentRuns?: boolean;
  /** In a short window the attached controls share the selected tab's row. */
  toolbarHost?: HTMLElement;
  /** What the tab waits for the person with. */
  waits?: Common_Waits;
  agentState?: Common_AdapterState;
  client: CoreClient;
  label: string;
  focusRequested?: boolean;
  /** Asked once the terminal can take the requested focus; false leaves it. */
  mayFocus?: () => boolean;
  onFocusHandled?: () => void;
  /** The terminal screen is laid out and xterm has opened with its fonts. */
  onScreenReady?: (screen: HTMLElement) => void;
  ended?: boolean;
  /** A sign-in panel supplies its own ended controls and keyboard focus. */
  signInResultFocus?: () => HTMLElement | undefined;
  initiallyDetached?: boolean;
  onDetachChange?: (detached: boolean) => void;
  onAttachmentInput?: (insert: AttachmentInsert) => () => void;
}) {
  /** Nobody was asked for the terminal: there is no connection. */
  const [cutOff, setCutOff] = createSignal(false);
  const [silent, setSilent] = createSignal(false);
  const [status, setStatus] = createSignal<Status>(
    props.initiallyDetached ? "detached" : "attaching",
  );
  const ended = () => props.ended || status() === "ended";
  const signInEnded = () => ended() && props.signInResultFocus !== undefined;
  const agentOutput = () => Boolean(props.role || props.agent);
  const [hasOutput, setHasOutput] = createSignal(false);
  const [inputError, setInputError] = createSignal(false);
  // A program's copy that waits for a press, or its refusal (ADE-459).
  const [copyNotice, setCopyNotice] = createSignal<
    { kind: "offer" | "failed"; text: string } | { kind: "tooLarge" | "copied" }
  >();
  // What the person refused by the strip, while its line stands.
  const [refused, setRefused] = createSignal<Refused>();
  const offeredText = () => {
    const notice = copyNotice();
    return notice && "text" in notice ? notice.text : undefined;
  };
  const core = useContext(ProjectsSourceContext).core;
  /** Set once another window has taken this view's connection (ADE-748). */
  let left: LeftTerminal | undefined;
  /** The error on screen is about a key of the view before this one. */
  let refusedBefore = false;
  let liveOutput = false;
  let programCopies = 0;
  /** Whether a tap is on a link, which then takes it. */
  let takeTap: ((x: number, y: number) => boolean) | undefined;
  const [size, setSize] = createSignal({ cols: 32, rows: 14 });
  // The PTY takes this view's size only while it owns it (core-ipc 4.5.6).
  const [owner, setOwner] = createSignal(true);
  const [renderer, setRenderer] = createSignal<TerminalRenderer>();
  const [sizeNote, setSizeNote] = createSignal("");
  let sizeTimer: ReturnType<typeof setTimeout> | undefined;
  const [mounted, setMounted] = createSignal<{
    terminal: Terminal;
    scheduleFit: () => void;
    repair: ReturnType<typeof terminalRepair>;
    diagnostic: ReturnType<typeof probePhoneTerminal>;
  }>();
  const [repairRevision, setRepairRevision] = createSignal(0);
  let pendingRepair: RepairCheck | undefined;
  const keyboardHelp = createUniqueId();
  const actionsId = createUniqueId();
  const [actionsOpen, setActionsOpen] = createSignal(false);
  const [actions, setActions] = createSignal<OutputAction[]>([]);
  let panelActions: PanelAction[] = [];
  let actionsButton: HTMLButtonElement | undefined;
  let actionsPanel: HTMLElement | undefined;
  let host!: HTMLDivElement;
  let screen!: HTMLDivElement;
  let attachButton: HTMLButtonElement | undefined;
  let statusText!: HTMLParagraphElement;
  /** The toolbar's control for the keyboard: the button while it is offered. */
  const toolbarFocus = () => {
    if (signInEnded()) return props.signInResultFocus?.();
    return attachButton?.isConnected && !attachButton.disabled
      ? attachButton
      : statusText;
  };
  let attachment: TerminalAttachment | undefined;
  let handoff: Promise<void> | undefined;
  let attachWhileLoading: string | undefined;
  let lastWanted: { cols: number; rows: number } | undefined;
  const retiring = new Set<TerminalAttachment>();

  function scan(terminal: Terminal) {
    return agentOutput() && status() !== "attaching" && status() !== "error"
      ? terminalOutput(terminal)
      : [];
  }

  function clearActions() {
    for (const action of panelActions) action.marker?.dispose();
    panelActions = [];
    setActions([]);
  }

  function refreshActions() {
    const terminal = mounted()?.terminal;
    if (!actionsOpen() || !terminal) return;
    const buffer = terminal.buffer.active;
    const previous = new Map(
      panelActions.map((action) => [actionKey(action), action]),
    );
    panelActions = scan(terminal).map((action) => {
      const key = actionKey(action);
      const existing = previous.get(key);
      if (existing) {
        previous.delete(key);
        return existing;
      }
      // Markers track the row as xterm trims scrollback or inserts lines.
      const marker =
        buffer.type === "normal"
          ? terminal.registerMarker(action.row - buffer.baseY - buffer.cursorY)
          : undefined;
      return { ...action, marker };
    });
    for (const removed of previous.values()) removed.marker?.dispose();
    setActions(panelActions.map(({ item }) => item));
  }

  function showActions() {
    setActionsOpen(true);
  }

  function closeActions() {
    setActionsOpen(false);
    clearActions();
    actionsButton?.focus();
    mounted()?.scheduleFit();
  }

  function currentAction(item: OutputAction) {
    const terminal = mounted()?.terminal;
    const action = panelActions.find((candidate) => candidate.item === item);
    if (!terminal || !action) return false;
    const key = actionKey(action);
    const current = scan(terminal).some(
      (candidate) => actionKey(candidate) === key,
    );
    if (!current) refreshActions();
    return current;
  }

  function mountTerminal() {
    const terminal = new Terminal({
      cols: 32,
      rows: 14,
      ...terminalLook(),
      fontWeight: "400",
      fontWeightBold: "700",
      lineHeight: 1,
      letterSpacing: 0,
      cursorStyle: "block",
      cursorBlink: false,
      cursorInactiveStyle: "outline",
      // Dim and dark text stays readable.
      minimumContrastRatio: terminalContrast(activeTheme()),
      // A fallback glyph wider than its cell is narrowed to it (WebGL only).
      rescaleOverlappingGlyphs: true,
      // A thinner scrollbar than xterm's 14 px; the fit reserves its width.
      scrollbar: { width: 10 },
      // Views never reply (core-ipc 5.5). Once a program asks to hear of colour
      // changes, xterm would send one from every view on a new theme.
      vtExtensions: { colorSchemeQuery: false },
      // The scrollback is the core's terminal history from the attach result
      // (core-ipc 4.5.4, ADE-39); nothing is written before an attachment.
      disableStdin: true,
      theme: terminalTheme(),
      screenReaderMode: screenReaderMode(),
      macOptionIsMeta: optionAsMeta(),
      // ⌥ selects and reaches a link in a program that takes the mouse, as
      // Shift does on the other systems (core-ipc 4.5.15).
      macOptionClickForcesSelection: true,
    });
    suppressTerminalReplies(terminal.parser);
    // A program may write the clipboard, never read it. `liveOutput` keeps an
    // old copy in a snapshot or a replay, and the other devices, out.
    terminal.parser.registerOscHandler(52, (data) => {
      const copy = liveOutput ? programCopy(data) : undefined;
      if (copy) takeProgramCopy(copy);
      return true;
    });
    useWideSigns(terminal);
    const fit = new FitAddon();
    terminal.loadAddon(fit);
    terminal.open(host);
    const diagnostic = probePhoneTerminal(terminal, host);
    terminal.textarea?.setAttribute("aria-label", props.label);
    terminal.textarea?.setAttribute("aria-describedby", keyboardHelp);
    const platform = detectPlatform(navigator);
    // Ctrl+V in an agent's tab is a paste, but only of text (ADE-459). On a
    // Mac the paste is Cmd+V, which has no key to send instead: it stays.
    let keyPastes = false;
    function onPaste(event: ClipboardEvent) {
      const fromKey = keyPastes;
      keyPastes = false;
      if (
        platform === "mac" ||
        !props.agentRuns ||
        event.clipboardData?.getData("text/plain")
      )
        return;
      // An empty paste says nothing. The agent takes a picture on its own key.
      event.preventDefault();
      event.stopImmediatePropagation();
      if (fromKey) terminal.input(agentPaste, true);
    }
    host.addEventListener("paste", onPaste, true);
    terminal.attachCustomKeyEventHandler((event) => {
      if (
        event.type !== "keydown" ||
        event.isComposing ||
        event.keyCode === 229
      )
        return true;
      const textSize = resizeByKey(event, platform);
      if (textSize) {
        event.preventDefault();
        tellSize(textSize);
        return false;
      }
      const key = terminalKey(event, platform, Boolean(props.agentRuns));
      if (key?.kind === "agent-paste") {
        // xterm stays out, and the browser's own paste follows.
        keyPastes = true;
        return false;
      }
      if (key) {
        event.preventDefault();
        if (key.kind === "send") terminal.input(key.data, true);
        else if (key.kind === "paste") document.execCommand("paste");
        else if (terminal.hasSelection())
          void copyText(terminal.getSelection());
        return false;
      }
      const word = wordMove(event, platform);
      if (word) {
        event.preventDefault();
        terminal.input(word, true);
        return false;
      }
      if (!event.shiftKey || event.altKey || event.metaKey) return true;

      if (event.ctrlKey && event.key === "F6") {
        event.preventDefault();
        toolbarFocus()?.focus();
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
      if (props.agentRuns && !event.ctrlKey && event.key === "Enter") {
        event.preventDefault();
        // The agent TUIs bind Alt+Enter to a newline. A shell keeps its Enter.
        terminal.input("\x1b\r", true);
        return false;
      }
      // Screen-reader mode otherwise lets the browser move focus on back-tab.
      if (!event.ctrlKey && event.key === "Tab") event.preventDefault();
      return true;
    });

    let disposed = false;
    let resizeFrame = 0;
    let actionsFrame = 0;
    let resizing = false;
    let fitAgain = false;
    let dropStyles: (() => void) | undefined;

    const buildRenderer =
      typeof ADE_BUILD_RENDERER === "string" ? ADE_BUILD_RENDERER : "";
    void selectRenderer(
      window.ADE_RENDERER === "dom" ? "dom" : buildRenderer,
      async (onContextLoss) => {
        const { WebglAddon } = await import("@xterm/addon-webgl");
        if (disposed) return;
        // Keep the idle frame in desktop WebKit. WebKitGTK can leave the last
        // frame unpresented on the non-DMABUF path.
        // https://bugs.webkit.org/show_bug.cgi?id=324549
        const preserveDrawingBuffer =
          isTauri() && /Linux|Macintosh/.test(navigator.userAgent);
        const gl = new WebglAddon({ preserveDrawingBuffer });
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
        if (disposed) return;
        if (selected === "dom") {
          dropStyles?.();
          dropStyles = adoptRefusedStyles(terminal);
        }
        setRenderer(selected);
        scheduleFit();
      },
    );

    /**
     * Measure with the current xterm renderer, at the font the view will use
     * when it owns the grid. A follower keeps the streamed grid and tries
     * smaller fonts against the same renderer until it fits or can scroll.
     */
    function layout() {
      if (disposed || !host.clientWidth || !host.clientHeight) return;
      const previous = terminal.options.fontSize;
      const { fontSize } = terminalLook();
      terminal.options.fontSize = fontSize;
      const base = fit.proposeDimensions();
      if (actionsOpen() || (!owner() && !ended())) {
        let available = base;
        for (
          let font = fontSize;
          available &&
          (available.cols < terminal.cols || available.rows < terminal.rows) &&
          font > MIN_FONT_SIZE;
        ) {
          // Whole steps, and the last one lands on the minimum rather than
          // below it.
          font = Math.max(MIN_FONT_SIZE, font - 1);
          terminal.options.fontSize = font;
          available = fit.proposeDimensions();
        }
      }
      if (terminal.options.fontSize !== previous)
        terminal.refresh(0, terminal.rows - 1);

      if (base && Number.isFinite(base.cols) && Number.isFinite(base.rows))
        return wantedAtBase(base, fontSize, fontSize);
    }

    function scheduleFit() {
      if (disposed) return;
      if (resizing) {
        fitAgain = true;
        return;
      }
      cancelAnimationFrame(resizeFrame);
      resizeFrame = requestAnimationFrame(() => {
        if (!renderer()) return;
        const wanted = layout();
        if (
          disposed ||
          actionsOpen() ||
          (status() !== "attached" && !ended()) ||
          !wanted ||
          !attachment
        )
          return;
        const { cols, rows } = wanted;
        // An ended stream has no PTY to resize. Fit its last screen locally.
        if (ended()) {
          if (cols !== terminal.cols || rows !== terminal.rows)
            terminal.resize(cols, rows);
          return;
        }
        // Every view tells the core what it wants once; only the owner's size
        // reaches the PTY, so a view that does not own it never fights.
        if (!attachment.canResize) return;
        const sent = lastWanted?.cols === cols && lastWanted.rows === rows;
        const settled =
          !owner() || (cols === terminal.cols && rows === terminal.rows);
        if (sent && settled) return;
        const current = attachment;
        lastWanted = wanted;
        resizing = true;
        void current
          .resize({ cols, rows })
          .catch(() => {
            if (current === attachment && lastWanted === wanted) {
              lastWanted = undefined;
              setInputError(true);
            }
          })
          .finally(() => {
            resizing = false;
            if (fitAgain) {
              fitAgain = false;
              scheduleFit();
            }
          });
      });
    }

    /**
     * A tap or click on the terminal, focusing it, and typing claim the size
     * (typing is claimed by the core). Attaching and reconnecting never do: a
     * view that merely appears must not take the size from the device in use.
     */
    function claim() {
      if (
        disposed ||
        actionsOpen() ||
        props.ended ||
        status() !== "attached" ||
        !attachment ||
        !attachment.canResize ||
        attachment.ownsSize
      )
        return;
      const wanted = layout();
      if (!wanted) return;
      lastWanted = wanted;
      void attachment.resize(wanted, true).catch(() => setInputError(true));
    }
    const onFocus = () => {
      if (left) left.focused = true;
      claim();
    };
    /** The focus went elsewhere on the page, not away with the view itself. */
    const onBlur = () =>
      setTimeout(() => {
        if (
          left &&
          terminal.textarea?.isConnected &&
          document.activeElement !== terminal.textarea
        )
          left.focused = false;
      });
    terminal.textarea?.addEventListener("focus", onFocus);
    terminal.textarea?.addEventListener("blur", onBlur);
    // A tap on a terminal that already has focus raises no focus event.
    const field = host.parentElement ?? host;
    field.addEventListener("pointerdown", onFocus, true);
    // ADE-506: xterm takes a press only on its whole rows. One on the padding
    // or on the strip under the last row would leave the terminal without the
    // focus, so it counts as a press on the rows.
    const onFieldPress = (event: MouseEvent) => {
      if (
        event.target instanceof Node &&
        terminal.element?.contains(event.target)
      )
        return;
      // A follower's own scrollbars lie past the mount's client box.
      if (
        event.target === host &&
        (event.offsetX >= host.clientWidth ||
          event.offsetY >= host.clientHeight)
      )
        return;
      event.preventDefault();
      terminal.focus();
    };
    field.addEventListener("mousedown", onFieldPress);

    const scheduleActions = () => {
      if (!actionsOpen() || actionsFrame) return;
      actionsFrame = requestAnimationFrame(() => {
        actionsFrame = 0;
        refreshActions();
      });
    };
    const resizeListener = terminal.onResize((dimensions) => {
      setSize(dimensions);
      if (!owner() && !ended()) scheduleFit();
      scheduleActions();
    });
    const parsedActions = terminal.onWriteParsed(scheduleActions);
    const scrolledActions = terminal.onScroll(scheduleActions);
    const bufferActions = terminal.buffer.onBufferChange(() => {
      clearActions();
      scheduleActions();
    });
    function send(bytes: Uint8Array) {
      if (props.ended) return;
      const target = attachment;
      if (!target) return;
      // A role's first message links a Codex session (ADE-266). Only a lone
      // Enter to an attached view submits it: Shift+Enter (ESC CR) and pasted
      // lines only add to the draft. The terminal and generation are the
      // input's own, not the view's after the write.
      const generation = target.generation;
      const submits =
        props.role &&
        status() === "attached" &&
        bytes.length === 1 &&
        bytes[0] === 13;
      void target
        .input(bytes)
        .then(() => {
          if (refusedBefore) {
            refusedBefore = false;
            setInputError(false);
          }
          if (submits && generation !== undefined)
            noteSubmitted(target.terminalId, generation);
        })
        .catch(() => setInputError(true));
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
      // Either closes a question that the client still shows (waiting.md 6.3).
      if (data === "\r" || data === "\x1b") setRefused(undefined);
      if (left) {
        // Nobody gets this key, and the person hears of it, in the next view too.
        left.refusedKeys = true;
        if (!ended()) setInputError(true);
        return;
      }
      send(utf8.encode(data));
    });
    const binary = terminal.onBinary((data) => {
      if (status() === "attached")
        send(Uint8Array.from(data, (byte) => byte.charCodeAt(0)));
    });
    const repair = terminalRepair(terminal, host, {
      connected: () => status() === "attached" && !ended(),
      hasDrawn: hasOutput,
      hasOutputBytes: () => attachment?.hasOutputBytes ?? false,
      renderer,
      diagnostic: (stage, check) => diagnostic.record(stage, check),
      snapshot(check) {
        diagnostic.record("repair-snapshot", check);
        pendingRepair = check;
        setRepairRevision((revision) => revision + 1);
      },
    });
    const output = terminal.onRender(({ start, end }) => {
      diagnostic.record("render", { start, end, ...diagnostic.readRows() });
      repair.rendered();
      if (hasOutput()) return;
      const buffer = terminal.buffer.active;
      for (
        let row = buffer.viewportY;
        row < buffer.viewportY + terminal.rows;
        row++
      ) {
        if (buffer.getLine(row)?.translateToString(true).trim()) {
          setHasOutput(true);
          break;
        }
      }
    });
    // A wheel or a finger moves this view's history at any time, but a program
    // on the whole screen hears of it only while the view is attached to it.
    const mayScroll = () =>
      status() === "attached" || terminal.buffer.active.type === "normal";
    terminal.attachCustomWheelEventHandler(mayScroll);
    const endTouch = terminal.screenElement
      ? handleTouch(
          terminal.screenElement,
          mayScroll,
          (x, y) => takeTap?.(x, y) ?? false,
        )
      : undefined;
    const resizeObserver = new ResizeObserver(() => {
      repair.visibilityChanged();
      scheduleFit();
    });
    resizeObserver.observe(host);
    window.addEventListener("resize", scheduleFit);
    // The WebGL renderer keeps each glyph it has drawn; one drawn before its
    // face arrived stays a fallback box until the atlas is rebuilt.
    const onFontsLoaded = (event: FontFaceSetLoadEvent) => {
      if (event.fontfaces.some(isTerminalFace)) terminal.clearTextureAtlas();
    };
    document.fonts.addEventListener("loadingdone", onFontsLoaded);
    // Accounts can reveal the screen before the attachment writes its first output.
    props.onScreenReady?.(screen);
    setMounted({ terminal, scheduleFit, repair, diagnostic });
    return () => {
      disposed = true;
      document.fonts.removeEventListener("loadingdone", onFontsLoaded);
      terminal.textarea?.removeEventListener("focus", onFocus);
      terminal.textarea?.removeEventListener("blur", onBlur);
      field.removeEventListener("pointerdown", onFocus, true);
      field.removeEventListener("mousedown", onFieldPress);
      host.removeEventListener("paste", onPaste, true);
      endTouch?.();
      programCopies++;
      clearTimeout(sizeTimer);
      cancelAnimationFrame(resizeFrame);
      cancelAnimationFrame(actionsFrame);
      resizeObserver.disconnect();
      window.removeEventListener("resize", scheduleFit);
      input.dispose();
      binary.dispose();
      output.dispose();
      repair.dispose();
      resizeListener.dispose();
      parsedActions.dispose();
      scrolledActions.dispose();
      bufferActions.dispose();
      clearActions();
      const current = attachment;
      attachment = undefined;
      diagnostic.dispose();
      current?.dispose();
      for (const previous of retiring) previous.dispose();
      dropStyles?.();
      terminal.dispose();
    };
  }

  /** Whether typing goes in now, by `disableStdin` and `send` above. */
  const takesKeys = () =>
    mounted() !== undefined &&
    !ended() &&
    (status() === "attached" || status() === "attaching");

  createEffect(
    () => status() === "attached" && !ended(),
    (ready) => {
      const stream = attachment;
      if (!ready || !stream) return;
      const release = props.onAttachmentInput?.(
        (uploadId, index, generation, pathOnly, automatic, current, writing) =>
          stream.insertFile(
            uploadId,
            index,
            generation,
            pathOnly,
            automatic,
            () =>
              current() &&
              stream === attachment &&
              status() === "attached" &&
              !ended(),
            writing,
          ),
      );
      if (release) onCleanup(release);
    },
  );

  const taps = questionTaps();
  const touchPhone = createMedia(TOUCH_PHONE_QUERY);
  /** ADE-722: a key of the phone's row goes the way of a typed one. */
  function pressKey(key: QuestionKey, at: number) {
    if (!taps.goesOut(key, props.waits?.id, at)) return;
    const terminal = mounted()?.terminal;
    terminal?.input(
      questionKeyData(key, terminal.modes.applicationCursorKeysMode),
      true,
    );
  }

  /** Says the size a key chose, for a moment. */
  function tellSize(percent: number) {
    clearTimeout(sizeTimer);
    setSizeNote(strings.terminal.look.size(percent));
    sizeTimer = setTimeout(() => setSizeNote(""), NOTICE_MS);
  }

  function takeProgramCopy(copy: { text: string } | "too-large") {
    const latest = ++programCopies;
    if (copy === "too-large") {
      setCopyNotice({ kind: "tooLarge" });
      return;
    }
    setCopyNotice(undefined);
    void copyUnasked(copy.text).then((copied) => {
      if (!copied && latest === programCopies)
        setCopyNotice({ kind: "offer", text: copy.text });
    });
  }

  function dismissCopy() {
    programCopies++;
    setCopyNotice(undefined);
    mounted()?.terminal.focus();
  }

  async function copyOffered(text: string, refocus = true) {
    const latest = programCopies;
    const copied = await copyText(text);
    if (latest !== programCopies) return;
    if (!copied) {
      setCopyNotice({ kind: "failed", text });
      return;
    }
    setCopyNotice({ kind: "copied" });
    if (refocus) mounted()?.terminal.focus();
    setTimeout(() => {
      if (latest === programCopies) setCopyNotice(undefined);
    }, NOTICE_MS);
  }

  createEffect(
    () =>
      [
        mounted(),
        props.terminalId,
        props.generation,
        repairRevision(),
      ] as const,
    ([emulator, id, generation, revision], previousDependencies) => {
      if (!emulator) return;
      setActionsOpen(false);
      clearActions();
      programCopies++;
      setCopyNotice(undefined);
      setRefused(undefined);
      const { terminal, scheduleFit, repair, diagnostic } = emulator;
      const writeStream = diagnostic.replace({
        mountChanged: previousDependencies?.[0] !== emulator,
        terminalChanged: previousDependencies?.[1] !== id,
        generationChanged: previousDependencies?.[2] !== generation,
        repairChanged: previousDependencies?.[3] !== revision,
      });
      let repairing = pendingRepair;
      pendingRepair = undefined;
      repair.cancel();
      repair.releaseReset();
      let attachAt = performance.now();
      let renderBefore = repair.renderCount();
      let attachCols = terminal.cols;
      let restoreScroll: (() => void) | undefined;
      function resetDisplay() {
        diagnostic.record("reset-start", {
          writeStream,
          ...diagnostic.readRows(),
        });
        renderBefore = repair.renderCount();
        terminal.reset();
        diagnostic.record("reset-end", {
          writeStream,
          ...diagnostic.readRows(),
        });
        setHasOutput(false);
        clearActions();
      }
      const display = {
        reset(isCurrent?: () => boolean) {
          const wait = repairing && repair.waitForReset();
          if (wait) {
            diagnostic.record("reset-held", { writeStream });
            return wait.then(() => {
              if (next === attachment && isCurrent?.() !== false) {
                restoreScroll = rememberRepairScroll(terminal);
                resetDisplay();
              }
            });
          }
          resetDisplay();
        },
        resize(cols: number, rows: number) {
          diagnostic.record("snapshot-size", { writeStream, cols, rows });
          terminal.resize(cols, rows);
        },
        resized(cols: number, rows: number, elapsedMs?: number) {
          diagnostic.record("resized", { writeStream, cols, rows, elapsedMs });
          if (next !== attachment) {
            terminal.resize(cols, rows);
            return;
          }
          repair.cancel();
          const check = {
            oldCols: terminal.cols,
            newCols: cols,
            renderBefore: repair.renderCount(),
            elapsedMs: elapsedMs ?? 0,
            late: lateSize(elapsedMs),
          };
          terminal.resize(cols, rows);
          repair.schedule(check);
        },
        generationChanged: repair.cancel,
        write(bytes: Uint8Array, done: () => void, live: boolean) {
          const marker = new TextDecoder()
            .decode(bytes)
            .includes(phoneReadyMarker);
          diagnostic.record("write", {
            writeStream,
            live,
            bytes: bytes.length,
            marker,
          });
          // One write at a time: the next one waits for this one's `done`.
          liveOutput = live && next === attachment && next.ownsSize;
          terminal.write(bytes, () => {
            diagnostic.record("write-callback", {
              writeStream,
              marker,
              ...diagnostic.readRows(),
            });
            // A reset can paint before the new snapshot has been parsed.
            if (repairing && !live) renderBefore = repair.renderCount();
            liveOutput = false;
            done();
          });
        },
      };
      const previous = attachment;
      if (previous) {
        // Keep the textarea and its focus. The old stream drains accepted
        // input before the new stream starts writing into the shared display.
        retiring.add(previous);
        handoff = (handoff ?? Promise.resolve())
          .then(() => previous.finish())
          .finally(() => retiring.delete(previous));
      }
      const next = new TerminalAttachment(
        id,
        display,
        (state, error) => {
          if (next !== attachment) return;
          diagnostic.record("status", { writeStream, state });
          setCutOff(state === "error" && notConnected(error));
          setSilent(state === "error" && error instanceof CoreSilent);
          const previous = status();
          if (state === "attaching") lastWanted = undefined;
          if (state !== "attached") repair.cancel();
          if (
            state === "detached" ||
            state === "ended" ||
            (state === "error" && !(error instanceof CoreSilent))
          )
            repair.releaseReset();
          if (state === "attaching" && previous !== state) {
            attachAt = performance.now();
            attachCols = terminal.cols;
            renderBefore = repair.renderCount();
          }
          setStatus(state);
          terminal.options.disableStdin =
            !left && state !== "attaching" && state !== "attached";
          if (
            state === "ended" ||
            (state === "attached" && (previous !== state || !lastWanted))
          )
            scheduleFit();
          if (state === "attached" && previous !== state) {
            if (repairing) {
              restoreScroll?.();
              restoreScroll = undefined;
              repair.completed({ ...repairing, renderBefore }, true);
              repairing = undefined;
            } else {
              repair.schedule({
                oldCols: attachCols,
                newCols: terminal.cols,
                renderBefore,
                elapsedMs: performance.now() - attachAt,
                late: false,
              });
            }
          } else if (
            repairing &&
            state === "error" &&
            !(error instanceof CoreSilent)
          ) {
            repair.completed(repairing, false);
            repairing = undefined;
          }
        },
        undefined,
        (owns) => {
          if (next !== attachment) return;
          setOwner(owns);
          scheduleFit();
        },
        (lines) => {
          if (next !== attachment) return;
          terminal.options.scrollback = lines;
        },
      );
      attachment = next;
      lastWanted = undefined;
      setOwner(true);
      setInputError(false);
      if (props.initiallyDetached && attachWhileLoading !== id && !repairing) {
        setStatus("detached");
        terminal.options.disableStdin = true;
        void handoff?.then(() => {
          if (attachment === next) display.reset();
        });
      } else {
        void next.attach(props.client, handoff);
      }
      attachWhileLoading = undefined;
    },
  );
  // ADE-748: another window has the connection. The keys come here all the same,
  // so that none is swallowed in silence.
  createEffect(
    () =>
      [
        mounted()?.terminal,
        core !== undefined && takesOver(core.connection()) !== null,
      ] as const,
    ([terminal, elsewhere]) => {
      if (!terminal || left) return;
      if (elsewhere) {
        left = {
          terminalId: props.terminalId,
          focused: document.activeElement === terminal.textarea,
          refusedKeys: false,
        };
        leaveTerminal(left);
        terminal.options.disableStdin = false;
        return;
      }
      const before = takeLeft(props.terminalId);
      if (!before || ended()) return;
      if (before.refusedKeys) {
        refusedBefore = true;
        setInputError(true);
      }
      // The view that had the focus is gone, and nothing else has taken it.
      if (
        before.focused &&
        (!document.activeElement || document.activeElement === document.body)
      )
        terminal.focus();
    },
  );
  // ADE-204: a running terminal takes the new theme's colours at once.
  createEffect(activeTheme, (theme) => {
    const emulator = mounted();
    if (!emulator) return;
    emulator.terminal.options.theme = terminalTheme();
    emulator.terminal.options.minimumContrastRatio = terminalContrast(theme);
  });
  // ADE-463: and the font chosen in the settings; the fit sets its size.
  createEffect(terminalLook, ({ fontFamily }) => {
    const emulator = mounted();
    if (!emulator) return;
    emulator.terminal.options.fontFamily = fontFamily;
    emulator.scheduleFit();
  });
  createEffect(screenReaderMode, (enabled) => {
    const emulator = mounted();
    if (emulator) emulator.terminal.options.screenReaderMode = enabled;
  });
  createEffect(optionAsMeta, (enabled) => {
    const emulator = mounted();
    if (emulator) emulator.terminal.options.macOptionIsMeta = enabled;
  });
  createEffect(
    () => [actionsOpen(), status()] as const,
    ([open], previous) => {
      if (!open) return;
      refreshActions();
      if (!previous?.[0]) {
        queueMicrotask(() =>
          actionsPanel?.scrollIntoView({ block: "nearest" }),
        );
      }
    },
  );
  createEffect(
    () => [mounted(), props.focusRequested] as const,
    ([emulator, requested]) => {
      if (!emulator || !requested) return;
      const focuses = !ended() && (props.mayFocus?.() ?? true);
      props.onFocusHandled?.();
      if (focuses) emulator.terminal.focus();
    },
  );

  onSettled(() => {
    let cancelled = false;
    let dispose: (() => void) | undefined;
    function start() {
      if (!cancelled) dispose = mountTerminal();
    }
    // xterm measures the cell when it opens and keeps each glyph it draws.
    // Load its fonts, bold too, first so a later font swap cannot change the
    // fitted grid halfway through a resize or leave a fallback glyph drawn.
    void loadTerminalFaces().then(start, start);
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
    toolbarFocus()?.focus();
  }

  // ADE-281: on a Mac the palette is ⌘K, so Ctrl+K reaches the terminal.
  // Mac-4: the keys are named as the system names them (keys.ts).
  const keyboardText = () => {
    const platform = detectPlatform(navigator);
    const label = (keys: Keys) => keysLabel(keys, platform);
    const exit = strings.terminal.keyboardExit(label(terminalKeys.leave));
    if (!terminalNeedsCtrlKHelp(platform)) return exit;
    return `${exit} ${strings.terminal.keyboardShell(
      label(terminalKeys.shellCtrlK),
      label(terminalKeys.ctrlK),
    )}`;
  };

  const toolsInHeader = () =>
    status() === "attached" && !ended() ? props.toolbarHost : undefined;
  // Capture focus before the portal changes parents. A session that ends
  // while the plug is focused leaves the status as the toolbar's target.
  createEffect(
    () => ({
      mount: toolsInHeader(),
      focused: statusText?.parentElement?.contains(document.activeElement),
    }),
    ({ mount, focused }, previous) => {
      if (previous?.mount === mount) return;
      if (!focused) return;
      onSettled(() => {
        const target = toolbarFocus();
        if (target?.isConnected && document.activeElement === document.body)
          target.focus({ preventScroll: true });
      });
    },
  );
  const toolbar = (
    <div
      class="terminal-toolbar"
      data-state={ended() ? "ended" : status()}
      title={keyboardText()}
    >
      <p
        class="terminal-status"
        data-state={ended() ? "ended" : status()}
        role="status"
        tabindex="-1"
        ref={(element) => (statusText = element)}
      >
        {strings.terminal.state[ended() ? "ended" : status()]}
      </p>
      {/* An ended session has nothing to detach from (ADE-66 review N3). */}
      <Show
        when={status() !== "attaching" && !(ended() && status() === "attached")}
      >
        <button
          ref={(element) => {
            attachButton = element;
          }}
          class={
            status() === "attached"
              ? "quiet icon-button terminal-attach"
              : "quiet terminal-attach"
          }
          type="button"
          aria-label={
            status() === "attached"
              ? strings.terminal.detach
              : strings.terminal.attach
          }
          title={
            status() === "attached"
              ? strings.terminal.detach
              : strings.terminal.attach
          }
          onClick={toggle}
        >
          <Show
            when={status() === "attached"}
            fallback={strings.terminal.attach}
          >
            <UnplugIcon />
          </Show>
        </button>
      </Show>
      <Show when={agentOutput() && status() !== "attaching"}>
        <button
          ref={(element) => (actionsButton = element)}
          class="quiet terminal-output-toggle"
          type="button"
          aria-label={strings.terminal.output.title}
          title={strings.terminal.output.title}
          aria-controls={actionsOpen() ? actionsId : undefined}
          aria-expanded={actionsOpen() ? "true" : "false"}
          onClick={() => (actionsOpen() ? closeActions() : showActions())}
        >
          <ListIcon />
          <span aria-hidden="true">{strings.terminal.output.short}</span>
        </button>
      </Show>
    </div>
  );

  return (
    <>
      <p id={keyboardHelp} class="terminal-shortcuts visually-hidden">
        {keyboardText()}
      </p>
      <div
        class="terminal-display"
        data-tools-in-header={toolsInHeader() ? "" : undefined}
        data-actions={actionsOpen() ? "open" : undefined}
      >
        <Show when={!signInEnded()}>
          <Show when={toolsInHeader()} fallback={toolbar} keyed>
            {(mount) => <Portal mount={mount}>{toolbar}</Portal>}
          </Show>
        </Show>
        <div
          class="terminal-screen"
          ref={(element) => {
            screen = element;
          }}
          data-renderer={renderer()}
          data-attachment={status()}
          data-size-owner={owner() ? "true" : "false"}
          data-cols={size().cols}
          data-rows={size().rows}
        >
          <Show when={!hasOutput()}>
            <p class="terminal-empty" role="status">
              {cutOff() && !ended()
                ? strings.handover.disconnected
                : silent() && !ended() && status() === "error"
                  ? strings.core.noCore.desktop.no_answer[0]
                  : strings.terminal.emptyScreen[ended() ? "ended" : status()]}
            </p>
          </Show>
          <div
            class="terminal-mount"
            ref={(element) => {
              host = element;
            }}
          />
        </div>
        <Show when={sizeNote()}>
          {(note) => (
            <p class="terminal-size-note" role="status">
              {note()}
            </p>
          )}
        </Show>
        <Show when={copyNotice()}>
          {(notice) => (
            <div class="terminal-copy">
              <p role="status">{strings.terminal.programCopy[notice().kind]}</p>
              <Show when={notice().kind !== "copied"}>
                <div class="terminal-copy-buttons">
                  <Show when={offeredText()}>
                    {(text) => (
                      <button
                        type="button"
                        onClick={() => void copyOffered(text())}
                      >
                        {strings.terminal.output.copyCommand}
                      </button>
                    )}
                  </Show>
                  <button class="quiet" type="button" onClick={dismissCopy}>
                    {strings.terminal.output.close}
                  </button>
                </div>
              </Show>
            </div>
          )}
        </Show>
        <Show when={mounted()?.terminal} keyed>
          {(terminal) => (
            <Show when={terminal.screenElement}>
              {(screen) => (
                <LinkActions
                  terminal={terminal}
                  screen={screen()}
                  client={props.client}
                  terminalId={props.terminalId}
                  copy={(value) => {
                    programCopies++;
                    void copyOffered(value, false);
                  }}
                  onTap={(take) => (takeTap = take)}
                />
              )}
            </Show>
          )}
        </Show>
        <Show when={agentOutput() && actionsOpen()}>
          <aside
            class="terminal-output"
            ref={(element) => (actionsPanel = element)}
          >
            <OutputActions
              id={actionsId}
              items={actions()}
              current={currentAction}
              close={closeActions}
            />
          </aside>
        </Show>
      </div>
      <Show
        when={
          touchPhone() &&
          !ended() &&
          offersAnswers(props.client) &&
          props.terminalId
        }
        keyed
      >
        {(id) => (
          <AnswerStrip
            client={props.client}
            terminalId={id}
            waits={props.waits}
            agentState={props.agentState}
            taps={taps}
            refused={refused()}
            onRefused={setRefused}
          />
        )}
      </Show>
      <Show
        when={
          asksInTerminal(props.waits) || (!ended() && refused() === "several")
        }
      >
        <QuestionKeys
          disabled={!takesKeys()}
          begin={(key) => taps.begin(key, props.waits?.id)}
          press={pressKey}
        />
      </Show>
      {inputError() && !ended() && (
        <p role="alert" class="terminal-error">
          {strings.terminal.inputError}
        </p>
      )}
    </>
  );
}
