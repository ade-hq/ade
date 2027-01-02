// What the window says of an answer that waits, until its letter is with the
// agent (docs/contracts/tasks.md 3.3).
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { CoreClient } from "../ipc/client";
import type {
  Common_LettersHeld,
  Common_TaskMail,
  Common_Terminal,
} from "../ipc/wire.generated";
import { createSaid } from "../shell/notice";
import { language, setLanguage, strings } from "../strings";
import { followAnswer } from "./answer-way";

const since = "2026-12-28T00:00:00.000Z";
const key: Common_LettersHeld = {
  id: "payer:1:1",
  since,
  paid_elsewhere: { kind: "key" },
};
const silence: Common_LettersHeld = { id: "payer_unanswered:1:7", since };
const text = strings.team.task.answer.waits;
const payer = () => text.payer(strings.terminal.role.lettersHeld.goOn);

const previous = language();
beforeEach(() => {
  vi.useFakeTimers();
  setLanguage("en");
  flush();
});
afterEach(() => {
  vi.useRealTimers();
  setLanguage(previous);
  flush();
});

function window() {
  const listeners = new Set<(event: object) => void>();
  const core = {
    onEvent(next: (event: object) => void) {
      listeners.add(next);
      return () => listeners.delete(next);
    },
  } as unknown as CoreClient;
  return createRoot((dispose) => {
    const [client, setClient] = createSignal<CoreClient | undefined>(core);
    const [tab, setTab] = createSignal<Partial<Common_Terminal>>({});
    const said = createSaid();
    const way = followAnswer({
      client,
      tab: () => tab() as Common_Terminal,
      isIt: (mail) => mail.reply_to === "question",
      notice: { say: said.say, announce: () => undefined },
    });
    return {
      way,
      say: said.say,
      dispose,
      listeners,
      reads: () => (flush(), said.text()),
      tab(letters_held?: Common_LettersHeld) {
        setTab({ letters_held });
      },
      away() {
        setClient(undefined);
      },
      mail(
        delivery: Partial<Common_TaskMail["delivery"]>,
        reply_to = "question",
      ) {
        const data = { message: { reply_to, delivery } };
        for (const hears of listeners)
          hears({ t: "evt", name: "mail.updated", data });
      },
    };
  });
}

test("the words follow the letter to the agent, and end with it", () => {
  const { way, reads, mail, listeners, dispose } = window();
  way.waits({ kept: "key", held: key });
  expect(reads()).toBe(payer());
  mail({ state: "delivered" }, "another question");
  expect(reads(), "another letter").toBe(payer());
  vi.advanceTimersByTime(9000);
  mail({ state: "delivered" });
  expect(reads()).toBe(text.given);
  mail({ state: "queued", kept: "key" });
  expect(reads(), "what an agent has it keeps").toBe(text.given);
  vi.advanceTimersByTime(3999);
  expect(reads(), "long enough to be read").toBe(text.given);
  vi.advanceTimersByTime(1);
  expect(reads()).toBeNull();
  expect(listeners.size, "nobody listens any more").toBe(0);
  mail({ state: "acked" });
  expect(reads()).toBeNull();
  dispose();
});

test("a letter that was there before the reply is not said to wait", () => {
  const { way, reads, mail, listeners, dispose } = window();
  mail({ state: "delivered" });
  way.waits({ kept: "key", held: key });
  expect(reads()).toBe(text.given);
  expect(listeners.size).toBe(0);
  dispose();
});

test("the reason changes under the words", () => {
  const { way, reads, mail, tab, dispose } = window();
  mail({ state: "queued" });
  way.waits({ kept: "asking" });
  const asking =
    "Your answer is saved and waiting: adehq is asking who pays for the agent’s work.";
  expect(reads(), "the reply is newer than that event").toBe(asking);
  mail({ state: "queued", kept: "key" });
  // Nothing says yet that this agent has the button, or that writing helps.
  expect(reads(), "before the tab says so").toBe(
    "Your answer is saved and waiting: the agent’s work may be billed to an API key.",
  );
  tab(key);
  expect(reads()).toBe(payer());
  tab(silence);
  mail({ state: "queued", kept: "unknown" });
  expect(reads()).toContain("adehq will ask again");
  dispose();
});

test("an agent that was only brought back reads it with the person's message", () => {
  const { way, reads, mail, dispose } = window();
  way.waits({ kept: "key" });
  expect(reads()).toBe(text.rests);
  mail({ state: "delivered" });
  expect(reads()).toBe(text.given);
  dispose();
});

test("without the connection only what stays true is said", () => {
  const { way, reads, mail, away, dispose } = window();
  way.waits({ kept: "key", held: key });
  away();
  expect(reads()).toBe(text.saved);
  mail({ state: "queued", kept: "key" });
  expect(reads()).toBe(text.saved);
  vi.advanceTimersByTime(10_000);
  expect(reads(), "it ends as it would have").toBeNull();
  dispose();
});

test("a newer message of the window is left alone", () => {
  const { way, say, reads, mail, listeners, dispose } = window();
  way.waits({ kept: "key", held: key });
  expect(reads()).toBe(payer());
  say("Copied");
  mail({ state: "delivered" });
  expect(reads()).toBe("Copied");
  expect(listeners.size).toBe(0);
  vi.advanceTimersByTime(4000);
  expect(reads(), "it ends in its own time").toBeNull();
  dispose();
});
