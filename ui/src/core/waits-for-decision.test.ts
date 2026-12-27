// An agent at rest that waits for the person's decision about who pays is not free
// (docs/contracts/accounts.md 1.7).
import { flush } from "solid-js";
import { expect, test } from "vitest";
import type {
  Common_LettersHeld,
  Common_Terminal,
} from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { rosterTone } from "./CoreRoster";
import { roleStateLabel } from "./RoleTabHeader";

const at = "2026-12-28T02:00:00.000Z";
const path = "/home/me/.claude/settings.json";

const tab = (
  state: "waiting_input" | "running",
  letters_held?: Common_LettersHeld,
  fields: Partial<Common_Terminal> = {},
) =>
  ({
    id: "dev",
    title: "dev",
    state: "running",
    position: 0,
    ...(letters_held ? { letters_held } : {}),
    agent: {
      role_id: "dev",
      client: "claude_code",
      state,
      state_since: at,
      idle_confirmed_at: state === "running" ? null : at,
      notes: [],
      session: { verification: "verified" },
    },
    ...fields,
  }) as unknown as Common_Terminal;
const held = (
  paid_elsewhere?: Common_LettersHeld["paid_elsewhere"],
): Common_LettersHeld => ({
  id: "payer:1:1",
  since: at,
  ...(paid_elsewhere ? { paid_elsewhere } : {}),
});

test("an agent at rest that waits for a decision says so, and no other does", () => {
  const before = language();
  const waiting = ["Ждёт", "Waiting", "warn"];
  const cases: [string, Common_Terminal, string[]][] = [
    ["a key", tab("waiting_input", held({ kind: "key" })), waiting],
    ["settings", tab("waiting_input", held({ kind: "key", path })), waiting],
    ["a token", tab("waiting_input", held({ kind: "way" })), waiting],
    ["silence", tab("waiting_input", held()), ["Свободен", "Idle", "muted"]],
    [
      "at work with a key",
      tab("running", held({ kind: "key" })),
      ["Работает", "Running", "ok"],
    ],
    ["the plan", tab("waiting_input"), ["Свободен", "Idle", "muted"]],
    [
      // Whatever waits for the person goes before the agent's own command.
      "a key beside a command",
      tab("waiting_input", held({ kind: "key" }), {
        background: { kind: "command", since: at },
      }),
      waiting,
    ],
  ];
  try {
    const said = (now: "ru" | "en") => {
      setLanguage(now);
      flush();
      return cases.map(([, terminal]) => roleStateLabel(terminal));
    };
    const [ru, en] = [said("ru"), said("en")];
    expect(
      cases.map(([name, terminal], n) => [
        name,
        [ru[n], en[n], rosterTone(terminal)],
      ]),
    ).toEqual(cases.map(([name, , words]) => [name, words]));
  } finally {
    setLanguage(before);
    flush();
  }
});
