import { describe, expect, it, test } from "vitest";
import type { KeyLike } from "../actions/keys";
import { sizeKey } from "./keys";
import { tryFont } from "./look";
import { fontSizeAt, nextSize, textSizes } from "./size";
import { terminalContrast } from "./theme";

describe("the size of the text", () => {
  it("keeps the usual font at the size it had", () => {
    expect(fontSizeAt(100, 0.6)).toBe(13.5);
  });

  // Ubuntu Mono is half an em wide, DejaVu Sans Mono 0.602, Consolas 0.55.
  it.each([0.6, 0.5, 0.602, 0.55])(
    "makes a column of whole pixels with a little to spare at %s em",
    (advance) => {
      const columns = textSizes.map(
        (size) => fontSizeAt(size, advance) * advance,
      );
      expect(columns.map(Math.floor)).toEqual([6, 7, 8, 9, 10, 11, 12]);
      for (const column of columns) expect(column % 1).toBeGreaterThan(0.09);
    },
  );

  it("goes a step at a time and stays at either end", () => {
    expect(nextSize(100, "larger")).toBe(115);
    expect(nextSize(100, "smaller")).toBe(90);
    expect(nextSize(150, "larger")).toBe(150);
    expect(nextSize(75, "smaller")).toBe(75);
    expect(nextSize(140, "usual")).toBe(100);
  });
});

describe("the keys of the size", () => {
  const press = (held: string, key: string, code = ""): KeyLike => ({
    key,
    code,
    ctrlKey: held.includes("ctrl"),
    altKey: held.includes("alt"),
    shiftKey: held.includes("shift"),
    metaKey: held.includes("meta"),
  });

  it("are Ctrl with plus, minus and 0", () => {
    expect(sizeKey(press("ctrl", "=", "Equal"), "other")).toBe("larger");
    expect(sizeKey(press("ctrl shift", "+", "Equal"), "other")).toBe("larger");
    expect(sizeKey(press("ctrl", "+", "NumpadAdd"), "other")).toBe("larger");
    expect(sizeKey(press("ctrl", "-", "Minus"), "other")).toBe("smaller");
    expect(sizeKey(press("ctrl", "0", "Digit0"), "other")).toBe("usual");
    // A French digit row without Shift.
    expect(sizeKey(press("ctrl", "à", "Digit0"), "other")).toBe("usual");
  });

  it("are ⌘ on a Mac, where Ctrl stays the program's", () => {
    expect(sizeKey(press("meta", "=", "Equal"), "mac")).toBe("larger");
    expect(sizeKey(press("ctrl", "=", "Equal"), "mac")).toBeUndefined();
    expect(sizeKey(press("meta", "=", "Equal"), "other")).toBeUndefined();
  });

  it("leave the program its own", () => {
    // Undo in readline and Emacs.
    expect(sizeKey(press("ctrl shift", "_", "Minus"), "other")).toBeUndefined();
    expect(sizeKey(press("ctrl alt", "=", "Equal"), "other")).toBeUndefined();
    expect(sizeKey(press("", "-", "Minus"), "other")).toBeUndefined();
    expect(
      sizeKey(press("ctrl shift", ")", "Digit0"), "other"),
    ).toBeUndefined();
  });
});

describe("a font of the device", () => {
  /** Widths of letters at 100 px in the fonts a device has. */
  const device: Record<string, (letter: string) => number> = {
    "Even Mono": () => 55,
    Uneven: (letter) => (letter === "W" ? 94 : 28),
    monospace: () => 60,
    serif: (letter) => (letter === "W" ? 95 : 27),
    "sans-serif": (letter) => (letter === "W" ? 93 : 25),
  };
  const width = (font: string, text: string) => {
    const family = font
      .replace(/^100px /, "")
      .split(", ")
      .map((name) => name.replaceAll('"', ""))
      .find((name) => name in device);
    const letters = device[family ?? "serif"];
    return [...text].reduce((sum, letter) => sum + (letters?.(letter) ?? 0), 0);
  };

  it("is taken with the width of its column", () => {
    expect(tryFont("Even Mono", width)).toEqual({ advance: 0.55 });
  });

  it("is refused where it is not seen or its letters differ", () => {
    expect(tryFont("No Such Mono", width)).toBe("unseen");
    expect(tryFont("Uneven", width)).toBe("uneven");
    // A page without a canvas measures nothing.
    expect(tryFont("Even Mono", () => 0)).toBe("unseen");
  });

  it("cannot name a second font", () => {
    const asked: string[] = [];
    tryFont('A", serif; "B\\', (font) => asked.push(font));
    expect(asked[0]).toBe('100px "A, serif; B", monospace');
  });
});

test("the dark theme keeps more of a program's own colours", () => {
  expect(terminalContrast("dark")).toBe(3);
  expect(terminalContrast("light")).toBe(4.5);
});
