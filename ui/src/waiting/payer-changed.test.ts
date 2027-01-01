// Another payer came during an agent's work (docs/contracts/waiting.md 2, `payer_changed`): the row
// asks for a decision, and why is said as in the agent's tab.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import type {
  Common_PaidElsewhere,
  Common_Terminal,
  Common_Waits,
} from "../ipc/wire.generated";
import { heldLine } from "../core/letters-held";
import { language, setLanguage, strings } from "../strings";
import { waitReason, waitSentence, waitTitle } from "./agent-wait";

const path = "/home/me/.claude/settings.json";
const tab = {
  title: "Dev",
  agent: {
    client: "claude_code",
    notes: [] as NonNullable<Common_Terminal["agent"]>["notes"],
  },
} as Common_Terminal;

const ru = {
  title: "Dev: работа может идти не по подписке, решите, продолжать ли",
  short: "работа может идти не по подписке",
  end: "Письма и события для агента ждут.",
  why: [
    "Claude Code сообщает о ключе API: работа может оплачиваться по нему, а не по подписке.",
    "В настройках указан ключ API, работа может оплачиваться по нему, а не по подписке.",
    "Подписка не подтверждена: программа вошла по токену, и adehq не видит, кто за него платит.",
    `В файле настроек ${path} указан другой адрес сервиса, поэтому adehq не знает, кто оплачивает работу.`,
  ],
};
const en: typeof ru = {
  title: "Dev: work may not be on the subscription, decide whether to go on",
  short: "work may not be on the subscription",
  end: "Letters and events for the agent are waiting.",
  why: [
    "Claude Code reports an API key: work may be billed to it, not to the subscription.",
    "The settings name an API key: work may be billed to it, not to the subscription.",
    "The subscription is not confirmed: the program signed in with a token, and adehq cannot see who pays for it.",
    `The settings file ${path} names another service address, so adehq does not know who pays for the work.`,
  ],
};
const payers: Common_PaidElsewhere[] = [
  { kind: "key" },
  { kind: "key", path },
  { kind: "way" },
  { kind: "address", path },
];

test("the row asks for a decision and says why in the words of the tab", () => {
  const before = language();
  try {
    for (const [now, words] of [
      ["ru", ru],
      ["en", en],
    ] as const) {
      setLanguage(now);
      flush();
      for (const [index, paid_elsewhere] of payers.entries()) {
        const wait: Common_Waits = {
          id: "payer:1:1",
          reason: "payer_changed",
          since: "2026-12-28T01:00:00.000Z",
          paid_elsewhere,
        };
        const why = `${words.why[index]} ${words.end}`;
        expect(waitTitle(tab, wait)).toBe(words.title);
        expect(waitReason(wait, "claude_code"), "why in the row").toBe(why);
        expect(waitSentence(tab, wait)).toBe(`${words.title}. ${why}`);
      }
      expect(strings.shell.card.waits.payer_changed).toBe(words.short);
    }
  } finally {
    setLanguage(before);
    flush();
  }
});

test("the row of a long wait says what the tab says of the sign-in", () => {
  const wait: Common_Waits = {
    id: "payer_unanswered:1:7:nobody",
    reason: "payer_changed",
    since: "2026-12-28T01:00:00.000Z",
  };
  const held = {
    id: wait.id,
    since: wait.since,
    signed_out: "nobody",
  } as const;
  const why = heldLine(held, "claude_code");
  expect(waitReason(wait, "claude_code", held)).toBe(why);
  expect(waitSentence({ ...tab, letters_held: held }, wait)).toBe(
    `${waitTitle(tab, wait)}. ${why}`,
  );
  expect(waitReason(wait, "claude_code"), "a silent client").not.toBe(why);
});
