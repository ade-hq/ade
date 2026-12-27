// An account that keeps the rest of its limit (ADE-609; docs/contracts/accounts.md 5.3). The words
// say why the agent stands, for which account it waits, and when adehq tries again. A limit named
// after a stop at a bound of the plan sends the person to the wrong place, and a time without a
// try behind it leaves the agent standing.
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { catalogs, strings } from "../strings";
import { waitWord } from "../data/projects-source";
import type { Common_Terminal } from "../ipc/wire.generated";
import {
  blockedByReserve,
  moveBlockedText,
  moveNoticeText,
  moveSkipText,
  noticeSkips,
  standingSkips,
} from "./moves";

const local = (day: number, hour: number, minute: number) =>
  new Date(2026, 11, day, hour, minute).toISOString();
const early = local(24, 4, 30);
const late = local(24, 6, 0);
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"], now: new Date(local(24, 1, 0)) });
});
afterEach(() => {
  vi.useRealTimers();
});

const { ru, en } = catalogs;
const role = strings.terminal.role;
const stop = strings.team.stop;

type Skip = [account: string, reason: string, until?: string];

/** A stopped agent. `gate`: the check of the plan that stopped it, `null` after its account left. */
const waiting = (gate: string | null, ...skips: Skip[]) =>
  ({
    title: "Worker",
    state: "exited",
    agent: gate ? { gate_stop: { gate } } : {},
    waits: { id: "block", reason: "move_blocked", since: early },
    account_move_blocked: {
      evidence: { signal: "slowed", detail: "", reading: null },
      skipped: skips.map(([account_id, reason, until]) => ({
        account_id,
        reason,
        ...(until ? { until } : {}),
      })),
    },
  }) as unknown as Common_Terminal;

const label = (account: string) => `Account ${account}`;
const notice = (tab: Common_Terminal) => moveNoticeText(tab, label, Date.now());

/** The bound has reset, so its own line has left the tab. */
function withoutItsLine(tab: Common_Terminal) {
  tab.agent!.gate_stop!.resets_at = local(24, 0, 30);
  return tab;
}
const bounds: [gate: string, reason: string][] = [
  ["ceiling", stop.ceiling],
  ["project_share", stop.share],
  ["five_hour_share", stop.share],
  ["overflow_maximum", stop.overflow],
];

describe("an agent that waits for the end of a reserve", () => {
  test("after a limit its tab names the limit, the account and the time", () => {
    const tab = waiting("vendor_limit", ["b", "slowed", early]);
    expect(notice(tab)).toBe(role.moveKeepsReserve("Account b", early));
    expect(blockedByReserve(tab)).toBe(early);
    expect(standingSkips(tab)).toHaveLength(1);
    expect(moveSkipText("slowed", early)).toBe(role.moveSkippedSlowed(early));
  });

  test("after a bound of the plan its tab adds the account to the line that stands there", () => {
    for (const [gate] of bounds)
      expect(notice(waiting(gate, ["b", "slowed", early]))).toBe(
        role.moveKeepsReserve("Account b", early),
      );
  });

  test("after a bound of the plan its tab has the reason where that line has gone", () => {
    for (const [gate, reason] of bounds) {
      const tab = (...skip: Skip) => withoutItsLine(waiting(gate, skip));
      expect(notice(tab("b", "slowed", early))).toBe(
        `${role.sentence(reason)} ${role.moveKeepsReserve("Account b", early)}`,
      );
      expect(notice(tab("b", "reading_unknown", late))).toBe(
        role.moveTriesAgain("Worker", late, reason),
      );
      expect(notice(tab("b", "slowed"))).toBe(
        role.moveBlocked("Worker", reason),
      );
    }
  });

  test("after its account left the plan its tab says that first", () => {
    expect(notice(waiting(null, ["b", "slowed", early]))).toBe(
      `${role.sentence(stop.accountRemoved)} ${role.moveKeepsReserve("Account b", early)}`,
    );
  });

  test("a client that cannot read limits does not say the account was removed", () => {
    const tab = waiting(null, ["b", "reading_unknown"]);
    tab.account_move_blocked!.skipped[0]!.client_version = "too_old";
    expect(notice(tab)).toBe(role.moveBlocked("Worker"));
    expect(waitWord(tab)).toBe("move_blocked");
  });

  test("after a limit its row outside the tab says so and when the next try comes", () => {
    const tab = waiting("vendor_limit", ["b", "slowed", early]);
    expect(moveBlockedText(tab)).toBe(role.moveTriesAgain("Worker", early));
    expect(waitWord(tab)).toBe("move_blocked");
  });

  test("after a bound of the plan its row has the board's reason in place of the limit", () => {
    for (const [gate, reason] of [
      ...bounds,
      [null, stop.accountRemoved] as const,
    ]) {
      const tab = waiting(gate, ["b", "slowed", early]);
      expect(moveBlockedText(tab)).toBe(
        role.moveTriesAgain("Worker", early, reason),
      );
      expect(waitWord(tab)).toBe("plan_stop");
    }
  });

  test("of several accounts names the one that is free first", () => {
    const skips: Skip[] = [
      ["b", "slowed", late],
      ["c", "slowed", early],
      ["d", "reading_full"],
    ];
    for (const order of [skips, [...skips].reverse()])
      expect(notice(waiting("ceiling", ...order))).toBe(
        role.moveKeepsReserve("Account c", early),
      );
  });

  test("beside a hold or an overload has the words of what ends first", () => {
    for (const [reason, said] of [
      ["account_held", role.moveHeld],
      ["model_overloaded", role.moveOverloaded],
    ] as const) {
      const other = waiting(
        "vendor_limit",
        ["b", "slowed", late],
        ["c", reason, early],
      );
      expect(notice(other)).toBe(said("Worker", early));
      expect(moveBlockedText(other)).toBe(said("Worker", early));
      expect(blockedByReserve(other)).toBeUndefined();
      const reserve = waiting(
        "vendor_limit",
        ["b", "slowed", early],
        ["c", reason, late],
      );
      expect(moveBlockedText(reserve)).toBe(
        role.moveTriesAgain("Worker", early),
      );
      expect(blockedByReserve(reserve)).toBe(early);
    }
  });

  test("while that account is unread says only when the next try comes", () => {
    const limit = waiting("vendor_limit", ["b", "reading_unknown", late]);
    expect(notice(limit)).toBe(
      role.sentence(stop.noAccountGoesOn(strings.team.at(late))),
    );
    const bound = waiting("ceiling", ["b", "reading_unknown", late]);
    expect(notice(bound)).toBe(
      role.sentence(stop.noAccountGoesOn(strings.team.at(late))),
    );
    expect(moveBlockedText(bound)).toBe(
      role.moveTriesAgain("Worker", late, stop.ceiling),
    );
    expect(blockedByReserve(bound)).toBe(late);
    expect(moveSkipText("reading_unknown", late)).toBe(
      role.moveSkipped.reading_unknown,
    );
  });

  test("without a time promises nothing, and names no limit after a bound", () => {
    const limit = waiting("vendor_limit", ["b", "slowed"]);
    expect(notice(limit)).toBe(role.moveNowhere);
    expect(moveBlockedText(limit)).toBe(role.moveBlocked("Worker"));
    expect(blockedByReserve(limit)).toBeUndefined();
    expect(standingSkips(limit)).toHaveLength(1);
    const bound = waiting("ceiling", ["b", "slowed"]);
    expect(notice(bound)).toBe(role.moveNowhere);
    expect(moveBlockedText(bound)).toBe(
      role.moveBlocked("Worker", stop.ceiling),
    );
  });
});

describe("the tab of an agent that waits says each thing once (ADE-549)", () => {
  test("the limit has its reason in the sentence only where no line above has it", () => {
    const over = withoutItsLine(
      waiting("vendor_limit", ["b", "slowed", early]),
    );
    const own = waiting(null, ["b", "slowed", early]);
    own.account_move_blocked!.evidence!.signal = "claude_usage_limit_line";
    const named = role.moveKeepsReserve("Account b", early);
    for (const tab of [over, own]) {
      expect(notice(tab)).toBe(`${role.sentence()} ${named}`);
      expect(moveNoticeText(tab, label, Date.now(), true)).toBe(named);
    }
    // A line about the limit does not say that a person took the account away.
    const removed = waiting(null, ["b", "slowed", early]);
    expect(moveNoticeText(removed, label, Date.now(), true)).toBe(
      `${role.sentence(stop.accountRemoved)} ${named}`,
    );
  });

  test("a bound that the line above already names is not said again (ADE-1075)", () => {
    const named = role.moveKeepsReserve("Account b", early);
    for (const [gate, reason] of bounds) {
      const tab = withoutItsLine(waiting(gate, ["b", "slowed", early]));
      expect(notice(tab)).toBe(`${role.sentence(reason)} ${named}`);
      expect(moveNoticeText(tab, label, Date.now(), false, true)).toBe(named);
    }
  });

  test("the list leaves out only the account that the sentence names", () => {
    const ids = (...skips: Skip[]) =>
      noticeSkips(waiting("ceiling", ...skips)).map(
        ({ account_id }) => account_id,
      );
    expect(
      ids(["b", "slowed", late], ["c", "slowed", early], ["d", "signed_out"]),
    ).toEqual(["b", "d"]);
    expect(ids(["b", "slowed"])).toEqual(["b"]);
    expect(ids(["b", "reading_unknown", late])).toEqual(["b"]);
    expect(ids(["b", "account_held", early], ["c", "slowed", late])).toEqual([
      "b",
      "c",
    ]);
  });
});

// The words were agreed one by one, so each stands here whole.
test("the lines are the contract's own", () => {
  const [inRu, inEn] = [ru.terminal.role, en.terminal.role];
  expect(`${inRu.sentence()} ${inRu.moveKeepsReserve("B", early)}`).toBe(
    "Лимит исчерпан. Аккаунт «B» бережёт запас, adehq попробует перенести на него агента после 04:30.",
  );
  expect(`${inEn.sentence()} ${inEn.moveKeepsReserve("B", early)}`).toBe(
    "Limit reached. Account “B” is keeping its reserve; adehq will try to move the agent there after 04:30.",
  );
  expect(inRu.moveTriesAgain("R", early)).toBe(
    "R: лимит исчерпан, adehq попробует снова после 04:30",
  );
  expect(inEn.moveTriesAgain("R", early)).toBe(
    "R: limit reached, adehq will try again after 04:30",
  );
  expect(inRu.moveTriesAgain("R", early, ru.team.stop.ceiling)).toBe(
    "R: достигнут потолок подписки, adehq попробует снова после 04:30",
  );
  expect(inEn.moveTriesAgain("R", early, en.team.stop.ceiling)).toBe(
    "R: subscription ceiling reached, adehq will try again after 04:30",
  );
  expect(inRu.sentence(ru.team.stop.accountRemoved)).toBe(
    "Аккаунт убран из проекта.",
  );
  expect(inEn.sentence(en.team.stop.accountRemoved)).toBe(
    "Its account was removed from the project.",
  );
  expect(inRu.sentence(ru.team.stop.noAccountGoesOn("04:30"))).toBe(
    "Нет свободного аккаунта, adehq попробует снова после 04:30.",
  );
  expect(inEn.sentence(en.team.stop.noAccountGoesOn("04:30"))).toBe(
    "No free account, adehq will try again after 04:30.",
  );
  for (const words of [inRu, inEn])
    expect(words.moveBlocked("R", "S")).toBe(`R: S. ${words.moveNowhere}`);
  expect(ru.shell.card.waits.plan_stop).toBe("агент остановлен");
  expect(en.shell.card.waits.plan_stop).toBe("agent stopped");
});

test("on another day the time has its day", () => {
  const next = local(25, 4, 30);
  const [inRu, inEn] = [ru.terminal.role, en.terminal.role];
  expect(inRu.moveKeepsReserve("B", next)).toMatch(/после 25 дек\., 04:30\.$/);
  expect(inEn.moveKeepsReserve("B", next)).toMatch(/after Dec 25, 04:30\.$/);
  expect(inRu.moveTriesAgain("R", next)).toMatch(/после 25 дек\., 04:30$/);
  expect(inEn.moveTriesAgain("R", next)).toMatch(/after Dec 25, 04:30$/);
});

describe("an agent whose account stayed unread for an hour after its reserve", () => {
  /** The core has looked at `b` since the end of its reserve. */
  const unread = (gate: string | null, until?: string, ...others: Skip[]) => {
    const tab = waiting(gate, ["b", "reading_unknown", until], ...others);
    tab.account_move_blocked!.skipped[0]!.unread_since = local(24, 0, 0);
    return tab;
  };
  const start = role.moveLimitsUnknown(label("b"));

  test("its tab says that adehq does not go on, and names the account once", () => {
    const limit = unread("vendor_limit");
    expect(notice(limit)).toBe(start);
    expect(noticeSkips(limit)).toEqual([]);
    expect(notice(unread("ceiling"))).toBe(start);
    // The line above has gone, so the reason stands here.
    expect(notice(withoutItsLine(unread("ceiling")))).toBe(
      `${role.sentence(stop.ceiling)} ${start}`,
    );
    const beside = unread("vendor_limit", undefined, ["c", "signed_out"]);
    expect(notice(beside)).toBe(start);
    expect(noticeSkips(beside).map((skip) => skip.account_id)).toEqual(["c"]);
    // A row outside the tab keeps its words.
    expect(moveBlockedText(limit)).toBe(role.moveBlocked("Worker"));
  });

  test("its tab names the next try while there is one, also for another account", () => {
    const next = role.sentence(stop.noAccountGoesOn(strings.team.at(late)));
    const looks = unread("vendor_limit", late);
    expect(notice(looks)).toBe(next);
    expect(noticeSkips(looks)).toHaveLength(1);
    const other = unread("vendor_limit", undefined, ["c", "slowed", late]);
    expect(notice(other)).toBe(role.moveKeepsReserve(label("c"), late));
    expect(noticeSkips(other).map((skip) => skip.account_id)).toEqual(["b"]);
  });

  test("beside a silent client its tab has that one's words", () => {
    const both = unread("vendor_limit", undefined, ["c", "reading_unknown"]);
    both.account_move_blocked!.skipped[1]!.unanswered = {
      client: "claude_code",
      since: early,
    };
    expect(notice(both)).toBe(
      role.moveUnanswered(strings.accounts.clients.claude_code),
    );
    expect(noticeSkips(both).map((skip) => skip.account_id)).toEqual(["b"]);
  });

  test("while the agent runs its tab only stops naming a time", () => {
    const runs = { ...unread(null), state: "running" } as Common_Terminal;
    expect(notice(runs)).not.toContain(start);
    expect(noticeSkips(runs)).toHaveLength(1);
  });

  test("the words are the ones that were agreed", () => {
    expect(ru.terminal.role.moveLimitsUnknown("B")).toBe(
      "adehq не продолжит сам: лимиты аккаунта «B» неизвестны. Запустите агента сами.",
    );
    expect(en.terminal.role.moveLimitsUnknown("B")).toBe(
      "adehq will not go on by itself: the limits of “B” are unknown. Start the agent yourself.",
    );
  });
});
