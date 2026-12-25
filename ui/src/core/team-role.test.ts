import { flush } from "solid-js";
import { expect, test } from "vitest";
import { CoreError, RequestLost } from "../ipc/client";
import { introductions as en } from "../i18n/introductions/en";
import { introductions as ru } from "../i18n/introductions/ru";
import {
  availableTeam,
  keyAfterRefusal,
  nextPress,
  onlyPm,
  roleChoice,
  roleKey,
  roleRights,
} from "./sent-role";
import { createRoleDraft } from "./start-draft";
import type { Common_Terminal } from "../ipc/wire.generated";

const pm = { id: "p", key: "pm", removed_at: null };
const lead = { id: "l", key: "lead", removed_at: null };
const generated = () => "role-development-new";

test("both PM briefs give a missing lead the lead set", () => {
  for (const { pm } of [ru, en]) {
    expect(pm).toContain("`ade role start lead --as lead --main --brief FILE`");
  }
});

test("both leads know who assigns work when the team has no PM", () => {
  expect(ru.lead).toContain("если ПМ в команде нет, владелец");
  expect(en.lead).toContain("the owner if the team has no PM");
  expect(ru.lead).toContain("согласуй с ПМ, если он есть");
  expect(en.lead).toContain("with the PM if there is one");
});

test("a demoted PM still holds the key but leaves the set free", () => {
  const team = [
    {
      ...pm,
      control: {
        set: "worker" as const,
        started_by: { kind: "owner" as const },
        keep: null,
        launch: null,
      },
    },
  ];
  expect(roleChoice(team, "other", "pm").kind).toBe("pm");
  const key = roleKey("pm", team, generated);
  expect(key).toBe("role-development-new");
  expect(roleRights(key, "pm")).toEqual({ control: { set: "pm" } });
});

test("removed roles give up both keys and sets", () => {
  const removed = [pm, lead].map((role) => ({
    ...role,
    removed_at: "2026-12-26T00:00:00Z",
  }));
  const team = availableTeam(undefined, removed, []);
  expect(roleChoice(team, "development", undefined)).toEqual({
    kinds: ["pm", "lead", "worker", "reviewer"],
    kind: "lead",
  });
  expect(roleKey("pm", team, generated)).toBe("pm");
  expect(roleKey("lead", team, generated)).toBe("lead");
});

test("two PMs leave a PM after either removal", () => {
  const team = [pm, { ...pm, id: "second" }];
  expect(onlyPm(team, pm.id)).toBe(false);
  expect(onlyPm([pm], pm.id)).toBe(true);
  expect(onlyPm([pm], lead.id)).toBe(false);
});

test("an unanswered press keeps its key even if the choice changes", () => {
  const draft = createRoleDraft({ key: "pm", kind: "pm" });
  draft.kind[1]("reviewer");
  flush();
  expect(draft.kind[0]()).toBe("reviewer");
  const lost = new RequestLost("No reply", true);
  const next = nextPress(
    keyAfterRefusal(draft.key[0]()!, [], lost),
    [],
    [],
    generated,
  );
  expect(next).toEqual({ key: "pm" });
  expect(roleRights(next.key, draft.kind[0]()!)).toEqual({
    control: { set: "reviewer" },
  });
});

test("a refusal frees only a key without a live role before admission", () => {
  const refusal = new CoreError({
    code: "account_unusable",
    message: "Account on hold",
    details: {},
    retryable: false,
    admitted: false,
  });
  expect(keyAfterRefusal("pm", [], refusal)).toBeUndefined();
  expect(keyAfterRefusal("pm", [pm], refusal)).toBe("pm");
  const admitted = new CoreError({ ...refusal.payload, admitted: true });
  expect(keyAfterRefusal("pm", [], admitted)).toBe("pm");
});

test("a failed lead can be replaced by a worker, then the lead key is free", () => {
  const tabs = [
    {
      agent: { role_id: lead.id },
      generation: 1,
      state: "exited",
      exit: { reason: "spawn_failed" },
    },
  ] as unknown as Common_Terminal[];
  const team = availableTeam("lead", [lead], tabs);
  const next = nextPress("lead", [lead], tabs, () =>
    roleKey("worker", team, generated),
  );
  expect(next).toEqual({ key: "role-development-new", instead: lead.id });
  expect(roleRights(next.key, "worker")).toEqual({});
  expect(roleKey("lead", team, generated)).toBe("lead");
});
