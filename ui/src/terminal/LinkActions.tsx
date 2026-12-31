// An address click opens the browser or the link menu. A drag keeps xterm's
// selection or mouse reporting (core-ipc.md 4.5.15).
import { invoke, isTauri } from "@tauri-apps/api/core";
import type { Terminal } from "@xterm/xterm";
import { Show, createEffect, createSignal, onSettled } from "solid-js";
import { detectPlatform } from "../actions/keys";
import {
  ChooseEditor,
  editorChoice,
  editorSupported,
  type EditorChoice,
} from "../core/Editor";
import type { CoreClient } from "../ipc/client";
import {
  onHost,
  splitPlace,
  webTarget,
  type FilePlace,
} from "../output/detect";
import { openAddress } from "../output/open";
import { useNotice } from "../shell/notice";
import { strings } from "../strings";
import { createPhone } from "../team/TaskParts";
import {
  addressMayContinue,
  brokenPathsAt,
  linkAt,
  linkPress,
  wholeLinksAt,
  type TerminalLink,
} from "./links";
import "./link-actions.css";

const text = strings.terminal.links;
const output = strings.terminal.output;
const clickSlop = 4;

/** A link, and the row it was pressed in, in the window's pixels. */
type Pressed = {
  link: TerminalLink;
  x: number;
  top: number;
  bottom: number;
  touch: boolean;
};
type FileToOpen = { file: string; place?: FilePlace };

export function LinkActions(props: {
  terminal: Terminal;
  screen: HTMLElement;
  client: CoreClient;
  terminalId: string;
  copy: (value: string) => void;
  /** Takes the way to offer ADE a tap before the program hears of it. */
  onTap: (take: (x: number, y: number) => boolean) => void;
}) {
  const desktop = isTauri();
  const notice = useNotice();
  const [pressed, setPressed] = createSignal<Pressed>();
  const [unopened, setUnopened] = createSignal<FileToOpen>();
  let focusedBefore = false;
  /** The joined paths that have a file: xterm asks again at every drawing. */
  const joined = new Set<string>();

  function show(link: TerminalLink, x: number, y: number, touch: boolean) {
    const { terminal, screen } = props;
    const box = screen.getBoundingClientRect();
    const height = box.height / terminal.rows;
    const top = box.top + Math.floor((y - box.top) / height) * height;
    focusedBefore = document.activeElement === terminal.textarea;
    setPressed({ link, x, top, bottom: top + height, touch });
  }

  function close(refocus: boolean) {
    setPressed(undefined);
    // On a phone the focus opens the keyboard, so it only comes back.
    if (refocus && focusedBefore) props.terminal.focus();
  }

  /** Null when the project's folders have no such file. */
  async function findFile(link: TerminalLink): Promise<string | null> {
    const { path } = splitPlace(link.value);
    const { file } = await props.client.request("terminal.file", {
      terminal_id: props.terminalId,
      path,
    });
    return file;
  }

  async function startEditor(editor: EditorChoice, target: FileToOpen) {
    try {
      await invoke("open_file", { ...editor, ...target });
    } catch {
      notice.say(text.openFailed);
    }
  }

  function openFile(target: FileToOpen) {
    const editor = editorChoice();
    if (editor) void startEditor(editor, target);
    else setUnopened(target);
  }

  async function openLink(url: URL, value: string) {
    if (!(await openAddress(value, url, desktop)))
      notice.say(output.openFailed);
  }

  const opensFiles = () =>
    desktop &&
    editorSupported() &&
    props.client.welcome.features.includes("terminal_files");

  const canOpenAddress = (link: TerminalLink, url: URL) =>
    link.label === undefined &&
    !addressMayContinue(props.terminal, link) &&
    (desktop || !onHost(url));

  /** Whether a path that the program broke into lines has a file when joined. */
  async function exists(link: TerminalLink): Promise<boolean> {
    if (joined.has(link.value)) return true;
    if (!opensFiles()) return false;
    const file = await findFile(link).catch(() => null);
    if (file !== null) joined.add(link.value);
    return file !== null;
  }

  /** Opens it without the menu, or leaves it to the menu to say why not. */
  function openAtOnce(link: TerminalLink, x: number, y: number) {
    const menu = () => show(link, x, y, false);
    // The person has not seen where these words lead.
    if (link.label !== undefined) return menu();
    if (link.kind === "path") {
      if (!opensFiles()) return menu();
      void findFile(link).then((file) => {
        if (file) openFile({ file, place: splitPlace(link.value).place });
        else menu();
      }, menu);
      return;
    }
    const url = webTarget(link.value);
    if (!url || !canOpenAddress(link, url)) return menu();
    void openLink(url, link.value);
  }

  onSettled(() => {
    const { terminal, screen } = props;
    const page = screen.ownerDocument;
    const mac = detectPlatform(navigator) === "mac";
    const mouseTaken = () => terminal.modes.mouseTrackingMode !== "none";
    let press: ReturnType<typeof linkPress>;
    let addressPress:
      | {
          event: MouseEvent;
          link: TerminalLink;
          action: "menu" | "open";
          deferred: boolean;
          terminalId: string;
        }
      | undefined;
    let replayed: MouseEvent | undefined;

    function addressAt({ clientX, clientY }: MouseEvent) {
      const box = screen.getBoundingClientRect();
      const x = (clientX - box.left) / box.width;
      const y = (clientY - box.top) / box.height;
      if (!(x >= 0 && x < 1 && y >= 0 && y < 1)) return;
      const link = linkAt(
        terminal,
        Math.floor(x * terminal.cols),
        terminal.buffer.active.viewportY + Math.floor(y * terminal.rows),
      );
      if (link?.kind === "link" && webTarget(link.value)) return link;
    }

    function onPress(event: MouseEvent) {
      if (event === replayed) return;
      const taken = mouseTaken();
      // Alt with a click moves a shell's cursor by arrow keys. A program that
      // takes the mouse must not get them for a press that is not its own.
      terminal.options.altClickMovesCursor = !taken;
      if (event.button === 0) addressPress = undefined;
      const link = event.button === 0 && event.detail <= 1 && addressAt(event);
      press = link ? undefined : linkPress(event, mac, taken);
      if (!link) return;
      const action = linkPress(event, mac, taken, "web");
      if (!action) return;
      const deferred = taken || action === "menu";
      addressPress = {
        event,
        link,
        action,
        deferred,
        terminalId: props.terminalId,
      };
      if (!deferred) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      terminal.focus();
    }

    function handToXterm(event: MouseEvent) {
      // This goes through xterm's usual press handler before the real move
      // reaches its document listener. xterm supplies the mode and encoding.
      replayed = new MouseEvent("mousedown", event);
      screen.dispatchEvent(replayed);
      replayed = undefined;
    }

    function movedPastClickSlop(start: MouseEvent, end: MouseEvent) {
      return (
        Math.abs(start.clientX - end.clientX) > clickSlop ||
        Math.abs(start.clientY - end.clientY) > clickSlop
      );
    }

    function onMove(event: MouseEvent) {
      const start = addressPress;
      if (!start) return;
      if (!movedPastClickSlop(start.event, event)) {
        // xterm already has the ordinary selection anchor. Keep this move
        // from extending the selection until the pointer starts a drag.
        if (!start.deferred && event.buttons & 1) event.stopPropagation();
        return;
      }
      addressPress = undefined;
      if (
        start.deferred &&
        event.buttons & 1 &&
        start.terminalId === props.terminalId
      )
        handToXterm(start.event);
    }

    function onRelease(event: MouseEvent) {
      if (event.button !== 0 || !addressPress) return;
      const start = addressPress;
      addressPress = undefined;
      if (start.terminalId !== props.terminalId) return;
      if (movedPastClickSlop(start.event, event)) {
        if (start.deferred) handToXterm(start.event);
        return;
      }
      if (start.deferred) {
        event.preventDefault();
        event.stopImmediatePropagation();
      }
      if (!(event.target instanceof Node) || !screen.contains(event.target))
        return;
      const link = addressAt(event);
      if (
        !link ||
        link.value !== start.link.value ||
        link.label !== start.link.label ||
        link.range.start.x !== start.link.range.start.x ||
        link.range.start.y !== start.link.range.start.y ||
        link.range.end.x !== start.link.range.end.x ||
        link.range.end.y !== start.link.range.end.y
      )
        return;
      if (start.action === "open")
        openAtOnce(link, event.clientX, event.clientY);
      else show(link, event.clientX, event.clientY, false);
    }

    const cancelPress = () => (addressPress = undefined);

    function activate(event: MouseEvent, link: TerminalLink) {
      // A press that moved over the text has selected it.
      if (!press || event.button !== 0 || terminal.hasSelection()) return;
      if (press === "open") openAtOnce(link, event.clientX, event.clientY);
      else show(link, event.clientX, event.clientY, false);
    }

    let hovered: TerminalLink | undefined;
    function title() {
      if (!hovered) return;
      const selectionKey = mac ? "⌥" : "Shift";
      const url = hovered.kind === "link" && webTarget(hovered.value);
      if (url) {
        const key = mouseTaken() ? selectionKey : mac ? "⇧⌘" : "Ctrl+Shift";
        screen.title = canOpenAddress(hovered, url)
          ? text.openHint(key)
          : text.menuHint;
      } else if (mouseTaken()) screen.title = text.hint(selectionKey);
      else screen.removeAttribute("title");
    }
    function hover(link: TerminalLink) {
      hovered = link;
      title();
    }
    function leave() {
      hovered = undefined;
      screen.removeAttribute("title");
    }

    props.onTap((x, y) => {
      const box = screen.getBoundingClientRect();
      const column = Math.floor(((x - box.left) / box.width) * terminal.cols);
      const row = Math.floor(((y - box.top) / box.height) * terminal.rows);
      const at = row + terminal.buffer.active.viewportY;
      const link =
        linkAt(terminal, column, at) ??
        (opensFiles()
          ? linkAt(terminal, column, at, brokenPathsAt(terminal, at))
          : undefined);
      // A phone has no Shift, so an address is ADE's in every program. A path
      // opens nothing there and stays the program's.
      if (!link || (link.kind === "path" && mouseTaken())) return false;
      void wholeLinksAt(terminal, at, exists).then((links) => {
        const whole = linkAt(terminal, column, at, links);
        if (whole) show(whole, x, y, true);
      });
      return true;
    });

    screen.addEventListener("mousedown", onPress, true);
    page.addEventListener("mousemove", onMove, true);
    page.addEventListener("mouseup", onRelease, true);
    page.defaultView?.addEventListener("blur", cancelPress);
    const parsed = terminal.onWriteParsed(title);
    terminal.options.linkHandler = {
      allowNonHttpProtocols: true,
      activate(event, uri, range) {
        const { x, y } = range.start;
        activate(
          event,
          linkAt(terminal, x - 1, y - 1) ?? {
            kind: "link",
            value: uri,
            label: "",
            range,
            own: true,
          },
        );
      },
      hover(event) {
        const link = addressAt(event);
        if (link) hover(link);
        else if (mouseTaken()) screen.title = text.hint(mac ? "⌥" : "Shift");
      },
      leave,
    };
    let asked = 0;
    const provider = terminal.registerLinkProvider({
      provideLinks(y, found) {
        const question = ++asked;
        // A question that a newer one has replaced asks the core nothing more.
        const file = async (path: TerminalLink) =>
          question === asked && exists(path);
        void wholeLinksAt(terminal, y - 1, file).then((links) => {
          // xterm would keep a late answer as that of the row it is at by now.
          if (question !== asked) return;
          found(
            links
              .filter(({ own }) => !own)
              .map((link) => ({
                range: link.range,
                text: link.value,
                activate: (event) => activate(event, link),
                hover: () => hover(link),
                leave,
              })),
          );
        });
      },
    });
    return () => {
      screen.removeEventListener("mousedown", onPress, true);
      page.removeEventListener("mousemove", onMove, true);
      page.removeEventListener("mouseup", onRelease, true);
      page.defaultView?.removeEventListener("blur", cancelPress);
      parsed.dispose();
      provider.dispose();
      leave();
    };
  });

  createEffect(
    () => props.terminalId,
    () => {
      setPressed(undefined);
      setUnopened(undefined);
      joined.clear();
    },
  );

  return (
    <>
      <Show when={pressed()} keyed>
        {(at) => (
          <LinkMenu
            at={at}
            desktop={desktop}
            find={opensFiles() ? () => findFile(at.link) : undefined}
            openAddress={(url) => {
              close(true);
              void openLink(url, at.link.value);
            }}
            openFile={(target) => {
              close(true);
              openFile(target);
            }}
            copy={() => {
              close(true);
              props.copy(at.link.value);
            }}
            close={close}
          />
        )}
      </Show>
      <Show when={unopened()} keyed>
        {(target) => (
          <ChooseEditor
            choose={(editor) => {
              setUnopened(undefined);
              void startEditor(editor, target);
            }}
            close={() => setUnopened(undefined)}
          />
        )}
      </Show>
    </>
  );
}

function LinkMenu(props: {
  at: Pressed;
  desktop: boolean;
  /** Asks the core for the file. None where files do not open. */
  find?: () => Promise<string | null>;
  openAddress: (url: URL) => void;
  openFile: (target: FileToOpen) => void;
  copy: () => void;
  close: (refocus: boolean) => void;
}) {
  const { link, x, top, bottom, touch } = props.at;
  const phone = createPhone();
  const url = link.kind === "link" ? webTarget(link.value) : undefined;
  const { place } = splitPlace(link.value);
  const hostOnly = () => !!url && !props.desktop && onHost(url);
  const [file, setFile] = createSignal<string | null>();
  const [unknown, setUnknown] = createSignal(link.kind !== "path");
  const [takesLine, setTakesLine] = createSignal(true);
  let panel!: HTMLDivElement;

  function fit() {
    const margin = 8;
    const { offsetWidth: width, offsetHeight: height } = panel;
    const lowest = window.innerHeight - margin - height;
    const above = top - 4 - height;
    const y =
      bottom + 4 <= lowest ? bottom + 4 : above >= margin ? above : lowest;
    const left = Math.min(x, window.innerWidth - margin - width);
    panel.style.left = `${Math.max(margin, left)}px`;
    panel.style.top = `${Math.max(margin, y)}px`;
  }

  onSettled(() => {
    panel.showPopover?.();
    fit();
    // A finger keeps the phone's keyboard as it was.
    if (!touch) panel.focus({ preventScroll: true });
    const outside = (event: Event) => {
      if (event.target instanceof Node && panel.contains(event.target)) return;
      props.close(false);
    };
    const resized = new ResizeObserver(fit);
    resized.observe(panel);
    window.addEventListener("resize", fit);
    document.addEventListener("pointerdown", outside, true);
    document.addEventListener("wheel", outside, {
      capture: true,
      passive: true,
    });
    if (link.kind === "path") {
      if (props.find) void props.find().then(setFile, () => setUnknown(true));
      else setUnknown(true);
      const editor = editorChoice();
      if (props.find && place && editor && editor.id !== "system")
        void invoke<boolean>("editor_takes_line", { ...editor }).then(
          setTakesLine,
          () => {},
        );
    }
    return () => {
      resized.disconnect();
      window.removeEventListener("resize", fit);
      document.removeEventListener("pointerdown", outside, true);
      document.removeEventListener("wheel", outside, true);
    };
  });

  const openFileLabel = () => {
    if (editorChoice()?.id === "system") return text.showFolder;
    return place && takesLine()
      ? text.openLine(place.line)
      : strings.shell.header.openIde;
  };
  const note = () => {
    if (hostOnly()) return output.hostAddress;
    if (link.kind !== "path") return;
    if (!props.desktop) return output.hostFile;
    if (file() === null) return text.outside;
    return takesLine() ? undefined : text.noLine;
  };

  return (
    <div
      ref={(element) => (panel = element)}
      class="more-menu-list link-menu"
      popover="manual"
      role="group"
      aria-label={link.kind === "path" ? text.file : text.address}
      tabindex="-1"
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.preventDefault();
        event.stopPropagation();
        props.close(true);
      }}
      onFocusOut={(event) => {
        const next = event.relatedTarget;
        if (next instanceof Node && !panel.contains(next)) props.close(false);
      }}
    >
      <p class="link-menu-target" dir="ltr" translate="no">
        {link.value}
      </p>
      <Show when={!hostOnly() && url}>
        {(target) => (
          <button type="button" onClick={() => props.openAddress(target())}>
            {!props.desktop && phone() ? output.openPhone : output.openBrowser}
          </button>
        )}
      </Show>
      <Show when={!unknown() && file() !== null}>
        <button
          type="button"
          disabled={!file()}
          onClick={() => {
            const found = file();
            if (found) props.openFile({ file: found, place });
          }}
        >
          {openFileLabel()}
        </button>
      </Show>
      <Show when={note()}>{(words) => <p>{words()}</p>}</Show>
      <button type="button" onClick={props.copy}>
        {link.kind === "path" ? output.copyPath : output.copyLink}
      </button>
    </div>
  );
}
