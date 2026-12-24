// ADE-463: what terminals on this device are drawn with, the size of the text
// and its font. Both are the device's own: a phone and a monitor need different
// sizes, and a font on the computer is not on the phone.
import type { KeyLike } from "../actions/keys";
import type { Platform } from "../actions/types";
import { sizeKey } from "./keys";
import { setTerminalSize, terminalFont, terminalSize } from "./preferences";
import { fontSizeAt, nextSize, type TextSize } from "./size";

// The bundled JetBrains Mono first, then the bundled symbols it lacks that
// agent TUIs draw (ADE Terminal Symbols: braille spinners, dingbats, technical
// symbols) and the bundled Nerd Font icons prompts draw (ADE Terminal Icons).
// Icons outside that subset come from a Nerd Font the system has; any other
// glyph from a common mono or symbol font before the generic one (ADE-280).
const bundledStack =
  '"JetBrains Mono", "ADE Terminal Symbols", "ADE Terminal Icons", "Symbols Nerd Font Mono", "DejaVu Sans Mono", "Noto Sans Mono", "Noto Sans Symbols 2", monospace';
/** The bundled font, which an empty choice means. */
export const usualFont = "JetBrains Mono";
/** Its column in parts of the font size. */
const usualAdvance = 0.6;

/** Takes the step of a key of the size, and says which one it is now. */
export function resizeByKey(
  event: KeyLike,
  platform: Platform,
): TextSize | undefined {
  const way = sizeKey(event, platform);
  if (!way) return undefined;
  const size = nextSize(terminalSize(), way);
  setTerminalSize(size);
  return size;
}

/** Fonts people know, offered where this device has them. */
export const knownFonts = [
  "Adwaita Mono",
  "Cascadia Code",
  "Consolas",
  "DejaVu Sans Mono",
  "Fira Code",
  "Hack",
  "IBM Plex Mono",
  "Liberation Mono",
  "Menlo",
  "Monaco",
  "Noto Sans Mono",
  "Roboto Mono",
  "SF Mono",
  "Source Code Pro",
  "Ubuntu Mono",
];

/** The width of a text in a CSS font, in pixels. */
type Measure = (font: string, text: string) => number;

let context: CanvasRenderingContext2D | null | undefined;
const drawnWidth: Measure = (font, text) => {
  context ??= document.createElement("canvas").getContext("2d");
  if (!context) return 0;
  context.font = font;
  return context.measureText(text).width;
};

const quoted = (name: string) => `"${name.replace(/["\\]/g, "")}"`;

/**
 * Whether terminals can take a font: its column in parts of the font size, or
 * why not. A page cannot ask which fonts are installed. One it cannot see
 * leaves its text to the font named after it, and three of those are never of
 * one width; one it sees has the same width before all three.
 */
export function tryFont(
  name: string,
  width: Measure = drawnWidth,
): { advance: number } | "unseen" | "uneven" {
  const same = (all: number[]) => Math.max(...all) - Math.min(...all) < 0.5;
  const letters = "iWm.0";
  const before = ["monospace", "serif", "sans-serif"].map((other) =>
    width(`100px ${quoted(name)}, ${other}`, letters),
  );
  if (!before.every((each) => each > 0) || !same(before)) return "unseen";
  const each = [...letters].map((letter) =>
    width(`100px ${quoted(name)}, monospace`, letter),
  );
  return same(each) ? { advance: Math.max(...each) / 100 } : "uneven";
}

/** xterm's font options for this device. */
export function terminalLook(): { fontFamily: string; fontSize: number } {
  const size = terminalSize();
  const name = terminalFont();
  const font = name ? tryFont(name) : undefined;
  // A chosen font can be gone by now; the usual one stands in for it.
  if (typeof font !== "object")
    return {
      fontFamily: bundledStack,
      fontSize: fontSizeAt(size, usualAdvance),
    };
  return {
    fontFamily: `${quoted(name)}, ${bundledStack}`,
    fontSize: fontSizeAt(size, font.advance),
  };
}

// One glyph of each bundled font, so all three load before xterm measures.
const fontSample = "WЖ⠋\uf07b";
// The bundled faces of the stack, each loaded by itself. In WebKit,
// `document.fonts.load(stack, text)` left the icon and symbol faces unloaded
// (JetBrains Mono's face covers every character), and the WebGL renderer kept
// the missing-glyph boxes it drew first (ADE-280, hosted WebKit shots).
const terminalFamilies = new Set([
  usualFont,
  "ADE Terminal Symbols",
  "ADE Terminal Icons",
]);
export const isTerminalFace = (face: FontFace) =>
  terminalFamilies.has(face.family.replace(/^["']|["']$/g, ""));

export function loadTerminalFaces() {
  const loads: Promise<FontFace>[] = [];
  document.fonts.forEach((face) => {
    if (isTerminalFace(face)) loads.push(face.load());
  });
  return Promise.all([
    ...loads,
    document.fonts.load(`16px ${bundledStack}`, fontSample),
    document.fonts.load(`700 16px ${bundledStack}`, fontSample),
  ]);
}
