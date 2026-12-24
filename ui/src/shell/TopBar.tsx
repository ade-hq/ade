// The window's top bar: ADE's mark, «Поиск и команды», voice input and
// notifications. The search field opens the command palette (ADE-281); on a
// phone the palette's button stands for it and the sections open from the
// menu button, so one row stays enough. In the desktop window without a
// system title bar it is the window's header too: its empty space moves the
// window and the window buttons sit at its right, or on macOS the system's
// traffic lights at its start (ADE-199).
import { Show, createUniqueId, onSettled } from "solid-js";
import type { JSX } from "@solidjs/web";
import { shortcutAria, shortcutLabel } from "../actions/keys";
import type { Platform } from "../actions/types";
import { CurrentRestoreSummary } from "../core/RestoreSummary";
import { useCore } from "../core/parts";
import { desktopWindow } from "../desktop";
import { strings } from "../strings";
import { measureSticky } from "./sticky";
import {
  AdeMark,
  BellIcon,
  CommandPaletteIcon,
  MenuIcon,
  SearchIcon,
  VoiceIcon,
} from "./icons";
import { useNotice } from "./notice";
import { showPlaceholderControls } from "./placeholder-controls";
import {
  WindowControls,
  doubleClickHeader,
  pressHeader,
} from "./WindowControls";

const text = strings.shell;

export function TopBar(props: {
  platform: Platform;
  paletteId: string;
  onPalette: () => void;
  menuId: string;
  menuOpen: boolean;
  onMenu: () => void;
  /** The demo dataset switch and demo links: chrome of the demo build only. */
  demo?: JSX.Element;
}) {
  const notice = useNotice();
  const core = useCore();
  const hasNotices = () => (core?.restoreSummary().length ?? 0) > 0;
  const noticesTitle = createUniqueId();
  let notices: HTMLDialogElement | undefined;
  const ownFrame = desktopWindow()?.ownFrame === true;
  const trafficLights = ownFrame && desktopWindow()?.trafficLights === true;
  const keys = shortcutAria("palette", props.platform);

  /** ADE-73 review B3: on a phone the bar stays at the top (sticky.ts). */
  let header: HTMLElement | undefined;
  onSettled(() => {
    if (header) measureSticky(header, "--app-header-block-size");
  });

  return (
    <header
      class="app-header topbar"
      ref={(element) => (header = element)}
      data-own-frame={ownFrame && !trafficLights ? "" : undefined}
      data-traffic-lights={trafficLights ? "" : undefined}
      onMouseDown={ownFrame ? pressHeader : undefined}
      onDblClick={ownFrame ? doubleClickHeader : undefined}
    >
      <button
        type="button"
        class="icon-button topbar-menu"
        aria-label={text.menu}
        aria-haspopup="dialog"
        aria-expanded={props.menuOpen ? "true" : "false"}
        aria-controls={props.menuId}
        onClick={() => props.onMenu()}
      >
        <MenuIcon />
      </button>
      <h1 class="wordmark" translate="no">
        <AdeMark />
        <span>{strings.appName}</span>
      </h1>
      {/* PM read (a): the field says what the palette finds and opens it. */}
      <div role="search" class="topbar-search">
        <button
          type="button"
          class="topbar-search-field"
          aria-label={text.search.label}
          aria-haspopup="dialog"
          aria-controls={props.paletteId}
          aria-keyshortcuts={keys}
          onClick={() => props.onPalette()}
        >
          <SearchIcon />
          <span class="topbar-search-text">{text.search.label}</span>
          <kbd class="topbar-kbd" aria-hidden="true">
            {shortcutLabel("palette", props.platform)}
          </kbd>
        </button>
      </div>
      <Show when={props.demo}>
        <div class="topbar-demo">{props.demo}</div>
      </Show>
      <div class="topbar-actions">
        <button
          type="button"
          class="icon-button"
          aria-label={text.palette.title}
          aria-haspopup="dialog"
          aria-controls={props.paletteId}
          aria-keyshortcuts={keys}
          title={text.palette.title}
          onClick={() => props.onPalette()}
        >
          <CommandPaletteIcon />
        </button>
        <Show when={showPlaceholderControls}>
          <button
            type="button"
            class="icon-button"
            aria-label={text.voice}
            onClick={() => notice.say(text.later.voice)}
          >
            <VoiceIcon />
          </button>
        </Show>
        <Show when={hasNotices()}>
          <button
            type="button"
            class="icon-button topbar-bell"
            aria-label={text.notificationsNew}
            aria-haspopup="dialog"
            onClick={() => notices?.showModal()}
          >
            <BellIcon />
            <span class="topbar-dot" aria-hidden="true" />
          </button>
        </Show>
      </div>
      <dialog
        class="core-dialog restore-notices"
        aria-labelledby={noticesTitle}
        ref={(element) => (notices = element)}
      >
        <h2 id={noticesTitle}>{strings.windowClose.notifications}</h2>
        <CurrentRestoreSummary />
        <form method="dialog" class="core-form-actions">
          <button type="submit" class="quiet">
            {strings.windowClose.dismissDialog}
          </button>
        </form>
      </dialog>
      <Show when={ownFrame && !trafficLights}>
        <WindowControls />
      </Show>
    </header>
  );
}
