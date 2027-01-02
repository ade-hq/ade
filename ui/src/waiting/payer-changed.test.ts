// Another payer came during an agent's work (docs/contracts/waiting.md 2, `payer_changed`): the row
// asks for a decision, and why is said as in the agent's tab.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import type {
  Common_PaidElsewhere,
  Common_Terminal,
  Common_Waits,
} from "../ipc/wire.generated";
import { nameAccounts } from "../core/comes-back";
import { heldLine } from "../core/letters-held";
import { waitWord } from "../data/projects-source";
import { language, setLanguage, strings } from "../strings";
import { rowReason, waitReason, waitSentence, waitTitle } from "./agent-wait";
import { groupAccountWaits } from "./waiting";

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

const silence = {
  ru: {
    tab: "Claude Code не отвечает, кто вошёл в аккаунт. adehq спросит снова. Письма и события для агента ждут.",
    row: "Claude Code полчаса не отвечает, кто вошёл в «Main». Письма ждут, adehq спросит ещё. Можно продолжить и без ответа, во вкладке агента.",
  },
  en: {
    tab: "Claude Code does not say who is signed in. adehq will ask again. Letters and events for the agent are waiting.",
    row: "Claude Code has not said for half an hour who is signed in to “Main”. Letters are waiting, and adehq will ask again. You can also go on without an answer, in the agent's tab.",
  },
};

test("a silent client is no word that somebody else pays", () => {
  const before = language();
  nameAccounts((id) => (id === "mine" ? "Main" : undefined));
  const waits: Common_Waits = {
    id: "payer_unanswered:1:7",
    reason: "payer_changed",
    since: "2026-12-28T01:00:00.000Z",
  };
  const on = (account_id: string) =>
    ({
      ...tab,
      waits,
      letters_held: { id: waits.id, since: waits.since },
      accounts: [{ client: "claude_code", account_id, resolved_by: "role" }],
    }) as Common_Terminal;
  try {
    for (const now of ["ru", "en"] as const) {
      setLanguage(now);
      flush();
      expect(rowReason(on("mine"), waits)).toBe(silence[now].row);
      expect(rowReason(on("gone"), waits), "no name").toBe(silence[now].tab);
      expect(waitSentence(on("mine"), waits)).toBe(silence[now].tab);
      expect(waitTitle(on("mine"), waits)).toBe("Dev");
      expect(waitWord(on("mine"))).toBe("payer_unanswered");
    }
  } finally {
    nameAccounts(() => undefined);
    setLanguage(before);
    flush();
  }
});

test("silent tabs group by account apart from limits and sign-out", () => {
  const before = language();
  nameAccounts((id) => (id === "mine" ? "Main" : undefined));
  const silentWait: Common_Waits = {
    id: "payer_unanswered:1:7",
    reason: "payer_changed",
    since: "2026-12-28T01:00:00.000Z",
  };
  const limitWait: Common_Waits = {
    id: "limit_undated:1:1000",
    reason: "limit",
    since: "2026-12-28T01:05:00.000Z",
  };
  const make = (
    id: string,
    account_id: string,
    waits: Common_Waits,
    letters_held?: Common_Terminal["letters_held"],
  ) =>
    ({
      ...tab,
      id,
      waits,
      ...(letters_held ? { letters_held } : {}),
      accounts: [{ client: "claude_code", account_id, resolved_by: "role" }],
    }) as Common_Terminal;

  const grouped = groupAccountWaits([
    make("t1", "mine", silentWait, {
      id: silentWait.id,
      since: silentWait.since,
    }),
    make("t2", "mine", silentWait, {
      id: silentWait.id,
      since: silentWait.since,
    }),
    make("t3", "mine", limitWait),
    make("t4", "other", silentWait, {
      id: silentWait.id,
      since: silentWait.since,
    }),
  ]);
  expect(grouped.map(({ id, accountWaits }) => [id, accountWaits])).toEqual([
    ["t1", 2],
    ["t3", 1],
    ["t4", 1],
  ]);

  try {
    for (const now of ["ru", "en"] as const) {
      setLanguage(now);
      flush();
      for (const signed_out of ["nobody", "expired"] as const) {
        const wait: Common_Waits = {
          id: `payer_unanswered:1:7:${signed_out}`,
          reason: "payer_changed",
          since: "2026-12-28T01:00:00.000Z",
        };
        const held = { id: wait.id, since: wait.since, signed_out };
        const first = make("s1", "mine", wait, held);
        const second = make("s2", "mine", wait, held);
        const rows = groupAccountWaits([first, second]);
        expect(
          rows.map(({ id, accountWaits }) => [id, accountWaits]),
          `${signed_out} is never grouped as silent`,
        ).toEqual([
          ["s1", undefined],
          ["s2", undefined],
        ]);
        expect(waitWord(first), `${signed_out} card word`).toBe(
          "payer_changed",
        );
        expect(rowReason(first, wait), `${signed_out} row reason`).toBe(
          heldLine(held, "claude_code"),
        );
        expect(waitTitle(first, wait), `${signed_out} title`).not.toBe("Dev");
      }
    }
  } finally {
    nameAccounts(() => undefined);
    setLanguage(before);
    flush();
  }
});
