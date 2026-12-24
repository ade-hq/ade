// ADE-618: the words of the macOS menu bar, and what the page tells it.
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { appName } from "../i18n/app-name";
import { catalogs, setLanguage } from "../strings";
import { menuWords, tellDesktopMenu } from "./desktop-menu";

const bridge = vi.hoisted(() => ({
  Channel: class {},
  invoke: vi.fn<(command: string, args?: unknown) => Promise<unknown>>(
    async () => null,
  ),
  isTauri: vi.fn<() => boolean>(() => true),
}));
vi.mock("@tauri-apps/api/core", () => bridge);
/** Stands in for the page's dialogs. */
const dialog = vi.hoisted((): { kept: () => boolean } => ({
  kept: () => false,
}));
vi.mock("../actions/dialog-keys", () => ({
  watchDialogKeys: () => () => dialog.kept(),
}));

beforeEach(() => {
  bridge.invoke.mockClear();
  bridge.isTauri.mockReturnValue(true);
  dialog.kept = () => false;
  setLanguage("en");
  flush();
});
afterEach(() => {
  setLanguage("en");
  flush();
});

/** What the page told under a command, in order. */
const told = (command: string) =>
  bridge.invoke.mock.calls
    .filter(([name]) => name === command)
    .map(([, args]) => args);

test("the menu has the same items in both languages, each with a text", () => {
  expect(Object.keys(menuWords.ru)).toEqual(Object.keys(menuWords.en));
  for (const words of Object.values(menuWords))
    for (const [item, text] of Object.entries(words))
      expect(text.trim(), item).not.toBe("");
});

test("the menu's own items are named as the window names them", () => {
  const { en, ru } = catalogs;
  expect(menuWords.ru.settings).toBe(`${ru.shell.sections.settings}…`);
  expect(menuWords.ru.newTerminal).toBe(ru.actions.labels.terminalNew);
  expect(menuWords.ru.palette).toBe(`${ru.shell.search.label}…`);
  // An English menu capitalises each word; the window does not.
  const plain = (text: string) => text.toLowerCase();
  expect(menuWords.en.settings).toBe(`${en.shell.sections.settings}…`);
  expect(plain(menuWords.en.newTerminal)).toBe(
    plain(en.actions.labels.terminalNew),
  );
  expect(plain(menuWords.en.palette)).toBe(`${plain(en.shell.palette.title)}…`);
});

test("the items that name the app use its name", () => {
  for (const words of Object.values(menuWords))
    for (const item of ["about", "hide", "quit"] as const)
      expect(words[item]).toContain(appName);
});

test("English keeps the names the packaged macOS check chooses", () => {
  // scripts/macos-launch.mjs finds these menus and items by their text.
  expect(menuWords.en).toMatchObject({
    file: "File",
    newTerminal: "New Terminal",
    view: "View",
    palette: "Command Palette…",
  });
});

test("the menu follows the window's language", () => {
  createRoot((dispose) => {
    tellDesktopMenu("mac", () => false);
    flush();
    expect(told("window_menu_words")).toEqual([{ words: menuWords.en }]);
    setLanguage("ru");
    flush();
    expect(told("window_menu_words")).toEqual([
      { words: menuWords.en },
      { words: menuWords.ru },
    ]);
    // The core's settings are read again every two seconds.
    setLanguage("ru");
    flush();
    expect(told("window_menu_words")).toHaveLength(2);
    dispose();
  });
});

test("«New Terminal» follows ⌘T, and waits while a dialog keeps the keys", () => {
  createRoot((dispose) => {
    const [canOpen, setCanOpen] = createSignal(false);
    const [kept, setKept] = createSignal(false);
    dialog.kept = kept;
    const last = () => told("window_menu_new_terminal").at(-1);
    tellDesktopMenu("mac", canOpen);
    flush();
    expect(last()).toEqual({ ready: false });
    setCanOpen(true);
    flush();
    expect(last()).toEqual({ ready: true });
    setKept(true);
    flush();
    expect(last()).toEqual({ ready: false });
    setKept(false);
    flush();
    expect(last()).toEqual({ ready: true });
    expect(told("window_menu_new_terminal")).toHaveLength(4);
    dispose();
  });
});

test("a system without a menu bar, and a browser, are told nothing", () => {
  createRoot((dispose) => {
    tellDesktopMenu("other", () => true);
    bridge.isTauri.mockReturnValue(false);
    tellDesktopMenu("mac", () => true);
    flush();
    expect(bridge.invoke).not.toHaveBeenCalled();
    dispose();
  });
});
