import type { ITheme } from "@xterm/xterm";
import { themeToken, type ThemeId } from "../shell/themes";

/**
 * The contrast under which xterm lifts a text (dim text to half of it), and
 * leaves block and powerline glyphs as they are. On the dark theme 4.5 washed
 * out the colours a program chose, so it is 3 there (ADE-463).
 */
export function terminalContrast(theme: ThemeId): number {
  return theme === "dark" ? 3 : 4.5;
}

/**
 * xterm's colours from the theme's terminal tokens (shell/themes/).
 * xterm draws on a canvas, so it takes the values, read when a terminal
 * mounts and again when the theme changes (ADE-204); the 16 ANSI colours
 * replace xterm's defaults (ADE-280).
 */
export function terminalTheme(): ITheme {
  const token = (name: string) => themeToken(`--terminal-${name}`);
  const background = token("background");
  return {
    background,
    foreground: token("foreground"),
    cursor: token("cursor"),
    // The character under the block cursor takes the background's colour.
    cursorAccent: background,
    selectionBackground: token("selection"),
    selectionInactiveBackground: token("selection-inactive"),
    scrollbarSliderBackground: token("scrollbar"),
    scrollbarSliderHoverBackground: token("scrollbar-hover"),
    scrollbarSliderActiveBackground: token("scrollbar-active"),
    // xterm draws a one-pixel rule down the left edge of the scrollbar's
    // ruler in this colour, white unless set; the terminal shows none.
    overviewRulerBorder: background,
    black: token("black"),
    red: token("red"),
    green: token("green"),
    yellow: token("yellow"),
    blue: token("blue"),
    magenta: token("magenta"),
    cyan: token("cyan"),
    white: token("white"),
    brightBlack: token("bright-black"),
    brightRed: token("bright-red"),
    brightGreen: token("bright-green"),
    brightYellow: token("bright-yellow"),
    brightBlue: token("bright-blue"),
    brightMagenta: token("bright-magenta"),
    brightCyan: token("bright-cyan"),
    brightWhite: token("bright-white"),
  };
}
