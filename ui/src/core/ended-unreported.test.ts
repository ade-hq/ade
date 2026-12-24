import { afterEach, describe, expect, test, vi } from "vitest";
import type {
  Common_AdapterNote,
  Common_AdapterVerification,
} from "../ipc/wire.generated";
import type { Language } from "../strings";

async function load(language: Language) {
  vi.resetModules();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => (key === "ade.ui.language.v1" ? language : null),
    setItem: () => undefined,
    removeItem: () => undefined,
  });
  return import("./ended-unreported");
}

afterEach(() => vi.unstubAllGlobals());

const agent = (
  verification: Common_AdapterVerification,
  ...notes: Common_AdapterNote[]
) => ({
  notes,
  session: {
    client: "claude_code" as const,
    id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
    bound_by: "launch" as const,
    verification,
    resumable: false,
  },
});

const texts = {
  ru: {
    back: "Новая сессия закончилась раньше, чем агент прислал первый отчёт. Роль вернулась к прежней сессии. Агент мог поработать над сообщением, с которым его запустили. Его вывод остался в терминале, посмотрите его, прежде чем отправлять сообщение снова.",
    alone:
      "Новая сессия закончилась раньше, чем агент прислал первый отчёт. Агент мог поработать над сообщением, с которым его запустили. Его вывод остался в терминале, посмотрите его, прежде чем отправлять сообщение снова.",
    managed:
      "Новая сессия закончилась раньше, чем агент прислал первый отчёт. Роль вернулась к прежней сессии. Агент мог поработать над сообщением, с которым его запустили. Проверьте, что уже сделано, прежде чем отправлять сообщение снова.",
  },
  en: {
    back: "The new session ended before the agent sent its first report. The role is back at its earlier session. The agent may have worked on the message it was started with. Its output is still in the terminal: read it before you send the message again.",
    alone:
      "The new session ended before the agent sent its first report. The agent may have worked on the message it was started with. Its output is still in the terminal: read it before you send the message again.",
    managed:
      "The new session ended before the agent sent its first report. The role is back at its earlier session. The agent may have worked on the message it was started with. Check what is already done before you send the message again.",
  },
} as const;

describe.each(["ru", "en"] as const)("in %s", (language) => {
  test("the role is told to be back only at a session it can go on from", async () => {
    const { endedUnreported } = await load(language);
    const say = texts[language];
    expect(endedUnreported(agent("verified", "ended_unreported"))).toBe(
      say.back,
    );
    // Its first session, or an earlier one that nothing confirmed either.
    for (const verification of ["pending", "unverified"] as const)
      expect(endedUnreported(agent(verification, "ended_unreported"))).toBe(
        say.alone,
      );
  });

  test("a role that writes in the Dialogue is not sent to a terminal", async () => {
    const { endedUnreported } = await load(language);
    expect(
      endedUnreported(
        agent("verified", "managed_dialogue", "ended_unreported"),
      ),
    ).toBe(texts[language].managed);
  });

  test("nothing is said without the core's note", async () => {
    const { endedUnreported } = await load(language);
    expect(endedUnreported(agent("verified", "lease_held"))).toBeUndefined();
    expect(endedUnreported(undefined)).toBeUndefined();
  });
});
