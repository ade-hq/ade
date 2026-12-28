import { createRoot, createSignal, flush } from "solid-js";
import { expect, test, vi } from "vitest";
import type { Common_Terminal } from "../ipc/wire.generated";
import { language, setLanguage, strings } from "../strings";
import { answerWaits, createHeldAnswer } from "./held-answer";

const silent = "payer_unanswered:1:7";

test("only a line that had stood there as the press began was read", () => {
  vi.useFakeTimers();
  const { held, setLine, dispose } = createRoot((dispose) => {
    const [line, setLine] = createSignal<string | undefined>(undefined);
    const held = createHeldAnswer(
      () => ({ payer_unanswered: line() }) as Common_Terminal,
    );
    held.watched({ since: () => 0 });
    return { held, setLine, dispose };
  });
  const shows = (line: string | undefined, stands = 500) => {
    setLine(line);
    flush();
    vi.advanceTimersByTime(stands);
  };
  const press = () => {
    held.begins(new Event("pointerdown"));
  };
  try {
    flush();
    expect(held.shown(), "no line").toBeUndefined();
    expect(held.placed(), "no place").toBe(false);
    shows(silent, 499);
    expect(held.shown(), "it has just come").toBeUndefined();
    press();
    vi.advanceTimersByTime(1);
    expect(held.shown(), "it had just come as the press began").toBeUndefined();
    expect(held.shown(), "sent from the field").toBe(silent);
    press();
    expect(held.shown(), "it stood there").toBe(silent);

    shows(undefined);
    expect(held.placed(), "its place stays").toBe(true);
    press();
    shows(silent);
    expect(held.shown(), "it came under the press").toBeUndefined();
    press();
    shows("payer_unanswered:1:8");
    expect(held.shown(), "another silence came").toBeUndefined();
    press();
    shows(undefined);
    expect(held.shown(), "it went").toBeUndefined();
  } finally {
    dispose();
    vi.useRealTimers();
  }
});

test("only a line that had been on the screen as a whole was read", () => {
  vi.useFakeTimers();
  const { held, dispose } = createRoot((dispose) => {
    const tab = { payer_unanswered: silent } as Common_Terminal;
    return { held: createHeldAnswer(() => tab), dispose };
  });
  let since: number | undefined;
  try {
    flush();
    vi.advanceTimersByTime(1000);
    expect(held.shown(), "nothing is known of the screen").toBeUndefined();
    held.watched({ since: () => since });
    expect(held.shown(), "a part of it is cut off").toBeUndefined();
    since = performance.now();
    vi.advanceTimersByTime(499);
    expect(held.shown(), "it has just come into view").toBeUndefined();
    vi.advanceTimersByTime(1);
    expect(held.shown(), "all of it was there").toBe(silent);
    since = undefined;
    expect(held.shown(), "it is cut off again").toBeUndefined();
  } finally {
    dispose();
    vi.useRealTimers();
  }
});

test("Enter and Space begin a press as a finger does, and no other key", () => {
  vi.useFakeTimers();
  const { held, setLine, dispose } = createRoot((dispose) => {
    const [line, setLine] = createSignal<string | undefined>(undefined);
    const held = createHeldAnswer(
      () => ({ payer_unanswered: line() }) as Common_Terminal,
    );
    held.watched({ since: () => 0 });
    return { held, setLine, dispose };
  });
  const down = (key: string, repeat = false) => {
    held.begins(Object.assign(new Event("keydown"), { key, repeat }));
  };
  try {
    flush();
    for (const key of ["Enter", " "]) {
      setLine(silent);
      flush();
      vi.advanceTimersByTime(499);
      down(key);
      vi.advanceTimersByTime(1000);
      // Another key, or the same one held down, begins no press of its own.
      down("Shift");
      down(key, true);
      expect(held.shown(), `${key}: it had just come`).toBeUndefined();
      down(key);
      expect(held.shown(), `${key}: it stood there`).toBe(silent);
      setLine(undefined);
      flush();
    }
  } finally {
    dispose();
    vi.useRealTimers();
  }
});

test("what was read belongs to one press of the button", () => {
  vi.useFakeTimers();
  let since: number | undefined = 0;
  const { held, dispose } = createRoot((dispose) => {
    const tab = { payer_unanswered: silent } as Common_Terminal;
    const held = createHeldAnswer(() => tab);
    held.watched({ since: () => since });
    return { held, dispose };
  });
  const button = new EventTarget();
  held.pressedBy(button);
  const does = (type: string, key?: string) =>
    button.dispatchEvent(Object.assign(new Event(type), key ? { key } : {}));
  /** The line stands there as the press begins, and is gone after that. */
  const begins = (type: string, key?: string) => {
    since = 0;
    does(type, key);
    since = undefined;
  };
  try {
    flush();
    vi.advanceTimersByTime(1000);
    begins("pointerdown");
    does("pointerup");
    expect(held.shown(), "a mouse").toBe(silent);
    begins("pointerdown");
    does("pointerup");
    does("pointerleave");
    vi.advanceTimersByTime(300);
    expect(held.shown(), "a finger's click comes later").toBe(silent);
    begins("keydown", " ");
    does("keyup", "Shift");
    vi.advanceTimersByTime(10);
    does("keyup", " ");
    expect(held.shown(), "Space, as it comes up").toBe(silent);
    begins("keydown", "Enter");
    expect(held.shown(), "Enter").toBe(silent);

    for (const [what, drops] of [
      ["dragged off", "pointerleave"],
      ["taken by a scroll", "pointercancel"],
      ["the focus is lost", "blur"],
    ] as const) {
      begins("pointerdown");
      does(drops);
      expect(held.shown(), what).toBeUndefined();
    }
    begins("pointerdown");
    does("pointerup");
    vi.advanceTimersByTime(400);
    expect(held.shown(), "lifted beside the button").toBeUndefined();
    begins("keydown", " ");
    does("keyup", " ");
    vi.advanceTimersByTime(0);
    expect(held.shown(), "a key that pressed nothing").toBeUndefined();

    begins("pointerdown");
    expect(held.seen(), "the field, the line is gone").toBeUndefined();
    since = 0;
    expect(held.seen(), "the field, the line is there").toBe(silent);
  } finally {
    dispose();
    vi.useRealTimers();
  }
});

test("an answer that waits says why", () => {
  const previous = language();
  const since = "2026-12-28T00:00:00.000Z";
  try {
    setLanguage("en");
    flush();
    const says = (
      kept: "key" | "unknown" | "asking",
      held?: Parameters<typeof answerWaits>[0]["held"],
    ) => answerWaits({ kept, held }, "claude_code");
    const { goOn } = strings.terminal.role.lettersHeld;
    const payer = `Your answer is saved. The agent gets it when you press “${goOn}” on its tab.`;
    const key = {
      id: "payer:1:1",
      since,
      paid_elsewhere: { kind: "key" },
    } as const;
    expect(says("key", key)).toBe(payer);
    // An agent that was only brought back has no line and no button on its tab.
    for (const kept of ["key", "unknown"] as const)
      expect(says(kept), kept).toBe(
        "Your answer is saved. The agent will read it when you write to it. That turn may cost money.",
      );
    expect(says("asking")).toBe(
      "Your answer is saved and waiting: adehq is asking who pays for the agent’s work.",
    );
    expect(says("unknown", { id: silent, since })).toBe(
      "Your answer is saved. Claude Code does not say who is signed in. adehq will ask again. Letters and events for the agent are waiting.",
    );
    expect(says("unknown", { id: silent, since, signed_out: "nobody" })).toBe(
      "Your answer is saved. Nobody is signed in to the Claude Code account. Letters and events for the agent wait until you sign in.",
    );
    setLanguage("ru");
    flush();
    expect(says("key", key)).toBe(
      `Ответ сохранён. Агент получит его, когда вы нажмёте «${strings.terminal.role.lettersHeld.goOn}» на его вкладке.`,
    );
    expect(says("key")).toBe(
      "Ответ сохранён. Агент прочитает его, когда вы ему напишете. Этот ход может быть платным.",
    );
  } finally {
    setLanguage(previous);
    flush();
  }
});
