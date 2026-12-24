// The theme registry (ADE-11 base, lead decision 42). Each theme is one CSS
// block of tokens under `:root[data-theme="<id>"]`: `dark` and `light`
// (ADE-204). The owner picks one in «Настройки», or «Как в системе», the
// default, which follows the system's colour scheme and falls back to dark
// when the system states none. The choice is the registry setting `theme`,
// which the core keeps with the other interface settings (core-ipc 20). The
// device keeps the last choice it applied in its own storage, so the script
// `theme-boot.js` in each entry page applies it before the first paint by the
// same rule, before the core answers; this module takes over once the app
// loads. A desktop window whose frame the system draws, on Windows and macOS,
// hears the choice from here, and its frame takes the same theme (ADE-608).
import { invoke } from "@tauri-apps/api/core";
import { createSignal } from "solid-js";
import { desktopWindow, isStatedScheme, type StatedScheme } from "../desktop";
import "./themes/dark.css";
import "./themes/light.css";

export const themes = [
  { id: "dark", colorScheme: "dark" },
  { id: "light", colorScheme: "light" },
] as const;

export type ThemeId = (typeof themes)[number]["id"];

/** The theme when nothing else decides: no stored choice and no system scheme. */
export const defaultTheme: ThemeId = "dark";

/** What «Настройки» offers: a theme, or the system's colour scheme. */
export const themeChoices = ["dark", "light", "system"] as const;

export type ThemeChoice = (typeof themeChoices)[number];

/** This device's copy of the choice, which `theme-boot.js` reads first. */
export const themeKey = "ade.ui.theme.v1";

export function isThemeChoice(value: unknown): value is ThemeChoice {
  return themeChoices.some((choice) => choice === value);
}

/**
 * The theme a choice shows. `system` is the system's scheme, `null` where
 * the system states none, and then the theme is dark.
 */
export function resolveTheme(
  choice: ThemeChoice,
  system: ThemeId | null,
): ThemeId {
  if (choice !== "system") return choice;
  return system ?? defaultTheme;
}

/**
 * The system's colour scheme, or `null` where it states none. The desktop
 * window says which it is. A page alone cannot tell: its media query answers
 * light both for light and for no preference.
 */
export function systemScheme(
  stated: StatedScheme | null,
  media: ThemeId | null,
): ThemeId | null {
  if (stated === "none") return null;
  return stated ?? media;
}

const schemeQueries: readonly [ThemeId, string][] = [
  ["dark", "(prefers-color-scheme: dark)"],
  ["light", "(prefers-color-scheme: light)"],
];

let stated = desktopWindow()?.colorScheme ?? null;

function systemTheme(): ThemeId | null {
  const media =
    typeof matchMedia === "function"
      ? schemeQueries.find(([, query]) => matchMedia(query).matches)?.[0]
      : undefined;
  return systemScheme(stated, media ?? null);
}

/** The device's copy, or `null` where it has none or cannot be read. */
function savedChoice(): ThemeChoice | null {
  try {
    const saved = localStorage.getItem(themeKey);
    if (isThemeChoice(saved)) return saved;
  } catch {
    // Storage can be unavailable in the webview or browser.
  }
  return null;
}

// Plain values for the rule, signals for the screens that show the result.
let choice: ThemeChoice = savedChoice() ?? "system";
let system = systemTheme();
let watching = false;
/** The choice the window's frame has. */
let framed: ThemeChoice | undefined;

const [themeChoice, selectThemeChoice] = createSignal<ThemeChoice>(choice);
const [activeTheme, selectActiveTheme] = createSignal<ThemeId>(
  resolveTheme(choice, system),
);
/** The owner's choice in «Настройки». */
export { themeChoice };
/** The theme in force; the terminal recolours itself when it changes. */
export { activeTheme };

function show(): void {
  const theme = resolveTheme(choice, system);
  document.documentElement.dataset.theme = theme;
  // The browser's own parts of the page: its bars, scrollbars and controls.
  setMeta("color-scheme", theme);
  setMeta("theme-color", themeToken("--canvas"));
  selectActiveTheme(theme);
  frameWindow();
}

// The core's settings are read again every two seconds, so only a change is
// told (app/src-tauri/src/window_frame.rs, `window_theme`). On macOS the system
// still draws the frame around the page's own header (ADE-199).
function frameWindow(): void {
  const desktop = desktopWindow();
  const systemFrame =
    desktop !== null && (!desktop.ownFrame || desktop.trafficLights);
  if (!systemFrame || choice === framed) return;
  framed = choice;
  invoke("window_theme", { choice }).catch((error: unknown) =>
    console.error("window frame theme not set", error),
  );
}

function setMeta(name: string, content: string): void {
  if (content)
    document
      .querySelector(`meta[name="${name}"]`)
      ?.setAttribute("content", content);
}

// The phone's first page and the app it loads each hold this module, so the
// choice is read again: the other copy may have changed it.
function systemChanged(): void {
  choice = savedChoice() ?? choice;
  selectThemeChoice(choice);
  system = systemTheme();
  show();
}

/**
 * Put the chosen theme's tokens in force for the whole document, and follow
 * the system's scheme from now on while the choice is «Как в системе».
 */
export function applyTheme(): void {
  show();
  if (watching || typeof matchMedia !== "function") return;
  watching = true;
  for (const [, query] of schemeQueries)
    matchMedia(query).addEventListener("change", systemChanged);
  // The desktop window sends the scheme it reads from the system, once the
  // page has loaded and on each change (app/src-tauri/src/window_frame.rs).
  window.addEventListener("ade-color-scheme", (event) => {
    const detail: unknown = event instanceof CustomEvent ? event.detail : null;
    if (!isStatedScheme(detail)) return;
    stated = detail;
    systemChanged();
  });
}

/** Shows the owner's choice at once and keeps this device's copy of it. */
export function setThemeChoice(value: string): void {
  if (!isThemeChoice(value)) return;
  choice = value;
  selectThemeChoice(value);
  show();
  try {
    localStorage.setItem(themeKey, value);
  } catch {
    // The choice still applies to this window.
  }
}

/** A token's value as the document has it now, for code that needs a colour. */
export function themeToken(name: `--${string}`): string {
  return getComputedStyle(document.documentElement)
    .getPropertyValue(name)
    .trim();
}
