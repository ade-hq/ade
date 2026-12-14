// The theme registry (ADE-11 base, lead decision 42). Each theme is one CSS
// block of tokens under `:root[data-theme="<id>"]`; `dark` is the default.
// `stage` is the ADE-201 concept's palette, which only the `?concept=stage`
// flag applies (concept.ts). A theme picker arrives with ADE-11.
import "./themes/dark.css";
import "./themes/stage.css";

export const themes = [
  { id: "dark", colorScheme: "dark" },
  { id: "stage", colorScheme: "dark" },
] as const;

export type ThemeId = (typeof themes)[number]["id"];

export const defaultTheme: ThemeId = "dark";

/** Put the theme's tokens in force for the whole document. */
export function applyTheme(id: ThemeId = defaultTheme): void {
  document.documentElement.dataset.theme = id;
}

/** A token's value as the document has it now, for code that needs a colour. */
export function themeToken(name: `--${string}`): string {
  return getComputedStyle(document.documentElement)
    .getPropertyValue(name)
    .trim();
}
