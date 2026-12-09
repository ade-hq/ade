// WCAG AA contrast for the colour pairs the UI uses, read from each theme's
// token block: 4.5:1 for text, 3:1 for large text and UI parts (focus ring,
// state dots). Mixed backgrounds are mixed here the way CSS `color-mix(in
// srgb, …)` mixes them.
import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import { themes } from "./themes";

type Rgb = readonly [number, number, number];

function rgb(hex: string): Rgb {
  const channel = (at: number) => Number.parseInt(hex.slice(at, at + 2), 16);
  return [channel(0), channel(2), channel(4)];
}

function tokens(theme: string): Map<string, Rgb> {
  const css = readFileSync(
    new URL(`./themes/${theme}.css`, import.meta.url),
    "utf8",
  );
  const found = new Map<string, Rgb>();
  for (const [, name, hex] of css.matchAll(/(--[\w-]+):\s*#([0-9a-f]{6});/gi)) {
    if (!name || !hex) continue;
    found.set(name, rgb(hex));
  }
  return found;
}

function linear(channel: number): number {
  const value = channel / 255;
  return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
}

function luminance([r, g, b]: Rgb): number {
  return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b);
}

function contrast(a: Rgb, b: Rgb): number {
  const light = Math.max(luminance(a), luminance(b));
  const dark = Math.min(luminance(a), luminance(b));
  return (light + 0.05) / (dark + 0.05);
}

/** `color-mix(in srgb, a weight%, b)`. */
function mix(a: Rgb, weight: number, b: Rgb): Rgb {
  const share = weight / 100;
  const channel = (index: 0 | 1 | 2) =>
    Math.round(a[index] * share + b[index] * (1 - share));
  return [channel(0), channel(1), channel(2)];
}

type Colour = string | { mix: [string, number, string] };

const text = 4.5;
const part = 3;

/** Foreground, background, required ratio, where the UI uses the pair. */
const pairs: readonly [Colour, Colour, number, string][] = [
  ["--text", "--canvas", text, "page text"],
  ["--text", "--surface", text, "text in blocks"],
  ["--text", "--surface-raised", text, "text in menus and raised rows"],
  ["--text-muted", "--canvas", text, "secondary text on the page"],
  ["--text-muted", "--surface", text, "secondary text in blocks"],
  ["--text-muted", "--surface-raised", text, "secondary text in menus"],
  ["--accent-text", "--surface", text, "accent text in blocks"],
  ["--accent-text", "--canvas", text, "accent text on the page"],
  [
    "--accent-text-soft",
    { mix: ["--accent-primary", 38, "--surface"] },
    text,
    "the overview's tags",
  ],
  [
    "--text",
    { mix: ["--accent-primary", 22, "--surface"] },
    text,
    "the selected project's name",
  ],
  // CI status badges: the text on its own 14% tint over a block (.ov-badge).
  [
    "--accent-text",
    { mix: ["--accent-text", 14, "--surface"] },
    text,
    "the CI badge «Идёт»",
  ],
  ["--ok", { mix: ["--ok", 14, "--surface"] }, text, "the CI badge «Успешно»"],
  [
    "--danger",
    { mix: ["--danger", 14, "--surface"] },
    text,
    "the CI badge «Ошибка»",
  ],
  [
    "--text-muted",
    { mix: ["--text-muted", 14, "--surface"] },
    text,
    "the CI badge «В очереди»",
  ],
  ["--ok", "--surface", text, "«успешно», live terminals"],
  ["--warn", "--surface", text, "«идёт», a folder problem"],
  ["--danger", "--surface", text, "«ошибка», a broken repository"],
  ["--on-accent", "--accent-primary", text, "primary buttons"],
  ["--on-accent", "--accent-gradient-end", text, "the gradient button's end"],
  ["--on-accent", "--accent-primary-hover", text, "a primary button hovered"],
  ["--canvas", "--danger", text, "a dangerous confirm button"],
  ["--canvas", "--danger-hover", text, "a dangerous confirm button hovered"],
  ["--terminal-foreground", "--terminal-background", text, "terminal text"],
  ["--accent", "--canvas", part, "the focus ring on the page"],
  ["--accent", "--surface", part, "the focus ring on a block"],
  ["--ok", "--surface", part, "the active project's dot"],
  ["--warn", "--surface", part, "a warning dot"],
  ["--danger", "--surface", part, "a problem dot"],
];

describe.each(themes.map((theme) => theme.id))("theme %s", (theme) => {
  const values = tokens(theme);
  const colour = (value: Colour): Rgb => {
    if (typeof value !== "string") {
      const [a, weight, b] = value.mix;
      return mix(colour(a), weight, colour(b));
    }
    const found = values.get(value);
    if (!found) throw new Error(`${theme}: no token ${value}`);
    return found;
  };

  test.each(pairs)(
    "%s on %o meets %d:1 (%s)",
    (foreground, background, ratio) => {
      expect(
        contrast(colour(foreground), colour(background)),
      ).toBeGreaterThanOrEqual(ratio);
    },
  );
});
