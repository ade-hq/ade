// ADE-750: what stands in place of a stopped agent's state (recovery.md). «adehq запустит агента
// снова» may stand only where the core tries again by itself: anywhere else the person waits for a
// start that never comes.
import { createEffect, createRoot, flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import type {
  Common_RoleRecovery,
  Common_Terminal,
} from "../ipc/wire.generated";
import { catalogs, strings } from "../strings";
import {
  comesBack,
  comesBackLabel,
  comesBackNote,
  comesBackShort,
  freshRecoveryNote,
  nameAccounts,
  recoveryWaitsFor,
} from "./comes-back";
import { rosterTone } from "./CoreRoster";
import { recoveryStatus } from "./RoleRecovery";
import { roleStateLabel } from "./RoleTabHeader";

const now = new Date(2026, 11, 24, 12, 0);
const at = (minutes: number) =>
  new Date(now.getTime() + minutes * 60_000).toISOString();
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date", "setTimeout", "clearTimeout"], now });
});
afterEach(() => {
  vi.useRealTimers();
});

const words = strings.control.recovery;
const { comesBack: text } = words;
const plain = strings.terminal.role;
const pressStart = text.press(plain.start);

/** The agent stopped ten minutes ago. */
const stopped = {
  state: "exited",
  agent: { state: "ended", state_since: at(-10), notes: [], session: {} },
} as unknown as Common_Terminal;
const running = (state: string) =>
  ({
    ...stopped,
    state: "running",
    agent: { ...stopped.agent, state },
  }) as Common_Terminal;

const recovery = (own: Partial<Common_RoleRecovery>): Common_RoleRecovery => ({
  on_reboot: true,
  on_reset: true,
  on_crash: true,
  pm_role_id: null,
  authority: "ade",
  revision: 1,
  duty_role_id: null,
  state: "idle",
  cause: null,
  attempts: 0,
  waiting: null,
  next_check_at: null,
  deadline_at: null,
  last: null,
  ...own,
});
const waits = (waiting: string | null, next: string | null = at(5)) =>
  recovery({ state: "waiting", waiting, next_check_at: next });
const ended = (
  outcome: "recovered" | "failed" | "cancelled",
  reason: string | null,
  when = at(-1),
) => recovery({ last: { outcome, cause: "crash", reason, at: when } });

const shown = (own: Common_RoleRecovery, terminal = stopped) => {
  const back = comesBack(terminal, own);
  return {
    state: roleStateLabel(terminal, own),
    tone: rosterTone(terminal, own),
    note: back && comesBackNote(back),
  };
};

/** Every sentence that promises a start by adehq itself. */
const promises = [text.next(at(5)), text.later];

test("silence about extra charges names the program without promising a timed start", () => {
  const pending = waits("extra_charges_unanswered");
  const back = comesBack(stopped, pending)!;
  expect(comesBackLabel(back)).toBe(words.states.waiting);
  expect(comesBackNote(back, "claude_code")).toBe(
    text.waitingForCharges("Claude Code"),
  );
  expect(recoveryStatus(pending, "codex")).toBe(
    text.waitingForCharges("Codex"),
  );
});

test("when the program cannot be asked the tab says what the person can do", () => {
  const reason = ended("failed", "extra_charges_unchecked");
  expect(shown(reason).note).toBe(text.chargesUnchecked);
});

describe("the core tries again by itself", () => {
  test.each([
    "limit",
    "reading",
    "gate",
    "repository",
    "busy",
    "settling",
    "sign_in_check",
    "account_held",
    "model_overloaded",
  ])("a wait on %s names the next try and the reason", (reason) => {
    expect(shown(waits(reason))).toEqual({
      state: text.next(at(5)),
      tone: "warn",
      note: words.waitingFor(words.waiting[reason]!),
    });
  });

  test.each([null, at(-1)])("without a time to come (%s)", (next) => {
    expect(shown(waits("limit", next))).toEqual({
      state: text.later,
      tone: "warn",
      note: words.waitingFor(words.waiting.limit!),
    });
  });

  // The core says nothing about an agent until its own try has ended.
  test("a time that has come goes by itself", () => {
    const seen: string[] = [];
    const dispose = createRoot((end) => {
      createEffect(
        () => shown(waits("limit", at(7))).state,
        (state) => {
          seen.push(state);
        },
      );
      return end;
    });
    flush();
    vi.advanceTimersByTime(7 * 60_000 - 1);
    flush();
    expect(seen).toEqual([text.next(at(7))]);
    vi.advanceTimersByTime(1);
    flush();
    expect(seen).toEqual([text.next(at(7)), text.later]);
    dispose();
  });

  test("a time too far for one timer does not come at once", () => {
    shown(waits("limit", at(40 * 24 * 60)));
    vi.advanceTimersByTime(1_000);
    expect(vi.getTimerCount()).toBe(1);
  });

  test("a reason without words is left out", () => {
    expect(shown(waits("plan_changed"))).toEqual({
      state: text.next(at(5)),
      tone: "warn",
      note: undefined,
    });
  });

  test("a failed try waits for the next one", () => {
    expect(shown(waits(null)).state).toBe(text.next(at(5)));
  });

  test.each(["starting", "verifying"] as const)("%s", (state) => {
    const starts = { state: text.starting, tone: "warn", note: undefined };
    expect(shown(recovery({ state }))).toEqual(starts);
    expect(shown(recovery({ state }), running("starting"))).toEqual(starts);
  });

  test("just stopped, before the first look", () => {
    expect(shown(waits(null, at(0))).state).toBe(text.starting);
  });
});

describe("a timed reset on another account", () => {
  const next = at(43);
  const reset = at(27);
  const onSpare = (when = reset) => ({
    ...waits("limit", next),
    waiting_reset_account_id: "spare",
    waiting_reset_at: when,
  });
  beforeEach(() =>
    nameAccounts((id) => (id === "spare" ? "Spare" : undefined)),
  );
  afterEach(() => nameAccounts(() => undefined));

  test("the tab and roster name the spare's reset, while the projects rail stays short", () => {
    const recovery = onSpare();
    const back = comesBack(stopped, recovery)!;
    expect(shown(recovery).state).toBe(text.nextOn("Spare", reset));
    expect(comesBackLabel(back)).toBe(text.nextOn("Spare", reset));
    expect(comesBackShort(back)).toBe(text.short);
  });

  test("a wait on the agent's own account uses the existing line", () => {
    const own = { ...waits("limit", next), cause: "reset" as const };
    expect(shown(own).state).toBe(text.next(next));
  });

  test("when the reset passes the visible line falls back until there is a new reset", () => {
    const expiring = at(28);
    const seen: string[] = [];
    const dispose = createRoot((end) => {
      createEffect(
        () => shown(onSpare(expiring)).state,
        (state) => {
          seen.push(state);
        },
      );
      return end;
    });
    flush();
    vi.advanceTimersByTime(28 * 60_000);
    flush();
    expect(seen).toEqual([text.nextOn("Spare", expiring), text.next(next)]);
    dispose();
    expect(shown(onSpare(at(87))).state).toBe(text.nextOn("Spare", at(87)));
  });

  test("tomorrow's reset includes the day in both languages", () => {
    const tomorrow = at(24 * 60 + 27);
    expect(shown(onSpare(tomorrow)).state).toBe(text.nextOn("Spare", tomorrow));
    expect(
      catalogs.en.control.recovery.comesBack.nextOn("Spare", tomorrow),
    ).toBe(
      `adehq will start the agent again, next attempt on “Spare”: ${catalogs.en.usage.moment(tomorrow)}`,
    );
    expect(
      catalogs.ru.control.recovery.comesBack.nextOn("Резерв", tomorrow),
    ).toBe(
      `adehq запустит агента снова, следующая попытка на «Резерв»: ${catalogs.ru.usage.moment(tomorrow)}`,
    );
    for (const language of ["en", "ru"] as const) {
      expect(catalogs[language].usage.moment(tomorrow)).not.toBe(
        catalogs[language].usage.moment(reset),
      );
    }
  });

  test("an older core without either field keeps its ordinary untimed line", () => {
    expect(shown(waits("limit", null)).state).toBe(text.later);
  });
});

test("a copy needs permission and never promises an automatic return", () => {
  nameAccounts((id) => (id === "second" ? "Work" : undefined));
  try {
    for (const id of ["second", "missing"]) {
      const own = { ...waits("claude_copy_approval"), waiting_account_id: id };
      const back = comesBack(stopped, own)!;
      const name = id === "second" ? "Work" : undefined;
      expect(back.kind).toBe("held");
      expect(comesBackLabel(back)).toBe(words.waitingCopyApproval(name));
      expect(recoveryStatus(own)).toBe(words.waitingCopyApproval(name));
      expect(comesBackNote(back)).toBe(strings.overview.limits.projectAccounts);
      expect(comesBackShort(back)).toBeUndefined();
    }
    const ru = catalogs.ru.control.recovery.waitingCopyApproval;
    const en = catalogs.en.control.recovery.waitingCopyApproval;
    expect(ru("Work")).toBe(
      "Ждёт вашего разрешения перенести разговор на «Work»",
    );
    expect(ru()).toBe(
      "Ждёт вашего разрешения перенести разговор на другой аккаунт",
    );
    expect(en("Work")).toBe(
      "Waiting for your permission to copy the conversation to Work",
    );
    expect(en()).toBe(
      "Waiting for your permission to copy the conversation to another account",
    );
  } finally {
    nameAccounts(() => undefined);
  }
});

describe("a wait for a sign-in", () => {
  const signIn = (account?: string) => ({
    ...waits("sign_in", null),
    ...(account ? { waiting_account_id: account } : {}),
  });
  afterEach(() => nameAccounts(() => undefined));

  test("names the account and no time", () => {
    nameAccounts((id) => (id === "first" ? "Work" : undefined));
    expect(shown(signIn("first"))).toEqual({
      state: words.waitingFor(words.waitingSignIn("Work")),
      tone: "warn",
      note: text.signInTo("Work"),
    });
    expect(recoveryStatus(signIn("first"))).toBe(
      words.waitingFor(words.waitingSignIn("Work")),
    );
  });

  test.each(["removed", undefined])(
    "goes without a name for an account that is not in the list (%s)",
    (account) => {
      expect(shown(signIn(account))).toEqual({
        state: words.waitingFor(words.waiting.sign_in!),
        tone: "warn",
        note: text.act.sign_in,
      });
    },
  );
});

// ADE-835: after the one try by time the recovery goes on waiting, and only the person starts.
describe("the one try by time failed", () => {
  const failed = waits("try_failed", null);

  test("the state is that, bare, with no line under it", () => {
    expect(shown(failed)).toEqual({
      state: words.tryFailed,
      tone: "warn",
      note: undefined,
    });
    expect(promises).not.toContain(words.tryFailed);
  });

  test.each(["try_failed", "sign_in"])(
    "every reader says the same of %s",
    (reason) => {
      const own = waits(reason, null);
      const said = recoveryWaitsFor(own);
      expect(said).toBeTruthy();
      expect([shown(own).state, recoveryStatus(own)]).toEqual([said, said]);
      expect(comesBackShort(comesBack(stopped, own)!)).toBeUndefined();
    },
  );

  test("«Восстановление» never shows a reason that has no words", () => {
    const unknown = "not_a_known_reason";
    expect(recoveryStatus(waits(unknown, null))).toBe(words.states.waiting);
    expect(recoveryStatus(ended("failed", unknown))).not.toContain(unknown);
  });
});

describe("nothing goes on without the person", () => {
  test.each(["project_paused", "invalid_pick_policy", "session_open"])(
    "a wait on %s says the reason and what to do",
    (reason) => {
      for (const next of [at(5), null]) {
        const { state, tone, note } = shown(waits(reason, next));
        expect(state).toBe(words.waitingFor(words.waiting[reason]!));
        expect(tone).toBe("warn");
        expect(note).toBe(text.act[reason]);
        expect(note).toBeTruthy();
      }
    },
  );

  test("no sign-in", () => {
    const { state, tone, note } = shown(ended("failed", "sign_in"));
    expect(state).toBe(text.failed);
    expect(tone).toBe("danger");
    expect(note).toBe(
      [text.because(words.reasons.sign_in!), text.act.sign_in, pressStart].join(
        " ",
      ),
    );
  });

  test("given up", () => {
    expect(shown(ended("failed", "attempts"))).toEqual({
      state: text.failed,
      tone: "danger",
      note: `${text.because(words.reasons.attempts!)} ${pressStart}`,
    });
    expect(shown(ended("failed", "not_a_known_reason")).note).toBe(pressStart);
  });

  test("the recovery was switched off", () => {
    expect(shown(ended("cancelled", "policy_off"))).toEqual({
      state: plain.state.ended,
      tone: rosterTone(stopped),
      note: `${text.because(words.reasons.policy_off!)} ${pressStart}`,
    });
  });

  test("a duty role asks, not adehq", () => {
    const own = { ...waits("duty"), authority: "duty" as const };
    expect(shown(own).state).toBe(words.waitingFor(words.waiting.duty!));
  });

  test("none of them promises a start", () => {
    const own = [
      waits("project_paused", null),
      waits("session_open"),
      { ...waits("limit"), authority: "duty" as const },
      ended("failed", "sign_in"),
      ended("cancelled", "policy_off"),
      recovery({}),
    ];
    for (const each of own) expect(promises).not.toContain(shown(each).state);
  });
});

describe("the plain state stays", () => {
  const bare = {
    state: plain.state.ended,
    tone: rosterTone(stopped),
    note: undefined,
  };

  test("a failure older than the last start or stop never shows", () => {
    expect(shown(ended("failed", "attempts", at(-11)))).toEqual(bare);
    expect(shown(ended("cancelled", "policy_off", at(-11)))).toEqual(bare);
  });

  test("the person stopped the agent, or it came back before", () => {
    expect(shown(ended("cancelled", "stopped"))).toEqual(bare);
    expect(shown(ended("recovered", null))).toEqual(bare);
  });

  test("a launcher outside adehq has the session", () => {
    const own = ended("failed", "attempts");
    expect(shown({ ...own, authority: "outside" })).toEqual(bare);
  });

  test("the agent runs", () => {
    const works = running("running");
    for (const own of [
      waits("limit"),
      ended("failed", "attempts"),
      recovery({ state: "watching" }),
      recovery({ state: "verifying" }),
    ])
      expect(roleStateLabel(works, own)).toBe(plain.state.running);
  });
});

describe("the list of projects (ADE-763)", () => {
  const short = (own: Common_RoleRecovery) => {
    const back = comesBack(stopped, own);
    return back && comesBackShort(back);
  };

  test("says that adehq starts the agent again", () => {
    expect(short(waits("limit"))).toBe(text.short);
    expect(short(waits("limit", null))).toBe(text.short);
  });

  test("says that it is starting it", () => {
    expect(short(recovery({ state: "starting" }))).toBe(
      strings.shell.card.agentState.starting,
    );
  });

  test("keeps the plain state where nothing goes on without the person", () => {
    for (const own of [
      waits("project_paused"),
      ended("failed", "sign_in"),
      ended("cancelled", "policy_off"),
      recovery({}),
    ])
      expect(short(own)).toBeUndefined();
  });
});

test.each(["ru", "en"] as const)(
  "every action has its words, %s",
  (language) => {
    const own = catalogs[language].control.recovery;
    for (const reason of Object.keys(own.comesBack.act))
      expect(own.reasons[reason], reason).toBeTruthy();
    expect(comesBackLabel({ kind: "off", reason: "policy_off" })).toBe(
      undefined,
    );
  },
);

test("a missing agent program tells the person to install it before starting", async () => {
  const { language, setLanguage } = await import("../strings");
  const previous = language();
  const back = comesBack(stopped, ended("failed", "client_not_installed"))!;
  try {
    setLanguage("en");
    flush();
    expect(comesBackNote(back, "claude_code")).toBe(
      "Claude Code was not found on the computer. Install it, then press Start.",
    );
    expect(comesBackNote(back)).toBe(
      "The agent program was not found on the computer. Install it, then press Start.",
    );
    setLanguage("ru");
    flush();
    expect(comesBackNote(back, "claude_code")).toBe(
      "Claude Code не найден на компьютере. Установите его и нажмите «Запустить».",
    );
    expect(comesBackNote(back)).toBe(
      "Программа агента не найдена на компьютере. Установите её и нажмите «Запустить».",
    );
  } finally {
    setLanguage(previous);
    flush();
  }
});

test("recovery settings name the wait for Antigravity subscription proof", () => {
  const own = waits("antigravity_subscription_unverified");
  const expected = words.waiting.antigravity_subscription_unverified!;
  expect(recoveryWaitsFor(own)).toBe(words.waitingFor(expected));
  expect(expected).toContain("Antigravity");
});

test("fresh recovery explains the verified handover in the tab and settings", async () => {
  const { language, setLanguage } = await import("../strings");
  const previous = language();
  const old = ended("recovered", null);
  const last = old.last!;
  const words = (switched_to: "codex" | null, expected: string) => {
    const replacement = {
      ...last,
      replacement_generation: 2,
      fresh_session: { switched_to },
    };
    expect(freshRecoveryNote(replacement)).toBe(expected);
    expect(recoveryStatus({ ...old, last: replacement })).toBe(expected);
  };
  try {
    setLanguage("en");
    flush();
    expect(freshRecoveryNote(last)).toBeUndefined();
    expect(recoveryStatus(old)).toBe(
      strings.control.recovery.last(
        strings.control.recovery.outcomes.recovered,
        strings.control.recovery.causes.crash,
        null,
        last.at,
      ),
    );
    words(
      null,
      "The previous conversation could not be continued. A new session was started and given the context. The previous one is kept.",
    );
    words(
      "codex",
      "The previous conversation was not continued when the agent switched to Codex. A new session was started and given the context. The previous one is kept.",
    );
    setLanguage("ru");
    flush();
    words(
      null,
      "Прежний разговор не удалось продолжить. Начата новая сессия, контекст ей передан. Прежний сохранён.",
    );
    words(
      "codex",
      "При переходе на Codex прежний разговор не продолжен. Начата новая сессия, контекст ей передан. Прежний сохранён.",
    );
  } finally {
    setLanguage(previous);
    flush();
  }
});

test("the stopped tab and recovery settings name the unreadable conversation", async () => {
  const { language, setLanguage } = await import("../strings");
  const previous = language();
  const own = ended("failed", "handover_transcript_unavailable");
  try {
    for (const [locale, expected] of [
      [
        "en",
        "Not recovered: the previous conversation could not be read. Restart the agent with a new session.",
      ],
      [
        "ru",
        "Не восстановлен: прежний разговор не удалось прочитать. Перезапустите агента с новой сессией.",
      ],
    ] as const) {
      setLanguage(locale);
      flush();
      const back = comesBack(stopped, own)!;
      expect(comesBackNote(back)).toBe(expected);
      expect(recoveryStatus(own)).toBe(expected);
    }
  } finally {
    setLanguage(previous);
    flush();
  }
});
