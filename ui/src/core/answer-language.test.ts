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
    client: "Русский, как в интерфейсе",
    ru: "Русский",
    en: "Английский",
    next: "Применится при следующем запуске",
    notApplied:
      "При этом запуске язык ответов не задан. Агент отвечает на языке из настроек Qwen Code.",
    willBe: "Язык общения с вами: ",
  },
  en: {
    client: "English, as in the interface",
    ru: "Russian",
    en: "English",
    next: "Applies on next start",
    notApplied:
      "This launch did not set the reply language. The agent uses the language set in Qwen Code.",
    willBe: "Language used with you: ",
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

test("OpenCode takes a language as the others do", async () => {
  const { languagePatch, shownLanguage } = await load("en");
  const english = { profile: { answer_language: "en" } };
  expect(shownLanguage("open_code2", "ru", "en")).toBe("en");
  expect(languagePatch("open_code2", "ru", "en")).toEqual(english);
  expect(languagePatch("open_code2", null, "en")).toEqual(english);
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
    expect(
      savedLanguageNote(agent("codex", lang === "ru" ? "en" : "ru"), null),
    ).toBe(words.next);
    expect(
      savedLanguageNote(
        agent("qwen_code", "ru", ["language_not_applied"]),
        "ru",
      ),
    ).toBe(words.notApplied);
    // Saved while OpenCode did not take it, so the next start does.
    expect(savedLanguageNote(agent("open_code2", null), "ru")).toBe(words.next);
    expect(savedLanguageNote(agent("open_code2", null), null)).toBeUndefined();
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
      words.willBe + words.ru,
    );
  });
});
