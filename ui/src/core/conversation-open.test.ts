// ADE-597: a conversation that is open in a terminal names its tab, and recovery waits for it.
import { afterEach, describe, expect, test, vi } from "vitest";
import type { Language } from "../strings";

async function load(language: Language) {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? language : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  const [errors, client, strings] = await Promise.all([
    import("./errors"),
    import("../ipc/client"),
    import("../strings"),
  ]);
  return { ...errors, ...client, ...strings };
}

afterEach(() => vi.unstubAllGlobals());

const texts = {
  ru: {
    open: "Этот разговор открыт в терминале «Codex · 3». Завершите его там, потом продолжите здесь.",
    held: "Эту сессию сейчас нельзя продолжить",
    changed:
      "Разговор изменился, пока adehq его копировал. Запустите ещё раз. Если он открыт где-то ещё, сначала остановите его там.",
    tooOld:
      "Сессия не продолжена: версия Antigravity слишком старая или не определена. Обновите Antigravity и начните новую сессию.",
    waiting: "Ждёт, пока разговор не завершат в терминале проекта",
    reset: "Ждёт сброса лимита",
    failed: "разговор открыт в терминале",
    preview:
      "Продолжить этот разговор пока нельзя: он открыт в терминале, или adehq ещё не убедился, что прежний процесс агента завершён.",
  },
  en: {
    open: "This conversation is open in the terminal “Codex · 3”. End it there, then continue here.",
    held: "This session cannot be resumed right now",
    changed:
      "The conversation changed while adehq was copying it. Start it again. If it is open somewhere else, stop it there first.",
    tooOld:
      "The session was not resumed: the Antigravity version is too old or unknown. Update Antigravity and start a new session.",
    waiting: "Waiting until the conversation ends in the project terminal",
    reset: "Waiting for the limit to reset",
    failed: "the conversation is open in a terminal",
    preview:
      "This conversation cannot be continued yet: it is open in a terminal, or adehq has not yet confirmed that the agent's previous process ended.",
  },
};

describe.each(["ru", "en"] as const)(
  "a conversation open in a terminal in %s",
  (lang) => {
    const words = texts[lang];

    test.each([
      [{ id: "tab", client: "codex", position: 2 }, words.open],
      // An agent has it, and a client that this app does not know yet: the general line.
      [undefined, words.held],
      [{ id: "tab", client: "later", position: 2 }, words.held],
    ])("the refusal with the terminal %j", async (terminal, line) => {
      const { CoreError, describeError } = await load(lang);
      const refused = new CoreError({
        code: "not_resumable",
        message: "The core's words",
        retryable: false,
        admitted: false,
        details: { reason: "lease_held", ...(terminal ? { terminal } : {}) },
      });
      expect(describeError(refused).text).toBe(line);
    });

    // ADE-1024: the words stand also where a screen of moves has words of its own.
    test("the refusal of a conversation that changed while it was copied", async () => {
      const { CoreError, describeError } = await load(lang);
      const { moveErrorText } = await import("./moves");
      const refused = new CoreError({
        code: "not_resumable",
        message: "The core's words",
        retryable: false,
        admitted: false,
        details: { reason: "changed" },
      });
      for (const texts of [undefined, moveErrorText])
        expect(describeError(refused, false, texts).text).toBe(words.changed);
    });

    // ADE-644: the client is older than the versions that can resume the session.
    test.each([
      ["antigravity", words.tooOld],
      ["later", words.held],
    ])("the refusal of a %s that is too old", async (client, line) => {
      const { CoreError, describeError } = await load(lang);
      const refused = new CoreError({
        code: "not_resumable",
        message: "The core's words",
        retryable: false,
        admitted: false,
        details: { reason: "client_too_old", client },
      });
      expect(describeError(refused).text).toBe(line);
    });

    test("recovery waits for it and says so when a day has passed", async () => {
      const { strings } = await load(lang);
      const { waiting, waitingFor, reasons } = strings.control.recovery;
      expect(waitingFor(waiting.session_open ?? "")).toBe(words.waiting);
      // Only a reason that is a clause takes the comma.
      expect(waitingFor(waiting.limit ?? "")).toBe(words.reset);
      expect(reasons.session_open).toBe(words.failed);
      expect(strings.handover.resumeReasons.lease_held).toBe(words.preview);
    });
  },
);
