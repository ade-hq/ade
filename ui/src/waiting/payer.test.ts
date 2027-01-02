// Settings that hide who pays (docs/contracts/accounts.md 1.7): the row of an agent that adehq does
// not start itself, the card of a start that an agent asks for, and a kept letter.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import { approvalWhy } from "../core/approvals";
import type {
  Common_ControlApproval,
  Common_PaidElsewhere,
  Common_Terminal,
  Common_Waits,
} from "../ipc/wire.generated";
import { language, setLanguage, strings } from "../strings";
import { waitWord } from "../data/projects-source";
import {
  payerUnknown,
  restartObstacle,
  waitReason,
  waitSentence,
  waitTitle,
} from "./agent-wait";

const path = "/home/me/.claude/settings.json";
const tab = { title: "Dev", unread_mail_count: 1 } as Common_Terminal;

function inEach(says: (told: (ru: string, en: string) => string) => void) {
  const before = language();
  try {
    for (const now of ["ru", "en"] as const) {
      setLanguage(now);
      flush();
      says((ru, en) => (now === "ru" ? ru : en));
    }
  } finally {
    setLanguage(before);
    flush();
  }
}

const waits = (
  reason: Common_Waits["reason"],
  paid_elsewhere: Common_PaidElsewhere,
): Common_Waits => ({
  id: "wait",
  reason,
  since: "2026-12-27T06:00:00.000Z",
  paid_elsewhere,
});

const card = (
  reasons: Common_ControlApproval["reasons"],
  paid_elsewhere?: Common_PaidElsewhere,
) =>
  ({
    op: "agent.start",
    reasons,
    subject: { terms: { paid_elsewhere } },
  }) as unknown as Common_ControlApproval;

const hidden: [Common_PaidElsewhere, [string, string], [string, string]][] = [
  [
    { kind: "address", path },
    [
      `В файле настроек ${path} указан другой адрес сервиса, поэтому adehq не знает, кто оплачивает работу`,
      `The settings file ${path} names another service address, so adehq does not know who pays for the work`,
    ],
    ["Запустите его сами.", "Start it yourself."],
  ],
  [
    { kind: "way", path },
    [
      `В файле настроек ${path} указан другой способ оплаты, поэтому adehq не знает, кто оплачивает работу`,
      `The settings file ${path} sets another way to pay, so adehq does not know who pays for the work`,
    ],
    ["Запустите его сами.", "Start it yourself."],
  ],
  [
    { kind: "way", variable: "ANTHROPIC_AUTH_TOKEN" },
    [
      "В окружении компьютера (ANTHROPIC_AUTH_TOKEN) указан другой способ оплаты, поэтому adehq не знает, кто оплачивает работу",
      "The computer's environment (ANTHROPIC_AUTH_TOKEN) sets another way to pay, so adehq does not know who pays for the work",
    ],
    ["Запустите его сами.", "Start it yourself."],
  ],
  [
    { kind: "unreadable", path },
    [
      `Файл настроек ${path} не читается, поэтому adehq не знает, кто оплачивает работу`,
      `The settings file ${path} cannot be read, so adehq does not know who pays for the work`,
    ],
    [
      "Проверьте файл или запустите агента сами.",
      "Check the file or start the agent yourself.",
    ],
  ],
];

test("the row and the kept letter name the file or the variable and what to do", () => {
  inEach((told) => {
    for (const [named, first, last] of hidden) {
      const rest = told(
        ", и сам агента не запускает. ",
        " and does not start the agent itself. ",
      );
      const whole = told(...first) + rest + told(...last);
      expect(payerUnknown(waits("limit_reset", named))).toBe(whole);
      expect(waitReason(waits("limit_reset", named))).toBe(whole);
      const letter = waits("unread", named);
      const title = told("Dev: есть письмо", "Dev: there is a letter");
      expect(waitTitle(tab, letter)).toBe(title);
      expect(waitReason(letter)).toBe(whole);
      expect(waitSentence(tab, letter)).toBe(`${title}. ${whole}`);
    }
  });
});

test("a limit with an unconfirmed payer asks the person to start it only once", () => {
  inEach((told) => {
    for (const payer of [
      { kind: "way" } as const,
      ...hidden.map(([payer]) => payer),
    ]) {
      for (const byRoom of [false, true]) {
        const wait: Common_Waits = {
          ...waits("limit_reset", payer),
          ...(byRoom && { by_room: true }),
        };
        const title = byRoom
          ? told("Dev: лимит снова свободен", "Dev: limit has room again")
          : told("Dev: лимит сброшен", "Dev: limit reset");
        expect(waitTitle(tab, wait)).toBe(title);
        expect(waitSentence(tab, wait)).toBe(title);
        expect(waitReason(wait)).toBe(payerUnknown(wait));
        const word = waitWord({ ...tab, waits: wait })!;
        expect(strings.shell.card.waits[word]).toBe(
          byRoom
            ? told(
                "лимит снова свободен, ждёт вас",
                "limit has room again, waiting for you",
              )
            : told("лимит сброшен, ждёт вас", "limit reset, waiting for you"),
        );
      }
    }
  });
});

test("the waiting titles follow a change of language without reloading", () => {
  inEach((told) => {
    for (const [reason, ru, en] of [
      [
        "permission",
        "Dev: нужно ваше разрешение",
        "Dev: your permission is needed",
      ],
      ["question", "Dev ждёт вашего ответа", "Dev: waiting for your answer"],
      [
        "hooks_question",
        "Dev: Codex спрашивает о хуках adehq",
        "Dev: Codex asks about adehq's hooks",
      ],
      ["limit", "Dev: лимит исчерпан", "Dev: limit reached"],
      [
        "start_unconfirmed",
        "Dev: запуск не подтверждён",
        "Dev: start not confirmed",
      ],
      [
        "resumed_idle",
        "Dev: сессия возобновлена, напишите агенту",
        "Dev: session resumed, write to the agent",
      ],
      [
        "limit_reset",
        "Dev: лимит сброшен, напишите агенту",
        "Dev: limit reset, write to the agent",
      ],
      [
        "try_failed",
        "Dev: попытка не удалась, запустите агента",
        "Dev: the try failed, start the agent",
      ],
    ] as const) {
      expect(
        waitTitle(tab, {
          id: "wait",
          since: "2026-12-27T06:00:00.000Z",
          reason,
        }),
      ).toBe(told(ru, en));
    }
  });
});

test("a key has its own sentences", () => {
  inEach((told) => {
    for (const kind of ["key", "key_command"] as const) {
      const paid = waits("limit_reset", { kind, path });
      expect(payerUnknown(paid)).toBeUndefined();
      expect(waitTitle(tab, paid)).toBe(strings.waiting.limitReset(tab.title));
      expect(waitWord({ ...tab, waits: paid })).toBe("limit_reset");
      const room: Common_Waits = { ...paid, by_room: true };
      expect(waitTitle(tab, room)).toBe(strings.waiting.limitRoom(tab.title));
      expect(waitWord({ ...tab, waits: room })).toBe("limit_room");
      expect(restartObstacle(paid, "claude_code")).toBe(
        restartObstacle({ ...paid, obstacle: "metered" }, "claude_code"),
      );
      const letter = waits("unread", { kind, path });
      const title = told("Dev: есть письмо", "Dev: there is a letter");
      const why = told(
        "Работу здесь оплачивает ключ, поэтому агент прочитает письмо, когда вы ему напишете или запустите его.",
        "A key pays for the work here, so the agent will read the letter when you write to it or start it.",
      );
      expect(waitTitle(tab, letter)).toBe(title);
      expect(waitReason(letter)).toBe(why);
      expect(waitSentence(tab, letter)).toBe(`${title}. ${why}`);
    }
  });
});

test("the card says the first half alone, for the person is about to press", () => {
  inEach((told) => {
    for (const [named, first] of hidden)
      expect(approvalWhy(card(["payer_unknown"], named))).toBe(
        `${told(...first)}.`,
      );
  });
});

test("the card says it in short where nothing can be named", () => {
  inEach((told) => {
    const short = told(
      "Не удалось подтвердить, что работа спишется с подписки.",
      "Could not confirm that this work is paid by the subscription.",
    );
    for (const named of [undefined, { kind: "way" } as const])
      expect(approvalWhy(card(["payer_unknown"], named))).toBe(short);
  });
});

test("an Antigravity approval names the Google Cloud billing risk", () => {
  inEach((told) => {
    const approval = card(["payer_unknown"], {
      kind: "way",
      path: "~/.gemini/config/config.json",
    });
    approval.subject.terms.client = "antigravity";
    expect(approvalWhy(approval)).toBe(
      told(
        "Включён вход через Google Cloud: работа может списываться там, а не с подписки.",
        "Google Cloud sign-in is on: the work may be billed there and not to the plan.",
      ),
    );
  });
});

test("an ordinary unread row has no reason of its own", () => {
  inEach(() => {
    const { paid_elsewhere: _, ...plain } = waits("unread", { kind: "key" });
    expect(waitReason(plain)).toBeUndefined();
    expect(waitSentence(tab, plain)).toBe(waitTitle(tab, plain));
  });
});
