// ADE-537: OpenCode does not start without a model the person chose or set (adapters.md 6.8).
import { afterEach, describe, expect, test, vi } from "vitest";
import type { Common_AdapterHandover } from "../ipc/wire.generated";
import type { Language } from "../strings";

async function load(language: Language) {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? language : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  const [errors, client, handover, strings] = await Promise.all([
    import("./errors"),
    import("../ipc/client"),
    import("./handover"),
    import("../strings"),
  ]);
  const { modelChangeText } = await import("./opencode-model");
  return { ...errors, ...client, ...handover, ...strings, modelChangeText };
}

afterEach(() => vi.unstubAllGlobals());

const texts = {
  ru: {
    notChosen:
      "Выберите модель: adehq не нашёл её в настройках OpenCode. Без неё OpenCode может отправить ваш текст своей бесплатной модели.",
    named:
      "OpenCode не нашёл модель standin/absent. Проверьте вход и настройки OpenCode или выберите другую модель.",
    unnamed:
      "OpenCode не нашёл модель. Проверьте вход и настройки OpenCode или выберите другую модель.",
    unconfirmed:
      "OpenCode не подтвердил модель standin/preset. Агент не запущен, текст не отправлен. Попробуйте ещё раз.",
    unreadable:
      "adehq не запустил OpenCode: не удалось прочитать его настройки в переменной окружения OPENCODE_CONFIG_CONTENT. Исправьте её значение или уберите переменную, затем перезапустите ядро adehq.",
    picked:
      "Агент продолжил на модели standin/preset, выбранной в adehq. До перезапуска работала standin/other.",
    set: "Агент продолжил на модели standin/preset из настроек OpenCode. До перезапуска работала standin/other.",
  },
  en: {
    notChosen:
      "Choose a model: adehq found none in OpenCode's settings. Without one, OpenCode may send your text to a free model of its own.",
    named:
      "OpenCode did not find the model standin/absent. Check OpenCode's sign-in and settings, or choose another model.",
    unnamed:
      "OpenCode did not find the model. Check OpenCode's sign-in and settings, or choose another model.",
    unconfirmed:
      "OpenCode did not confirm the model standin/preset. The agent was not started and no text was sent. Try again.",
    unreadable:
      "adehq did not start OpenCode: it could not read its settings in the environment variable OPENCODE_CONFIG_CONTENT. Correct the value or remove the variable, then restart the adehq core.",
    picked:
      "The agent went on with standin/preset, picked in adehq. Before the restart it ran on standin/other.",
    set: "The agent went on with standin/preset from OpenCode's settings. Before the restart it ran on standin/other.",
  },
};

const failed = (
  reason: string,
  model: string | null,
): Common_AdapterHandover => ({
  id: "01a254bc-f780-7010-8010-5eed00000537",
  kind: "other_client",
  phase: "failed",
  phase_started_at: "2026-12-23T00:00:00.000Z",
  deadline_at: null,
  input_held: false,
  confirm: false,
  from: {
    generation: 1,
    client: "codex",
    model: null,
    effort: null,
    account_id: null,
    session_id: null,
  },
  to: {
    generation: null,
    client: "open_code2",
    model,
    effort: null,
    account_id: null,
  },
  note: { state: "skipped", reason: "not_requested", bytes: null },
  parts: [],
  pack_sha256: null,
  pack_bytes: null,
  pack_kept: false,
  failure: { code: "unsupported", phase: "starting", reason },
  running: "none",
  created_at: "2026-12-23T00:00:00.000Z",
  ended_at: "2026-12-23T00:00:01.000Z",
});

describe.each(["ru", "en"] as const)(
  "a refused OpenCode start in %s",
  (lang) => {
    const words = texts[lang];

    test.each([
      ["opencode_model_not_chosen", null, words.notChosen],
      ["opencode_model_not_found", "standin/absent", words.named],
      // The model came from the person's settings, and a failed handover does not keep its name.
      ["opencode_model_not_found", null, words.unnamed],
      ["opencode_model_not_confirmed", "standin/preset", words.unconfirmed],
      ["opencode_content_unreadable", null, words.unreadable],
    ] as const)("%s with the model %s", async (what, model, line) => {
      const { CoreError, describeError, failureLines, strings } =
        await load(lang);
      const refused = new CoreError({
        code: "unsupported",
        message: "The core's words",
        retryable: false,
        admitted: false,
        details: { what, reason: what, ...(model ? { model } : {}) },
      });
      expect(describeError(refused).text).toBe(line);
      expect(describeError(refused, true).text).toBe(line);
      expect(failureLines(failed(what, model))).toContain(line);
      expect(strings.control.recovery.reasons[what]).toBeTruthy();
    });

    test("a session that goes on with another model says which", async () => {
      const { modelChangeText } = await load(lang);
      const change = { model: "standin/preset", before: "standin/other" };
      expect(modelChangeText({ ...change, picked: true })).toBe(words.picked);
      expect(modelChangeText({ ...change, picked: false })).toBe(words.set);
    });
  },
);
