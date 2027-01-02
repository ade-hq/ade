// ADE-431: a refused replacement says why in the words of a refused start,
// keeps the core's own message, and says what runs only as the core does.
import { afterEach, describe, expect, test, vi } from "vitest";
import type {
  Common_AdapterHandover,
  Common_AdapterHandoverFailure,
} from "../ipc/wire.generated";
import type { Language } from "../strings";

const failed = (
  failure: Common_AdapterHandoverFailure | null,
  running: Common_AdapterHandover["running"] = "none",
): Common_AdapterHandover => ({
  id: "01a254bc-f780-7010-8010-5eed00000101",
  kind: "fresh_session",
  phase: "failed",
  phase_started_at: "2026-12-10T10:00:00.000Z",
  deadline_at: null,
  input_held: false,
  confirm: false,
  from: {
    generation: 1,
    client: "claude_code",
    model: null,
    effort: null,
    account_id: null,
    session_id: null,
  },
  to: {
    generation: null,
    client: "claude_code",
    model: null,
    effort: null,
    account_id: null,
  },
  note: { state: "skipped", reason: "not_requested", bytes: null },
  parts: [],
  pack_sha256: null,
  pack_bytes: null,
  pack_kept: false,
  failure,
  running,
  created_at: "2026-12-10T09:59:00.000Z",
  ended_at: "2026-12-10T10:00:00.000Z",
});

/** The modules as a window in `language` loads them. */
async function load(language: Language) {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? language : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  const [handover, errors, client] = await Promise.all([
    import("./handover"),
    import("./errors"),
    import("../ipc/client"),
  ]);
  const refusal = (
    code: string,
    message: string,
    details: Record<string, unknown>,
  ) =>
    new client.CoreError({
      code,
      message,
      retryable: false,
      admitted: false,
      details,
    });
  return { ...handover, ...errors, refusal };
}

afterEach(() => vi.unstubAllGlobals());

const texts = {
  ru: {
    step: "Передача не удалась на шаге «запуск нового агента»: новый агент не запустился.",
    none: "Агент остановлен, новый не запущен",
    outgoing: "Прежний агент продолжает работать.",
    incoming: "Новый агент работает.",
    code: "Код ответа: spawn_failed",
    unknown: "adehq ответил ошибкой spawn_failed.",
    bubblewrap_missing:
      "Для запуска в песочнице нужен Bubblewrap (bwrap). Установите Bubblewrap или выключите песочницу.",
    sandbox_setup_failed:
      "Песочница не запускается на этом компьютере. Чаще всего система не разрешает bwrap создавать «user namespaces». Найдите в справке системы, как это разрешить, или попросите администратора. Песочницу можно и выключить.",
    sandbox_launch_failed:
      "Песочница не запустилась. Устраните причину, указанную ниже, и запустите агента снова или выключите песочницу.",
    signed_out: "В аккаунте не выполнен вход",
  },
  en: {
    step: "The handover failed at “starting the new agent”: the new agent did not start.",
    none: "The agent is stopped, and no new one started",
    outgoing: "The previous agent keeps working.",
    incoming: "The new agent is working.",
    code: "Response code: spawn_failed",
    unknown: "adehq answered with error spawn_failed.",
    bubblewrap_missing:
      "Worktree sandbox could not start because Bubblewrap (bwrap) is missing. Install Bubblewrap or choose Off.",
    sandbox_setup_failed:
      "The sandbox does not start on this computer. Most often the system does not let bwrap create “user namespaces”. Look up in the system's documentation how to allow it, or ask the administrator. You can also turn the sandbox off.",
    sandbox_launch_failed:
      "The sandbox did not start. Fix the cause shown below and start the agent again, or turn the sandbox off.",
    signed_out: "The account is signed out",
  },
};

describe.each(["ru", "en"] as const)("a refused replacement in %s", (lang) => {
  const words = texts[lang];

  // ADE-660: the first is one cause, and the words say it; the second stands for several.
  test.each([
    ["bubblewrap_missing", "bubblewrap_missing"],
    ["sandbox_setup_failed", "The core's words · sandbox_setup_failed"],
    ["sandbox_launch_failed", "The core's words · sandbox_launch_failed"],
  ] as const)(
    "%s reads as at a start, at once and later",
    async (reason, detail) => {
      const ui = await load(lang);
      const error = ui.refusal("spawn_failed", "The core's words", {
        platform_code: reason,
      });
      const shown = ui.describeError(error, false, ui.handoverErrorText);
      expect(shown).toEqual(ui.describeError(error));
      expect(shown).toEqual({
        text: words[reason],
        detail: `${words.code} · ${detail}`,
      });

      const later = failed({
        code: "spawn_failed",
        phase: "starting",
        reason,
        message: "The core's words",
      });
      expect(ui.failureLines(later)).toEqual([
        words.step,
        words[reason],
        words.none,
      ]);
      expect(ui.failureDetail(later)).toBe(shown.detail);
    },
  );

  test("a reason without its own text keeps the core's message", async () => {
    const ui = await load(lang);
    const shown = ui.describeError(
      ui.refusal("spawn_failed", "The terminal could not start", {
        platform_code: "not_found",
      }),
      false,
      ui.handoverErrorText,
    );
    expect(shown).toEqual({
      text: words.unknown,
      detail: `${words.code} · The terminal could not start · not_found`,
    });
    const later = failed({
      code: "spawn_failed",
      phase: "starting",
      reason: "not_found",
      message: "The terminal could not start",
    });
    expect(ui.failureLines(later)).toEqual([words.step, words.none]);
    expect(ui.failureDetail(later)).toBe(shown.detail);
  });

  test("an account's reason reads as at a start", async () => {
    const ui = await load(lang);
    const error = ui.refusal("account_unusable", "The account cannot start", {
      reason: "signed_out",
    });
    expect(ui.describeError(error, false, ui.handoverErrorText)).toEqual(
      ui.describeError(error),
    );
    expect(
      ui.failureLines(
        failed({
          code: "account_unusable",
          phase: "starting",
          reason: "signed_out",
        }),
      )[1],
    ).toBe(words.signed_out);
  });

  test("a record from before the reason reads as it did", async () => {
    const ui = await load(lang);
    const old = failed({ code: "spawn_failed", phase: "starting" });
    expect(ui.failureLines(old)).toEqual([words.step, words.none]);
    expect(ui.failureDetail(old)).toBeUndefined();
    expect(ui.failureDetail(failed(null))).toBeUndefined();
  });

  test("what runs is the core's word", async () => {
    const ui = await load(lang);
    for (const running of ["none", "outgoing", "incoming"] as const)
      expect(
        ui
          .failureLines(
            failed({ code: "spawn_failed", phase: "starting" }, running),
          )
          .at(-1),
      ).toBe(words[running]);
  });
});
