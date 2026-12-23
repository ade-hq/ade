// ADE-417: what the answer language rows send and say (control.md section 10).
import { afterEach, describe, expect, test, vi } from "vitest";
import type { Common_AdapterBinding } from "../ipc/wire.generated";
import type { Language } from "../strings";

async function load(language: Language) {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? language : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  const [rows, errors, client] = await Promise.all([
    import("./answer-language"),
    import("./errors"),
    import("../ipc/client"),
  ]);
  return { ...rows, ...errors, ...client };
}

afterEach(() => vi.unstubAllGlobals());

const texts = {
  ru: {
    client: "Как у клиента",
    ru: "Русский",
    en: "Английский",
    next: "Применится при следующем запуске",
    unavailable: "Для OpenCode пока недоступно",
    openCode:
      "В OpenCode язык ответов пока не применяется. OpenCode работает со своими настройками.",
    notApplied:
      "При этом запуске язык ответов не задан. Агент отвечает так, как настроен его клиент.",
    willBe: "Язык ответов: ",
  },
  en: {
    client: "As the client",
    ru: "Russian",
    en: "English",
    next: "Applies on next start",
    unavailable: "Not available for OpenCode yet",
    openCode:
      "Answer language is not applied in OpenCode yet. OpenCode runs with its own settings.",
    notApplied:
      "This launch did not set the answer language. The agent answers as its client is set up.",
    willBe: "Answer language: ",
  },
};

const agent = (
  client: Common_AdapterBinding["client"],
  asked: "ru" | "en" | null,
  notes: Common_AdapterBinding["notes"] = [],
): Pick<Common_AdapterBinding, "client" | "profile" | "notes"> => ({
  client,
  notes,
  ...(asked ? { profile: { answer_language: asked } } : {}),
});

test("a request carries a language only when the row shows another one", async () => {
  const { languagePatch } = await load("en");
  const sends = (language: "ru" | "en" | null) => ({
    profile: { answer_language: language },
  });
  expect(languagePatch("codex", null, undefined)).toEqual({});
  expect(languagePatch("codex", "ru", undefined)).toEqual({});
  expect(languagePatch("codex", "ru", "ru")).toEqual({});
  expect(languagePatch("codex", null, "ru")).toEqual(sends("ru"));
  expect(languagePatch("codex", "ru", "en")).toEqual(sends("en"));
  expect(languagePatch("codex", "ru", null)).toEqual(sends(null));
});

test("OpenCode gets no language, only the clear of a saved one", async () => {
  const { languagePatch, shownLanguage } = await load("en");
  // Picked while another client was chosen.
  expect(shownLanguage("open_code2", "ru", "en")).toBe("ru");
  expect(languagePatch("open_code2", "ru", "en")).toEqual({});
  expect(languagePatch("open_code2", null, "en")).toEqual({});
  expect(languagePatch("open_code2", null, null)).toEqual({});
  expect(languagePatch("open_code2", "ru", null)).toEqual({
    profile: { answer_language: null },
  });
});

describe.each(["ru", "en"] as const)("the lines in %s", (lang) => {
  const words = texts[lang];

  test("the role's menu says when the value works and why it does not", async () => {
    const { savedLanguageNote } = await load(lang);
    expect(savedLanguageNote(agent("codex", null), null)).toBeUndefined();
    expect(savedLanguageNote(agent("codex", "ru"), "ru")).toBeUndefined();
    expect(savedLanguageNote(agent("codex", null), "ru")).toBe(words.next);
    expect(savedLanguageNote(agent("codex", "ru"), null)).toBe(words.next);
    expect(
      savedLanguageNote(
        agent("qwen_code", "ru", ["language_not_applied"]),
        "ru",
      ),
    ).toBe(words.notApplied);
    expect(
      savedLanguageNote(
        agent("open_code2", null, ["language_not_applied"]),
        "ru",
      ),
    ).toBe(words.openCode);
    expect(savedLanguageNote(agent("open_code2", null), null)).toBe(
      words.unavailable,
    );
  });

  test("the pack confirmation names the new agent's language", async () => {
    const { launchLanguageLine } = await load(lang);
    expect(launchLanguageLine("codex", null, undefined)).toBeUndefined();
    expect(launchLanguageLine("codex", "ru", undefined)).toBe(
      words.willBe + words.ru,
    );
    expect(launchLanguageLine("codex", "ru", { answer_language: "en" })).toBe(
      words.willBe + words.en,
    );
    expect(launchLanguageLine("codex", "ru", { answer_language: null })).toBe(
      words.willBe + words.client,
    );
    expect(launchLanguageLine("open_code2", "ru", undefined)).toBe(
      words.openCode,
    );
    expect(
      launchLanguageLine("open_code2", "ru", { answer_language: null }),
    ).toBeUndefined();
  });

  test("a language refused for OpenCode says so", async () => {
    const { CoreError, describeError } = await load(lang);
    const refused = new CoreError({
      code: "unsupported",
      message: "The core's words",
      retryable: false,
      admitted: false,
      details: { what: "role_profile_client", client: "open_code2" },
    });
    expect(describeError(refused).text).toBe(words.unavailable);
  });
});
