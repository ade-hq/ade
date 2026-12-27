import { flush } from "solid-js";
import { expect, it } from "vitest";
import type { Common_Terminal } from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { returnDelayText } from "./moves";

type Delay = NonNullable<Common_Terminal["account_return_delay"]>;
type Reason = Delay["reason"];
type Skip = Extract<Reason, { kind: "blocked" }>["reason"];

it("uses one localized sentence and names the original account in account-specific reasons", () => {
  const blocked = {
    home: true,
    signed_out: true,
    left_on_limit: true,
    reading_full: true,
    reading_unknown: true,
    metered: true,
    billing_route_unknown: true,
    codex_trust_pending: true,
    account_held: true,
    slowed: true,
    model_overloaded: true,
    unavailable: true,
  } satisfies Record<Skip, true>;
  const simple = {
    no_reading: true,
    working: true,
    unfinished_task: true,
    unsent: true,
    retry: true,
  } satisfies Record<Exclude<Reason["kind"], "blocked">, true>;
  const reasons: Reason[] = [
    ...Object.keys(simple).map((kind) => ({
      kind: kind as keyof typeof simple,
    })),
    ...Object.keys(blocked).map((reason) => ({
      kind: "blocked" as const,
      reason: reason as keyof typeof blocked,
    })),
  ];
  const originalAccount = "Original";
  const accountLabel = (id: string) =>
    id === "01a254bc-f780-7004-8004-5eed00000010" ? originalAccount : "Spare";
  const delay = (reason: Reason): Delay => ({
    account_id: "01a254bc-f780-7004-8004-5eed00000010",
    show_at: "2026-12-27T10:30:00Z",
    reason,
  });
  const now = Date.parse("2026-12-27T10:31:00Z");
  const previous = language();
  try {
    for (const [locale, name, prefix, agentReasons] of [
      [
        "en",
        "“Original”",
        "Still on the spare account: ",
        {
          working: "the agent is still working",
          unfinished_task: "the agent has an unfinished task",
          unsent: "there is unsent text in the input",
        },
      ],
      [
        "ru",
        "«Original»",
        "Агент пока на запасном аккаунте: ",
        {
          working: "агент ещё работает",
          unfinished_task: "у агента есть незаконченная задача",
          unsent: "в поле ввода есть неотправленный текст",
        },
      ],
    ] as const) {
      setLanguage(locale);
      flush();
      for (const reason of reasons) {
        const line = returnDelayText(delay(reason), accountLabel, now);
        const description = `${locale}: ${JSON.stringify(reason)}`;
        if (reason.kind === "blocked" && reason.reason === "unavailable") {
          expect(line, description).toBeUndefined();
          continue;
        }
        expect(line?.startsWith(prefix), description).toBe(true);
        if (
          reason.kind === "working" ||
          reason.kind === "unfinished_task" ||
          reason.kind === "unsent"
        ) {
          expect(line, description).toBe(
            `${prefix}${agentReasons[reason.kind]}.`,
          );
        } else {
          expect(line, description).toContain(name);
        }
        expect(line, description).not.toContain("Spare");
        expect(line, description).toMatch(/^[^.!?]+\.$/u);
      }

      const kind = "blocked";
      const until = "2026-12-27T10:32:00Z";
      for (const reason of ["reading_full", "account_held"] as const) {
        const plain = returnDelayText(
          delay({ kind, reason }),
          accountLabel,
          now,
        );
        const timed = delay({ kind, reason, until });
        expect(returnDelayText(timed, accountLabel, now)).not.toBe(plain);
        expect(returnDelayText(timed, accountLabel, Date.parse(until))).toBe(
          plain,
        );
      }
    }
    expect(returnDelayText(delay({ kind: "retry" }), accountLabel, now)).toBe(
      "Агент пока на запасном аккаунте: adehq ещё раз проверит, можно ли вернуться на «Original».",
    );
  } finally {
    setLanguage(previous);
    flush();
  }
});
