// What stands in place of «Свободен» while a command of the agent goes on after
// its turn (docs/contracts/tasks.md 9.2).
import { afterEach, beforeEach, expect, test } from "vitest";
import { leadingAgent, type Project } from "../data/projects-source";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import type { Common_Terminal } from "../ipc/wire.generated";
import { language, setLanguage } from "../strings";
import { projectNow } from "../waiting/project-summary";
import { roleStateLabel } from "./RoleTabHeader";

const at = "2026-12-25T06:00:00.000Z";
const later = (minutes: number) => Date.parse(at) + minutes * 60_000;

const tab = (id: string, fields: Partial<Common_Terminal> = {}) =>
  ({
    id,
    title: id,
    state: "running",
    position: 0,
    agent: {
      role_id: id,
      client: "claude_code",
      state: "waiting_input",
      state_since: at,
      idle_confirmed_at: at,
      notes: [],
      session: { verification: "verified" },
    },
    ...fields,
  }) as unknown as Common_Terminal;
const background = (kind: "command" | "unknown") => ({
  background: { kind, since: at },
});
const waits = (reason: "resumed_idle" | "unread") => ({
  waits: { id: `${reason}:1`, reason, since: at },
});

let before: ReturnType<typeof language>;
beforeEach(() => {
  before = language();
  setLanguage("ru");
});
afterEach(() => {
  setLanguage(before);
});

test("the words are the agreed ones, with minutes from the first whole one on", () => {
  const waiting = tab("dev", background("command"));
  expect(roleStateLabel(waiting)).toBe("Ждёт фоновую команду");
  expect(roleStateLabel(waiting, undefined, later(0.9))).toBe(
    "Ждёт фоновую команду",
  );
  expect(roleStateLabel(waiting, undefined, later(12.9))).toBe(
    "Ждёт фоновую команду, 12 мин",
  );
  const other = tab("dev", background("unknown"));
  expect(roleStateLabel(other, undefined, later(12))).toBe(
    "Идёт фоновая работа",
  );
  expect(roleStateLabel(tab("dev"), undefined, later(12))).toBe("Свободен");

  const role = en.terminal.role.background;
  expect(role.command).toBe("Waiting for its background command");
  expect(role.commandFor(12)).toBe(
    "Waiting for its background command, 12 min",
  );
  expect(role.unknown).toBe("Background work is running");
  expect(ru.shell.card.background).toEqual({
    command: "ждёт фоновую команду",
    unknown: "идёт фоновая работа",
  });
  expect(en.shell.card.background).toEqual({
    command: "waiting for its background command",
    unknown: "background work is running",
  });
});

test("the card says it, and an unread letter goes before it there alone", () => {
  expect(leadingAgent([tab("dev", background("command"))])).toEqual({
    client: "claude_code",
    state: "waiting_input",
    background: "command",
  });
  const letter = tab("dev", { ...background("command"), ...waits("unread") });
  expect(leadingAgent([letter])).toEqual({
    client: "claude_code",
    state: "waiting_input",
    waits: "unread",
  });
  expect(roleStateLabel(letter)).toBe("Ждёт фоновую команду");
  const resumed = { ...background("command"), ...waits("resumed_idle") };
  expect(roleStateLabel(tab("dev", resumed))).toBe(
    ru.terminal.single.waiting.resumed_idle,
  );
});

test("an agent that waits for its command is not counted as free", () => {
  const project = { id: "shop", key: "shop", name: "shop" } as Project;
  const waiting = tab("dev", background("command"));
  const rests = (...tabs: Common_Terminal[]) => {
    const now = projectNow(project, tabs, undefined)?.rests;
    return now && [now.idle, now.agent.terminal.id, now.agent.state];
  };
  expect(rests(waiting)).toEqual([0, "dev", "background_command"]);
  expect(rests(waiting, tab("lead"))).toEqual([1, "lead", "waiting_input"]);
});
