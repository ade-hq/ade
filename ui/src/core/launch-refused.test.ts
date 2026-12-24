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
    provider:
      "Агент не запущен: в этой версии Antigravity ваша настройка modelProvider перевела бы его с подписки на оплату по ключу API. Обновите Antigravity до 1.5.32 или новее либо уберите modelProvider.",
    cloud:
      "Агент не запущен: в этой версии Antigravity вход через Google Cloud (настройка enableAdc) перевёл бы его с подписки на оплату через Google Cloud. Обновите Antigravity до 1.5.32 или новее либо выключите enableAdc.",
    both: "Агент не запущен: в этой версии Antigravity ваши настройки modelProvider и enableAdc (вход через Google Cloud) перевели бы его с подписки на оплату по ключу API или через Google Cloud. Обновите Antigravity до 1.5.32 или новее либо уберите обе настройки.",
    unsupported: "Ядро пока не умеет это делать",
    held: "Эту сессию сейчас нельзя продолжить",
  },
  en: {
    tooOld: (name: string) =>
      `The session was not resumed: the ${name} version is too old or unknown. Update ${name} and try again.`,
    off: (name: string) =>
      `The session was not resumed: hooks are switched off in the ${name} settings, and without them adehq cannot see what the agent does. Switch them on and try again.`,
    provider:
      "The agent was not started: in this version of Antigravity, your modelProvider setting would move it from the subscription to paying by an API key. Update Antigravity to 1.5.32 or later, or remove modelProvider.",
    cloud:
      "The agent was not started: in this version of Antigravity, signing in through Google Cloud (the enableAdc setting) would move it from the subscription to paying through Google Cloud. Update Antigravity to 1.5.32 or later, or switch enableAdc off.",
    both: "The agent was not started: in this version of Antigravity, your modelProvider and enableAdc (Google Cloud sign-in) settings would move it from the subscription to paying by an API key or through Google Cloud. Update Antigravity to 1.5.32 or later, or remove both settings.",
    unsupported: "The core does not support this action yet",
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

  test.each([
    [["model_provider"], words.provider],
    [["google_cloud"], words.cloud],
    [["model_provider", "google_cloud"], words.both],
    // One that this app does not know: the core's message names it.
    [["model_provider", "later"], words.unsupported],
  ])("a start that %s leads off the subscription", async (routes, line) => {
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
        routes,
        min_version: "1.5.32",
      },
    });
    expect(describeError(refused).text).toBe(line);
  });
});
