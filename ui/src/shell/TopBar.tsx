// The window's top bar: ADE's mark, project search, commands,
// voice input and notifications. On a phone the sections open from the menu
// button and search from its own button, so one row stays enough. In the
// desktop window without a system title bar it is the window's header too:
// its empty space moves the window and the window buttons sit at its right.
import {
  Show,
  createEffect,
  createSignal,
  createUniqueId,
  onCleanup,
  onSettled,
} from "solid-js";
import type { JSX } from "@solidjs/web";
import { desktopWindow } from "../desktop";
import { strings } from "../strings";
import {
  AdeMark,
  BellIcon,
  CommandPaletteIcon,
  MenuIcon,
  SearchIcon,
  VoiceIcon,
} from "./icons";
import { useNotice } from "./notice";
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
  const ownFrame = desktopWindow()?.ownFrame === true;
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

  /**
   * ADE-73 review B3: on a phone the bar and the project's header stay at the
   * top; the project's header sits under the bar, whose height a search row
   * can change.
   */
  let header: HTMLElement | undefined;
  onSettled(() => {
    if (!header) return;
    const bar = header;
    const root = document.documentElement;
    const observer = new ResizeObserver(() =>
      root.style.setProperty(
        "--app-header-block-size",
        `${bar.getBoundingClientRect().height}px`,
      ),
    );
    observer.observe(bar);
    onCleanup(() => {
      observer.disconnect();
      root.style.removeProperty("--app-header-block-size");
    });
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
      data-own-frame={ownFrame ? "" : undefined}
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
        <button
          type="button"
          class="icon-button"
          aria-label={text.voice}
          onClick={() => notice.say(text.later.voice)}
        >
          <VoiceIcon />
        </button>
        <button
          type="button"
          class="icon-button topbar-bell"
          aria-label={text.notificationsNew}
          onClick={() => notice.say(text.later.notifications)}
        >
          <BellIcon />
          <span class="topbar-dot" aria-hidden="true" />
        </button>
      </div>
      <Show when={ownFrame}>
        <WindowControls />
      </Show>
    </header>
  );
}
