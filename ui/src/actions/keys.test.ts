import { describe, expect, it } from "vitest";
import {
  boundShortcuts,
  detectPlatform,
  keyLetter,
  keysLabel,
  shortcutAria,
  shortcutLabel,
  shortcutIds,
  shortcutOf,
  terminalKeys,
  terminalNeedsCtrlKHelp,
  type KeyLike,
} from "./keys";

const press = (fields: Partial<KeyLike>): KeyLike => ({
  key: "",
  code: "",
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: false,
  ...fields,
});

describe("the platform", () => {
  it("is a Mac by the client hints, then navigator.platform, then the agent", () => {
    expect(detectPlatform({ userAgentData: { platform: "macOS" } })).toBe(
      "mac",
    );
    expect(detectPlatform({ userAgentData: { platform: "Linux" } })).toBe(
      "other",
    );
    // WebKit on Linux names a Mac in its user agent and Linux in `platform`.
    expect(
      detectPlatform({
        platform: "Linux x86_64",
        userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
      }),
    ).toBe("other");
    expect(detectPlatform({ platform: "MacIntel" })).toBe("mac");
    expect(detectPlatform({ userAgent: "Mozilla/5.0 (iPhone)" })).toBe("mac");
    expect(detectPlatform({ platform: "Win32" })).toBe("other");
    expect(detectPlatform(undefined)).toBe("other");
  });
});

describe("the bindings", () => {
  it("open the palette with Ctrl+K on Linux and Windows and ⌘K on a Mac", () => {
    expect(
      shortcutOf(
        press({ key: "k", code: "KeyK", ctrlKey: true }),
        "other",
        "window",
      ),
    ).toBe("palette");
    expect(
      shortcutOf(
        press({ key: "k", code: "KeyK", metaKey: true }),
        "mac",
        "window",
      ),
    ).toBe("palette");
  });

  it("leave Ctrl+K to the shell on a Mac", () => {
    expect(
      shortcutOf(
        press({ key: "k", code: "KeyK", ctrlKey: true }),
        "mac",
        "window",
      ),
    ).toBeUndefined();
    expect(terminalNeedsCtrlKHelp("mac")).toBe(false);
    expect(terminalNeedsCtrlKHelp("other")).toBe(true);
  });

  it("leave Ctrl+Shift+K to the terminal, which sends the shell its Ctrl+K", () => {
    expect(
      shortcutOf(
        press({ key: "K", code: "KeyK", ctrlKey: true, shiftKey: true }),
        "other",
        "window",
      ),
    ).toBeUndefined();
  });

  it("read the physical key in a Russian layout", () => {
    expect(keyLetter(press({ key: "л", code: "KeyK" }))).toBe("k");
    expect(
      shortcutOf(
        press({ key: "л", code: "KeyK", ctrlKey: true }),
        "other",
        "browser",
      ),
    ).toBe("palette");
    expect(
      shortcutOf(
        press({ key: "б", code: "Comma", ctrlKey: true }),
        "other",
        "browser",
      ),
    ).toBe("settings");
    expect(
      shortcutOf(
        press({ key: "Е", code: "KeyT", ctrlKey: true, shiftKey: true }),
        "other",
        "window",
      ),
    ).toBe("newTerminal");
  });

  it("keep Dvorak's letters", () => {
    // Dvorak's K sits where QWERTY has V.
    expect(
      shortcutOf(
        press({ key: "k", code: "KeyV", ctrlKey: true }),
        "other",
        "window",
      ),
    ).toBe("palette");
    expect(
      shortcutOf(
        press({ key: "x", code: "KeyK", ctrlKey: true }),
        "other",
        "window",
      ),
    ).toBeUndefined();
  });

  it("take nothing typed with AltGr, Alt or an input method", () => {
    const altGr = press({
      key: "k",
      code: "KeyK",
      ctrlKey: true,
      altKey: true,
      getModifierState: (key) => key === "AltGraph",
    });
    expect(shortcutOf(altGr, "other", "window")).toBeUndefined();
    expect(
      shortcutOf(
        press({ key: "k", code: "KeyK", ctrlKey: true, altKey: true }),
        "other",
        "window",
      ),
    ).toBeUndefined();
    expect(
      shortcutOf(
        press({ key: "k", code: "KeyK", ctrlKey: true, isComposing: true }),
        "other",
        "window",
      ),
    ).toBeUndefined();
    expect(
      shortcutOf(
        press({ key: "Process", code: "KeyK", ctrlKey: true, keyCode: 229 }),
        "other",
        "window",
      ),
    ).toBeUndefined();
  });

  it("need the platform's own modifier and no other", () => {
    expect(
      shortcutOf(
        press({ key: "k", code: "KeyK", ctrlKey: true, metaKey: true }),
        "other",
        "window",
      ),
    ).toBeUndefined();
    expect(
      shortcutOf(
        press({ key: "k", code: "KeyK", ctrlKey: true, metaKey: true }),
        "mac",
        "window",
      ),
    ).toBeUndefined();
    expect(
      shortcutOf(
        press({ key: "t", code: "KeyT", ctrlKey: true }),
        "other",
        "window",
      ),
    ).toBeUndefined();
  });

  it("leave a browser its tab keys", () => {
    expect(boundShortcuts("window")).toEqual([
      "palette",
      "settings",
      "newTerminal",
    ]);
    expect(boundShortcuts("browser")).toEqual(["palette", "settings"]);
    expect(boundShortcuts("phone")).toEqual(["palette", "settings"]);
    expect(
      shortcutOf(
        press({ key: "T", code: "KeyT", ctrlKey: true, shiftKey: true }),
        "other",
        "browser",
      ),
    ).toBeUndefined();
    expect(
      shortcutOf(
        press({ key: "t", code: "KeyT", metaKey: true }),
        "mac",
        "browser",
      ),
    ).toBeUndefined();
    expect(
      shortcutOf(
        press({ key: "t", code: "KeyT", metaKey: true }),
        "mac",
        "window",
      ),
    ).toBe("newTerminal");
  });

  it("are named in each platform's notation", () => {
    expect(shortcutLabel("palette", "other")).toBe("Ctrl+K");
    expect(shortcutLabel("palette", "mac")).toBe("⌘K");
    expect(shortcutLabel("settings", "other")).toBe("Ctrl+,");
    expect(shortcutLabel("settings", "mac")).toBe("⌘,");
    expect(shortcutLabel("newTerminal", "other")).toBe("Ctrl+Shift+T");
    expect(shortcutLabel("newTerminal", "mac")).toBe("⌘T");
    expect(shortcutAria("palette", "other")).toBe("Control+K");
    expect(shortcutAria("palette", "mac")).toBe("Meta+K");
    expect(shortcutAria("newTerminal", "other")).toBe("Control+Shift+T");
  });

  it("name the terminal's own keys with the macOS symbols on a Mac", () => {
    expect(keysLabel(terminalKeys.leave, "mac")).toBe("⌃⇧F6");
    expect(keysLabel(terminalKeys.leave, "other")).toBe("Ctrl+Shift+F6");
    expect(keysLabel(terminalKeys.shellCtrlK, "other")).toBe("Ctrl+Shift+K");
    expect(keysLabel(terminalKeys.ctrlK, "other")).toBe("Ctrl+K");
    const macLabels = [
      ...shortcutIds.map((id) => shortcutLabel(id, "mac")),
      ...Object.values(terminalKeys).map((keys) => keysLabel(keys, "mac")),
    ];
    for (const label of macLabels) expect(label).not.toMatch(/Ctrl|Shift/);
  });

  it("put the modifiers in each platform's order", () => {
    const keys = {
      modifiers: ["command", "shift", "option", "control"],
      key: "A",
    } as const;
    expect(keysLabel(keys, "mac")).toBe("⌃⌥⇧⌘A");
    expect(keysLabel(keys, "other")).toBe("Ctrl+Alt+Shift+A");
  });
});
