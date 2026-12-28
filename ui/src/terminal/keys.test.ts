import { describe, expect, it } from "vitest";
import type { KeyLike } from "../actions/keys";
import type { Common_Waits } from "../ipc/wire.generated";
import {
  asksInTerminal,
  questionKeyData,
  questionKeys,
  questionTaps,
  terminalKey,
  type QuestionKey,
} from "./keys";

/** «ctrl+shift» with the key, the physical letter and the engine's key code. */
function press(
  held: string,
  key: string,
  code: string,
  keyCode: number,
): KeyLike {
  const modifiers = held.split("+");
  return {
    key,
    code,
    keyCode,
    ctrlKey: modifiers.includes("ctrl"),
    altKey: modifiers.includes("alt"),
    shiftKey: modifiers.includes("shift"),
    metaKey: modifiers.includes("meta"),
    getModifierState: (name) =>
      name === "AltGraph" && modifiers.includes("altgr"),
  };
}
const send = (data: string) => ({ kind: "send", data });
const shell = (event: KeyLike) => terminalKey(event, "other", false);
const agent = (event: KeyLike) => terminalKey(event, "other", true);

describe("a letter of another layout with Ctrl or Alt", () => {
  // What WebKitGTK gives in the Russian layout, seen in the hosted window.
  it.each([
    ["Ctrl+C", press("ctrl", "с", "KeyC", 0), "\x03"],
    ["Ctrl+R", press("ctrl", "к", "KeyR", 0), "\x12"],
    ["Alt+B", press("alt", "и", "KeyB", 0), "\x1bb"],
    ["Alt+Shift+B", press("alt+shift", "И", "KeyB", 0), "\x1bB"],
    ["Greek Ctrl+C", press("ctrl", "ψ", "KeyC", 0), "\x03"],
    ["Ctrl+C with a key code", press("ctrl", "с", "KeyC", 67), "\x03"],
  ])("%s", (_, event, data) => {
    expect(shell(event)).toEqual(send(data));
    expect(agent(event)).toEqual(send(data));
  });

  it.each([
    ["Latin Ctrl+C", press("ctrl", "c", "KeyC", 67)],
    ["Dvorak Ctrl+J on the C key", press("ctrl", "j", "KeyC", 74)],
    ["Dvorak Ctrl+; on the Z key", press("ctrl", ";", "KeyZ", 186)],
    ["Latin é", press("alt", "é", "KeyE", 0)],
    ["a letter alone", press("", "с", "KeyC", 0)],
    ["Shift and a letter", press("shift", "С", "KeyC", 0)],
    ["Ctrl+Alt, AltGr on Windows", press("ctrl+alt", "с", "KeyC", 0)],
    ["AltGr", press("altgr+ctrl", "с", "KeyC", 0)],
    ["Meta", press("ctrl+meta", "с", "KeyC", 0)],
    ["Ctrl+Shift with another letter", press("ctrl+shift", "К", "KeyR", 0)],
    ["a Russian letter off the Latin ones", press("ctrl", "б", "Comma", 0)],
    ["Ctrl+Enter", press("ctrl", "Enter", "Enter", 13)],
  ])("leaves %s to xterm", (_, event) => {
    expect(shell(event)).toBeUndefined();
    expect(agent(event)).toBeUndefined();
  });

  it("changes no key on macOS", () => {
    for (const held of ["ctrl", "alt", "ctrl+shift"])
      for (const [key, code] of [
        ["с", "KeyC"],
        ["м", "KeyV"],
        ["v", "KeyV"],
      ] as const)
        expect(
          terminalKey(press(held, key, code, 0), "mac", true),
        ).toBeUndefined();
  });
});

describe("the clipboard keys", () => {
  const latinV = press("ctrl", "v", "KeyV", 86);
  const russianV = press("ctrl", "м", "KeyV", 0);

  it("lets Ctrl+V paste in an agent's tab and sends it to a shell", () => {
    expect(agent(latinV)).toEqual({ kind: "agent-paste" });
    expect(agent(russianV)).toEqual({ kind: "agent-paste" });
    expect(shell(latinV)).toBeUndefined();
    expect(shell(russianV)).toEqual(send("\x16"));
  });

  it("pastes itself only where the engine has no Ctrl+Shift+V", () => {
    for (const run of [shell, agent]) {
      expect(run(press("ctrl+shift", "М", "KeyV", 0))).toEqual({
        kind: "paste",
      });
      expect(run(press("ctrl+shift", "М", "KeyV", 86))).toBeUndefined();
      expect(run(press("ctrl+shift", "V", "KeyV", 86))).toBeUndefined();
    }
  });

  it("copies with Ctrl+Shift+C in both layouts", () => {
    for (const run of [shell, agent]) {
      expect(run(press("ctrl+shift", "C", "KeyC", 67))).toEqual({
        kind: "copy",
      });
      expect(run(press("ctrl+shift", "С", "KeyC", 0))).toEqual({
        kind: "copy",
      });
    }
  });
});

describe("the keys under an agent's question (ADE-722)", () => {
  it("send what the keyboard's own keys send", () => {
    const sent = (applicationCursor: boolean) =>
      questionKeys.map((key) => questionKeyData(key, applicationCursor));
    const before = ["1", "2", "3", "4", "\x1b"];
    expect(sent(false)).toEqual([...before, "\x1b[A", "\x1b[B", "\r"]);
    // A program that asked for application cursor keys (DECCKM).
    expect(sent(true)).toEqual([...before, "\x1bOA", "\x1bOB", "\r"]);
  });

  it("stand only while the client asks in its terminal", () => {
    const stands: Record<Common_Waits["reason"], boolean> = {
      permission: true,
      question: true,
      hooks_question: true,
      limit: false,
      move_blocked: false,
      start_unconfirmed: false,
      resumed_idle: false,
      limit_reset: false,
      unread: false,
      try_failed: false,
      payer_changed: false,
      key_sign_in: false,
      key_balance: false,
    };
    for (const [reason, stand] of Object.entries(stands))
      expect(
        asksInTerminal({
          id: "wait",
          reason: reason as Common_Waits["reason"],
          since: "2026-12-25T09:00:00.000Z",
        }),
        reason,
      ).toBe(stand);
    expect(asksInTerminal(undefined)).toBe(false);
  });

  /** A whole tap that begins at one wait and ends at the same or another. */
  const taps = () => {
    const row = questionTaps();
    return (key: QuestionKey, at: number, from = "first", to = from) => {
      row.begin(key, from);
      return row.goesOut(key, to, at);
    };
  };

  it("send a double tap once, also when the next question has come", () => {
    for (const key of ["1", "2", "3", "4", "Esc", "Enter"] as const) {
      const tap = taps();
      expect(tap(key, 1_000), key).toBe(true);
      expect(tap(key, 1_200), key).toBe(false);
      // Each tap counts from the one before it, sent or not.
      expect(tap(key, 1_699, "second"), key).toBe(false);
      expect(tap(key, 2_199, "second"), key).toBe(true);
    }
  });

  it("send every tap of an arrow, and another key at once", () => {
    const tap = taps();
    for (const at of [1_000, 1_050, 1_100])
      for (const key of ["↑", "↓"] as const) expect(tap(key, at)).toBe(true);
    expect(tap("2", 1_110)).toBe(true);
    expect(tap("Enter", 1_120)).toBe(true);
  });

  it("keep back a tap that began at another question", () => {
    for (const key of questionKeys) {
      const tap = taps();
      expect(tap(key, 1_000, "first", "second"), key).toBe(false);
      expect(tap(key, 2_000, "second"), key).toBe(true);
    }
  });

  // ADE-723: the next question can put a key where the answer's button was.
  it("keep back the second tap on an answer, wherever it lands", () => {
    for (const key of ["answer", ...questionKeys] as const) {
      const row = questionTaps();
      row.begin("answer", "first");
      expect(row.goesOut("answer", "first", 1_000)).toBe(true);
      row.begin(key, "second");
      const arrow = key === "↑" || key === "↓";
      expect(row.goesOut(key, "second", 1_300), key).toBe(arrow);
      row.begin(key, "second");
      expect(row.goesOut(key, "second", 1_800), key).toBe(true);
    }
  });

  it("send a press without a finger, as a screen reader makes it", () => {
    const row = questionTaps();
    row.begin("1", "first");
    expect(row.goesOut("1", "first", 1_000)).toBe(true);
    expect(row.goesOut("1", "second", 2_000)).toBe(true);
  });
});
