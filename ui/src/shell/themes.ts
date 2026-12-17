// The theme registry (ADE-11 base, lead decision 42). Each theme is one CSS
// block of tokens under `:root[data-theme="<id>"]`: `dark` and `light`
// (ADE-204). The owner picks one in «Настройки», or «Как в системе», the
// default, which follows the system's colour scheme and falls back to dark
// when the system states none. The choice is the registry setting `theme`,
// which the core keeps with the other interface settings (core-ipc 20). The
// device keeps the last choice it applied in its own storage, so the boot
// script in `index.html` applies it before the first paint by the same rule,
// before the core answers; this module takes over once the app loads.
import { createSignal } from "solid-js";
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

/** This device's copy of the choice, which `index.html` reads first. */
export const themeKey = "ade.ui.theme.v1";

export function isThemeChoice(value: unknown): value is ThemeChoice {
  return value === "auto" || themeChoices.some((choice) => choice === value);
}

/**
 * The theme a choice shows. `system` is the system's scheme, `null` where
 * the system states none, and then the theme is dark.
 */
export function resolveTheme(
  choice: ThemeChoice,
  system: ThemeId | null,
): ThemeId {
  if (choice !== "system") return system ?? choice;
  return system === "light" ? defaultTheme : "light";
}

const schemeQueries: readonly [ThemeId, string][] = [
  ["dark", "(prefers-color-scheme: dark)"],
  ["light", "(prefers-color-scheme: light)"],
];

/** The system's colour scheme, or `null` where it states none. */
function systemTheme(): ThemeId | null {
  if (typeof matchMedia !== "function") return null;
  return (
    schemeQueries.find(([, query]) => matchMedia(query).matches)?.[0] ?? null
  );
}

function savedChoice(): ThemeChoice {
  try {
    const saved = localStorage.getItem(themeKey);
    if (isThemeChoice(saved)) return saved;
  } catch {
    // Storage can be unavailable in the webview or browser.
  }
  return "system";
}

// Plain values for the rule, signals for the screens that show the result.
let choice = savedChoice();
let system = systemTheme();
let watching = false;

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
  selectActiveTheme(theme);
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
    matchMedia(query).addEventListener("change", () => {
      system = systemTheme();
      show();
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
