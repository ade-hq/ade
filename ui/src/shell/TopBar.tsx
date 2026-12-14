// The window's top bar: ADE's mark, project search, commands,
// voice input and notifications. On a phone the sections open from the menu
// button and search from its own button, so one row stays enough. In the
// desktop window without a system title bar it is the window's header too:
// its empty space moves the window and the window buttons sit at its right,
// or on macOS the system's traffic lights at its start (ADE-199).
import {
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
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
  query: string;
  onQuery: (query: string) => void;
  searchRequest: number;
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
  const inputId = createUniqueId();
  const scopeId = createUniqueId();
  const [searchOpen, setSearchOpen] = createSignal(false);
  let input: HTMLInputElement | undefined;

  const focusSearch = () => {
    setSearchOpen(true);
    onSettled(() => {
      input?.focus();
      input?.select();
    });
  };

  /** ADE-73 review B3: on a phone the bar stays at the top (sticky.ts). */
  let header: HTMLElement | undefined;
  onSettled(() => {
    if (header) measureSticky(header, "--app-header-block-size");
  });

  createEffect(
    () => props.searchRequest,
    (request) => {
      if (request) focusSearch();
    },
  );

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
      <form
        role="search"
        class="topbar-search"
        data-open={searchOpen() || props.query ? "" : undefined}
        onSubmit={(event) => event.preventDefault()}
      >
        <label class="visually-hidden" for={inputId}>
          {text.search.label}
        </label>
        <SearchIcon />
        <input
          id={inputId}
          ref={(element) => (input = element)}
          type="search"
          autocomplete="off"
          enterkeyhint="search"
          spellcheck={false}
          placeholder={text.search.placeholder}
          aria-describedby={scopeId}
          value={props.query}
          onInput={(event) => props.onQuery(event.currentTarget.value)}
          onBlur={() => setSearchOpen(false)}
        />
        <span id={scopeId} class="visually-hidden">
          {text.search.scope}
        </span>
        <kbd class="topbar-kbd" aria-hidden="true">
          {text.palette.shortcut}
        </kbd>
      </form>
      <Show when={props.demo}>
        <div class="topbar-demo">{props.demo}</div>
      </Show>
      <div class="topbar-actions">
        <button
          type="button"
          class="icon-button topbar-search-toggle"
          aria-label={text.search.open}
          onClick={() => focusSearch()}
        >
          <SearchIcon />
        </button>
        <button
          type="button"
          class="icon-button"
          aria-label={text.palette.title}
          aria-haspopup="dialog"
          aria-controls={props.paletteId}
          aria-keyshortcuts="Control+K Meta+K"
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
