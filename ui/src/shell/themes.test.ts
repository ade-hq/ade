// WCAG AA contrast for the colour pairs the UI uses, read from each theme's
// token block: 4.5:1 for text, 3:1 for large text and UI parts (focus ring,
// state dots). Mixed backgrounds are mixed here the way CSS `color-mix(in
// srgb, …)` mixes them, and glass (ADE-206) is laid over what shows through
// it the way the browser lays a translucent fill over its backdrop. The light
// theme's terminal palette must also read on its own background, and the
// owner's theme choice resolves as ADE-204 says.
import { readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import { isThemeChoice, resolveTheme, systemScheme, themes } from "./themes";

type Rgb = readonly [number, number, number];
/** A colour and its opacity, 0 to 1. */
type Rgba = readonly [number, number, number, number];

function rgb(hex: string): Rgb {
  const channel = (at: number) => Number.parseInt(hex.slice(at, at + 2), 16);
  return [channel(0), channel(2), channel(4)];
}

function tokens(theme: string): Map<string, Rgba> {
  const css = readFileSync(
    new URL(`./themes/${theme}.css`, import.meta.url),
    "utf8",
  );
  const found = new Map<string, Rgba>();
  for (const [, name, hex] of css.matchAll(/(--[\w-]+):\s*#([0-9a-f]{6});/gi)) {
    if (!name || !hex) continue;
    found.set(name, [...rgb(hex), 1]);
  }
  // Translucent tokens, `rgb(r g b / alpha)`: the glass and the auras.
  for (const [, name, r, g, b, alpha] of css.matchAll(
    /(--[\w-]+):\s*rgb\((\d+) (\d+) (\d+) \/ ([\d.]+)\);/g,
  )) {
    if (!name || !r || !g || !b || !alpha) continue;
    found.set(name, [Number(r), Number(g), Number(b), Number(alpha)]);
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

/**
 * An opaque colour (`mix`), or layers from the bottom up (`over`): an opaque
 * token first, then each translucent one laid over what is under it.
 */
type Colour =
  | string
  | { mix: [string, number, string] }
  | { over: readonly [string, ...string[]] };

/** The page under glass at its brightest: the near-black page and its aura. */
const page = ["--canvas", "--page-aura-violet"] as const;
/** A glass card where its sheen is brightest, at the top. */
const glassCard = [...page, "--glass-card", "--glass-sheen-top"] as const;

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
  // ADE-615: why an agent stopped, on its own 12% tint (.team-badge[data-wraps]).
  [
    "--warn",
    { mix: ["--warn", 12, "--surface"] },
    text,
    "a stop that adehq settles itself",
  ],
  [
    "--danger",
    { mix: ["--danger", 12, "--surface"] },
    text,
    "a stop that needs somebody",
  ],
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
  // ADE-206: the look chosen in ADE-201, its glass over the page's aura.
  [
    "--text",
    { mix: ["--accent-primary", 16, "--surface"] },
    text,
    "the selected project's card",
  ],
  ["--accent-text", "--surface-raised", part, "the current section's icon"],
  ["--accent-text", "--surface-raised", text, "the words on a notice's row"],
  ["--accent", "--surface-raised", part, "the edge of a notice's row"],
  ["--text", { over: [...page, "--glass-bar"] }, text, "the top bar"],
  [
    "--text-muted",
    { over: [...page, "--glass-bar"] },
    text,
    "secondary text in the top bar",
  ],
  [
    "--text-muted",
    { over: [...page, "--glass-bar", "--glass-button"] },
    text,
    "the search field's placeholder",
  ],
  [
    "--text",
    { over: [...page, "--glass-chip", "--glass-sheen-top"] },
    text,
    "a chip that is not selected",
  ],
  ["--text", { over: glassCard }, text, "text on a glass card"],
  ["--text-muted", { over: glassCard }, text, "secondary text on glass"],
  [
    "--text-muted",
    {
      over: [...page, "--page-aura-warm", "--glass-card", "--glass-sheen-top"],
    },
    text,
    "secondary text on glass over two auras",
  ],
  ["--accent-text", { over: glassCard }, text, "accent text on glass"],
  ["--ok", { over: glassCard }, text, "a calm limit's percent"],
  ["--warn", { over: glassCard }, text, "a limit from 70 %"],
  ["--danger", { over: glassCard }, text, "a limit from 90 % or spent"],
  ["--accent", { over: glassCard }, part, "the focus ring on glass"],
  [
    "--text",
    { over: [...glassCard, "--glass-button"] },
    text,
    "a glass button on a glass card",
  ],
  [
    "--text",
    { over: ["--surface", "--glass-button"] },
    text,
    "a glass button on a block",
  ],
  [
    "--text",
    { over: ["--surface", "--card-foot", "--glass-button"] },
    text,
    "a project card's figures",
  ],
  [
    "--ok",
    { over: ["--surface", "--card-foot", "--glass-button"] },
    text,
    "a project card's live terminals",
  ],
  [
    "--warn",
    { over: ["--surface", "--card-foot"] },
    text,
    "a project card's folder problem",
  ],
  [
    "--danger",
    { over: ["--surface", "--card-foot"] },
    text,
    "a project card's broken repository",
  ],
];

/** `top` laid over the opaque `under`, as the browser composites it. */
function over(top: Rgba, under: Rgb): Rgb {
  const [, , , alpha] = top;
  const channel = (index: 0 | 1 | 2) =>
    Math.round(top[index] * alpha + under[index] * (1 - alpha));
  return [channel(0), channel(1), channel(2)];
}

describe.each(themes.map((theme) => theme.id))("theme %s", (theme) => {
  const values = tokens(theme);
  const token = (name: string): Rgba => {
    const found = values.get(name);
    if (!found) throw new Error(`${theme}: no token ${name}`);
    return found;
  };
  const opaque = (name: string): Rgb => {
    const [r, g, b, alpha] = token(name);
    if (alpha !== 1) throw new Error(`${theme}: ${name} is translucent`);
    return [r, g, b];
  };
  const colour = (value: Colour): Rgb => {
    if (typeof value === "string") return opaque(value);
    if ("mix" in value) {
      const [a, weight, b] = value.mix;
      return mix(colour(a), weight, colour(b));
    }
    const [base, ...layers] = value.over;
    return layers.reduce(
      (under, layer) => over(token(layer), under),
      opaque(base),
    );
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

/** The 16 ANSI colours, which the light theme keeps readable as text. */
const ansi = [
  "black",
  "red",
  "green",
  "yellow",
  "blue",
  "magenta",
  "cyan",
  "white",
].flatMap((name) => [`--terminal-${name}`, `--terminal-bright-${name}`]);

describe("theme light terminal", () => {
  const values = tokens("light");
  const opaque = (name: string): Rgb => {
    const found = values.get(name);
    if (!found || found[3] !== 1) throw new Error(`light: no opaque ${name}`);
    return [found[0], found[1], found[2]];
  };

  test.each(ansi)("%s on the terminal background meets 4.5:1", (name) => {
    expect(
      contrast(opaque(name), opaque("--terminal-background")),
    ).toBeGreaterThanOrEqual(text);
  });
});

describe("theme light controls", () => {
  const values = tokens("light");

  // The dropdown's button and a switch that is off have no other edge.
  test.each(["--canvas", "--surface", "--surface-raised"])(
    "--border on %s meets 3:1",
    (background) => {
      const edge = values.get("--border");
      const under = values.get(background);
      if (edge?.[3] !== 1 || under?.[3] !== 1)
        throw new Error(`light: --border or ${background} is not opaque`);
      expect(
        contrast([edge[0], edge[1], edge[2]], [under[0], under[1], under[2]]),
      ).toBeGreaterThanOrEqual(part);
    },
  );
});

describe("the system's scheme", () => {
  test("no preference stated by the desktop wins over a light media query", () => {
    expect(systemScheme("none", "light")).toBeNull();
    expect(resolveTheme("system", systemScheme("none", "light"))).toBe("dark");
  });

  test("a scheme the desktop states wins over the media query", () => {
    expect(systemScheme("light", "dark")).toBe("light");
    expect(systemScheme("dark", "light")).toBe("dark");
  });

  test("the media query decides where the desktop states nothing", () => {
    expect(systemScheme(null, "light")).toBe("light");
    expect(systemScheme(null, null)).toBeNull();
  });
});

describe("the theme choice", () => {
  test("a chosen theme shows whatever the system's scheme", () => {
    expect(resolveTheme("light", "dark")).toBe("light");
    expect(resolveTheme("dark", "light")).toBe("dark");
    expect(resolveTheme("light", null)).toBe("light");
  });

  test("«Как в системе» follows the system's scheme", () => {
    expect(resolveTheme("system", "light")).toBe("light");
    expect(resolveTheme("system", "dark")).toBe("dark");
  });

  test("«Как в системе» falls back to dark when the system states none", () => {
    expect(resolveTheme("system", null)).toBe("dark");
  });

  test("only the three choices are kept", () => {
    for (const choice of ["dark", "light", "system"])
      expect(isThemeChoice(choice)).toBe(true);
    for (const value of ["", "Light", "auto", null])
      expect(isThemeChoice(value)).toBe(false);
  });
});
