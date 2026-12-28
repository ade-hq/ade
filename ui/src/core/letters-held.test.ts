// Why the letters of an agent wait after its payer has changed (docs/contracts/accounts.md 1.7).
import { flush } from "solid-js";
import { expect, test } from "vitest";
import type { Common_PaidElsewhere } from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { heldLine } from "./letters-held";

const path = "/home/me/.claude/settings.json";
const wait = {
  ru: "Письма и события для агента ждут.",
  en: "Letters and events for the agent are waiting.",
};

test("the line names what pays and says that letters and events wait", () => {
  const before = language();
  const cases: [Common_PaidElsewhere | undefined, string, string][] = [
    [
      { kind: "key" },
      "Claude Code сообщает о ключе API: работа может оплачиваться по нему, а не по подписке.",
      "Claude Code reports an API key: work may be billed to it, not to the subscription.",
    ],
    [
      { kind: "key", path },
      "В настройках указан ключ API, работа может оплачиваться по нему, а не по подписке.",
      "The settings name an API key: work may be billed to it, not to the subscription.",
    ],
    [
      { kind: "way" },
      "Подписка не подтверждена: программа вошла по токену, и adehq не видит, кто за него платит.",
      "The subscription is not confirmed: the program signed in with a token, and adehq cannot see who pays for it.",
    ],
    [
      { kind: "address", path },
      `В файле настроек ${path} указан другой адрес сервиса, поэтому adehq не знает, кто оплачивает работу.`,
      `The settings file ${path} names another service address, so adehq does not know who pays for the work.`,
    ],
    [
      undefined,
      "Claude Code не отвечает, кто вошёл в аккаунт. adehq спросит снова.",
      "Claude Code does not say who is signed in. adehq will ask again.",
    ],
  ];
  try {
    for (const now of ["ru", "en"] as const) {
      setLanguage(now);
      flush();
      for (const [paid_elsewhere, ru, en] of cases) {
        const held = {
          id: "payer:1:1",
          since: "2026-12-28T02:00:00.000Z",
          ...(paid_elsewhere ? { paid_elsewhere } : {}),
        };
        expect(heldLine(held, "claude_code")).toBe(
          `${now === "ru" ? ru : en} ${wait[now]}`,
        );
      }
    }
  } finally {
    setLanguage(before);
    flush();
  }
});

test("the line says that nobody is signed in, or that the sign-in has expired", () => {
  const before = language();
  const cases = {
    nobody: {
      ru: "В аккаунт Claude Code никто не вошёл. Письма и события для агента ждут, пока вы не войдёте.",
      en: "Nobody is signed in to the Claude Code account. Letters and events for the agent wait until you sign in.",
    },
    expired: {
      ru: "Вход в аккаунт Claude Code истёк. Письма и события для агента ждут, пока вы не войдёте.",
      en: "The sign-in to the Claude Code account has expired. Letters and events for the agent wait until you sign in.",
    },
  };
  try {
    for (const now of ["ru", "en"] as const) {
      setLanguage(now);
      flush();
      for (const why of ["nobody", "expired"] as const)
        expect(heldLine({ signed_out: why }, "claude_code")).toBe(
          cases[why][now],
        );
    }
  } finally {
    setLanguage(before);
    flush();
  }
});
