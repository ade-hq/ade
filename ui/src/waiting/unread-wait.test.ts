// The wait `unread` (docs/contracts/waiting.md 2): an idle agent with a letter
// that nothing will wake it for.
import { expect, test } from "vitest";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import type { Common_Terminal } from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { agentWait, waitTitle } from "./agent-wait";

test("the row and the card say it in the agreed words", () => {
  expect(ru.waiting.idleUnread("Лид", 2)).toBe(
    "Лид: не прочитано писем: 2. Напишите агенту, чтобы он продолжил",
  );
  expect(en.waiting.idleUnread("Lead", 2)).toBe(
    "Lead: unread messages: 2. Write to the agent so that it goes on",
  );
  expect(ru.shell.card.waits.unread).toBe("есть непрочитанные письма");
  expect(en.shell.card.waits.unread).toBe("has unread messages");
});

test("the row has the number of the tab's own unread mark", () => {
  const before = language();
  setLanguage("en");
  try {
    const tab = {
      title: "Lead",
      unread_mail: true,
      unread_mail_count: 12,
      waits: {
        id: "unread:1:1796718330000",
        reason: "unread",
        since: "2026-12-25T06:00:00.000Z",
      },
    } as unknown as Common_Terminal;
    expect(waitTitle(tab, agentWait(tab)!)).toBe(
      en.waiting.idleUnread("Lead", 12),
    );
  } finally {
    setLanguage(before);
  }
});
