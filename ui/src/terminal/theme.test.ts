// ADE-280: the terminal theme reaches xterm in a form xterm parses. xterm 6's
// colour parser (css.toColor) takes #rgb, #rgba, #rrggbb, #rrggbbaa and comma
// rgb()/rgba() directly; anything else goes through a canvas, which rejects
// every colour with alpha below 255, and xterm then uses its default colour
// without a word. The tokens are read from the theme file, as the document
// has them; Vitest loads no stylesheet.
import { readFileSync } from "node:fs";
import { expect, test, vi } from "vitest";
import { terminalTheme } from "./theme";

// Vitest lifts these two above the imports.
const tokens = vi.hoisted(() => new Map<string, string>());
vi.mock("../shell/themes", () => ({
  themeToken: (name: string) => tokens.get(name) ?? "",
}));

const css = readFileSync(
  new URL("../shell/themes/dark.css", import.meta.url),
  "utf8",
);
for (const [, name, value] of css.matchAll(/(--terminal-[\w-]+):\s*([^;]+);/g))
  if (name && value) tokens.set(name, value.trim());

const parsed = [
  /^#[\da-f]{3,4}$/i,
  /^#[\da-f]{6}$/i,
  /^#[\da-f]{8}$/i,
  /^rgba?\(\s*\d{1,3}\s*,\s*\d{1,3}\s*,\s*\d{1,3}\s*(,\s*(0|1|\d?\.\d+)\s*)?\)$/,
];

test("every colour of the terminal theme is one xterm parses", () => {
  const theme = Object.entries(terminalTheme());
  // Background, foreground, cursor and its accent, two selections, three
  // scrollbar states, the ruler's edge and the 16 ANSI colours.
  expect(theme).toHaveLength(26);
  for (const [key, value] of theme) {
    expect(typeof value, key).toBe("string");
    const colour = String(value);
    expect(
      parsed.some((form) => form.test(colour)),
      `${key}: "${colour}"`,
    ).toBe(true);
  }
});

test("the selection and scrollbar colours stay translucent", () => {
  const theme = terminalTheme();
  expect({
    selectionBackground: theme.selectionBackground,
    selectionInactiveBackground: theme.selectionInactiveBackground,
    scrollbarSliderBackground: theme.scrollbarSliderBackground,
    scrollbarSliderHoverBackground: theme.scrollbarSliderHoverBackground,
    scrollbarSliderActiveBackground: theme.scrollbarSliderActiveBackground,
  }).toEqual({
    selectionBackground: "#8f72ff66",
    selectionInactiveBackground: "#8f72ff38",
    scrollbarSliderBackground: "#ffffff24",
    scrollbarSliderHoverBackground: "#ffffff3d",
    scrollbarSliderActiveBackground: "#ffffff52",
  });
});

test("the scrollbar's ruler has no visible edge", () => {
  const theme = terminalTheme();
  expect(theme.background).toMatch(/^#[\da-f]{6}$/i);
  expect(theme.overviewRulerBorder).toBe(theme.background);
});
