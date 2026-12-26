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
import { sentence } from "../format";
import { type HolderStop, stopTone, stopWords } from "../team/stop";
import {
  comesBack,
  comesBackLabel,
  comesBackNote,
  comesBackShort,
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

describe("the core tries again by itself", () => {
  test.each([
    "reading",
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

  // A reset ends these waits, and a look before it is no try.
  test.each(["limit", "gate"])(
    "a wait on %s with no known reset names no time",
    (reason) => {
      expect(shown(waits(reason))).toEqual({
        state: text.later,
        tone: "warn",
        note: words.waitingFor(words.waiting[reason]!),
      });
    },
  );

  test.each([
    ["today", at(70)],
    ["another day", at(48 * 60)],
  ])("a known reset %s is named with its account", (_day, reset) => {
    nameAccounts((id) => (id === "spare" ? "Claude, spare" : undefined));
    for (const reason of ["limit", "gate", "reading", "account_held"]) {
      const own = { ...waits(reason), reset_at: reset };
      expect(shown({ ...own, reset_account_id: "spare" }).state, reason).toBe(
        text.back(reset, "Claude, spare"),
      );
      // An account that is not in the list here has no name to say.
      expect(shown({ ...own, reset_account_id: "gone" }).state, reason).toBe(
        text.back(reset),
      );
    }
    nameAccounts(() => undefined);
  });

  test("a reset that has passed is not named", () => {
    const own = { ...waits("limit"), reset_at: at(-1) };
    expect(shown(own).state).toBe(text.later);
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
        () => shown({ ...waits("limit"), reset_at: at(7) }).state,
        (state) => {
          seen.push(state);
        },
      );
      return end;
    });
    flush();
    vi.advanceTimersByTime(7 * 60_000 - 1);
    flush();
    expect(seen).toEqual([text.back(at(7))]);
    vi.advanceTimersByTime(1);
    flush();
    expect(seen).toEqual([text.back(at(7)), text.later]);
    dispose();
  });

  test("a time too far for one timer does not come at once", () => {
    shown({ ...waits("limit"), reset_at: at(40 * 24 * 60) });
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

// ADE-871: the task of an agent that a limit or a bound holds. A reset of another account is not
// that limit's, so the row's sentence stands there.
describe("the task of an agent that waits", () => {
  afterEach(() => nameAccounts(() => undefined));
  const stop = (own: Partial<HolderStop>): HolderStop => ({
    reason: "at_limit",
    evidence: "adapter_state",
    goes_on: true,
    until: at(60),
    ...own,
  });
  const said = (own: Partial<HolderStop>) => {
    nameAccounts((id) =>
      id === "other" ? "Claude, the other one" : undefined,
    );
    return stopWords(stop(own), now.getTime());
  };

  test.each(["at_limit", "gate_stop"] as const)(
    "%s: another account's reset is said in the row's words",
    (reason) => {
      expect(said({ reason, until_account_id: "other" })).toBe(
        text.back(at(60), "Claude, the other one"),
      );
    },
  );

  test("the reset of the agent's own account keeps the words of its limit", () => {
    const own = strings.team.stop.limitUntil(strings.team.at(at(60)));
    expect(said({})).toBe(own);
  });

  test("no time is said once the other account's one has come or gone", () => {
    const plainLimit = strings.team.stop.limit;
    expect(said({ until: at(-1), until_account_id: "other" })).toBe(plainLimit);
    expect(said({ until: undefined })).toBe(plainLimit);
  });

  test("a limit without a time says that adehq starts the agent only where the row does", () => {
    const starts = { until: undefined, starts_again: true };
    expect(said(starts)).toBe(strings.team.stop.limitStartsAgain);
    expect(stopTone(stop({ ...starts, goes_on: undefined }))).toBe("warn");
  });

  test("the product's name stays small at the start of a line", () => {
    const line = said({ until_account_id: "other" });
    expect(sentence(line)).toBe(line);
    expect(sentence(strings.team.stop.limit)).not.toBe(strings.team.stop.limit);
  });
});
