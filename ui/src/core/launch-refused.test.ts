// ADE-654: a refused start or resume names what about the client stands in the way.
import { afterEach, describe, expect, test, vi } from "vitest";
import type { Language } from "../strings";

async function load(language: Language) {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? language : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  const [errors, client] = await Promise.all([
    import("./errors"),
    import("../ipc/client"),
  ]);
  return { ...errors, ...client };
}

afterEach(() => vi.unstubAllGlobals());

const texts = {
  ru: {
    tooOld: (name: string) =>
      `Сессия не продолжена: версия ${name} слишком старая или не определена. Обновите ${name} и повторите.`,
    off: (name: string) =>
      `Сессия не продолжена: в настройках ${name} отключены хуки, а без них adehq не видит, что делает агент. Включите хуки и повторите.`,
    route:
      "Агент не запущен: в этой версии Antigravity ваши настройки перевели бы его с подписки на оплату по ключу API или через Google Cloud. Обновите Antigravity или уберите их.",
    held: "Эту сессию сейчас нельзя продолжить",
  },
  en: {
    tooOld: (name: string) =>
      `The session was not resumed: the ${name} version is too old or unknown. Update ${name} and try again.`,
    off: (name: string) =>
      `The session was not resumed: hooks are switched off in the ${name} settings, and without them adehq cannot see what the agent does. Switch them on and try again.`,
    route:
      "The agent was not started: in this version of Antigravity, your settings would move it from the subscription to paying by an API key or through Google Cloud. Update Antigravity, or remove those settings.",
    held: "This session cannot be resumed right now",
  },
};

describe.each(["ru", "en"] as const)("a refused launch in %s", (lang) => {
  const words = texts[lang];

  test.each([
    ["client_too_old", "claude_code", words.tooOld("Claude Code")],
    ["client_too_old", "qwen_code", words.tooOld("Qwen Code")],
    ["hooks_disabled", "claude_code", words.off("Claude Code")],
    ["hooks_disabled", "qwen_code", words.off("Qwen Code")],
    // A client that this app does not know yet, and a reason without one: the general line.
    ["hooks_disabled", "later", words.held],
    ["unverified", undefined, words.held],
  ])("a resume with %s of %s", async (reason, client, line) => {
    const { CoreError, describeError } = await load(lang);
    const refused = new CoreError({
      code: "not_resumable",
      message: "The core's words",
      retryable: false,
      admitted: false,
      details: { reason, ...(client ? { client } : {}) },
    });
    expect(describeError(refused).text).toBe(line);
  });

  test("a start that the settings would lead off the subscription", async () => {
    const { CoreError, describeError } = await load(lang);
    const refused = new CoreError({
      code: "unsupported",
      message: "The core's words",
      retryable: false,
      admitted: false,
      details: {
        what: "billing_route",
        reason: "billing_route",
        client: "antigravity",
      },
    });
    expect(describeError(refused).text).toBe(words.route);
  });
});
