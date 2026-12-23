import { expect, test } from "vitest";
import { CoreError } from "../ipc/client";
import { strings } from "../strings";
import {
  changedAccount,
  choiceReason,
  launchErrorText,
  launchLine,
  newSessionPair,
  planItem,
  refusedBeforePress,
  shownAccount,
  shownArgs,
  type LaunchPreview,
} from "./launch-account";

const text = strings.core.launchAccount;
const until = "2026-12-24T10:00:00Z";
const name = (id: string) => id.toUpperCase();

function preview(
  next: string | null,
  choice?: { applies?: boolean; reason?: string; retry_at?: string },
): LaunchPreview {
  return {
    next: next && { account_id: next, client: "codex" },
    choice: choice
      ? {
          account_id: "mine",
          client: "codex",
          applies: choice.applies ?? true,
          reason: choice.reason ?? null,
          retry_at: choice.retry_at ?? null,
        }
      : null,
  } as unknown as LaunchPreview;
}

function refusal(details: Record<string, unknown>) {
  return new CoreError({
    code: "account_unusable",
    message: "refused",
    retryable: false,
    admitted: false,
    details,
  } as ConstructorParameters<typeof CoreError>[0]);
}

test("a new session names the plan's account or the person's own", () => {
  expect(launchLine(preview("a"), "new", "b", name)).toBe(text.newByPlan("A"));
  expect(launchLine(preview("a", {}), "new", "b", name)).toBe(
    text.newChosen("MINE"),
  );
  expect(launchLine(preview(null), "new", "b", name)).toBe(text.byPlanNone);
  expect(launchLine(undefined, "new", "b", name)).toBeUndefined();
});

test("a paused project is said before the press, with the account or without one", () => {
  const paused = strings.core.paused;
  const held = (shown: LaunchPreview): LaunchPreview => ({
    ...shown,
    reason: "project_paused",
  });
  expect(launchLine(held(preview(null, {})), "new", "b", name)).toBe(
    paused.starts(text.newChosen("MINE")),
  );
  expect(launchLine(held(preview("a")), "resume", "a", name)).toBe(
    paused.starts(text.same("A")),
  );
  expect(launchLine(held(preview(null)), "new", "b", name)).toBe(paused.noPlan);
  expect(
    launchLine(held(preview(null)), "new", "b", name, paused.noPlanHere),
  ).toBe(paused.noPlanHere);
  expect(
    launchLine(
      held(preview(null, { applies: false })),
      "resume",
      undefined,
      name,
    ),
  ).toBe(paused.noPlan);
  expect(planItem(held(preview(null)), name)).toBe(paused.planItem);
  expect(shownArgs(held(preview(null, {})))).toEqual({
    expect_account_id: "mine",
  });
});

test("the same session says where it goes and what became of the choice", () => {
  const line = (shown: LaunchPreview) => launchLine(shown, "resume", "a", name);
  expect(line(preview("a"))).toBe(text.same("A"));
  expect(line(preview("b"))).toBe(text.sameMoved("B"));
  expect(line(preview("a", {}))).toBe(text.sameChosen("MINE"));
  expect(line(preview("a", { applies: false }))).toBe(
    text.sameNotCarried("A", "MINE"),
  );
});

test("a choice without room is said before the press", () => {
  const held = preview("a", { reason: "account_held", retry_at: until });
  expect(launchLine(held, "new", "a", name)).toBe(
    text.chosenBlocked("MINE", text.reasons.held(until)),
  );
});

test("a press on a choice without room is refused in the core's own words", () => {
  const full = preview("a", {
    reason: "vendor_limit_reached",
    retry_at: until,
  });
  expect(launchErrorText(refusedBeforePress(full, "role"), name)).toBe(
    text.refused("MINE", text.reasons.limitUntil(until)),
  );
  // With room, for a session it does not apply to, or unknown: the core is asked.
  expect(refusedBeforePress(preview("a", {}), "role")).toBeUndefined();
  const stays = preview("a", { applies: false, reason: "share_reached" });
  expect(refusedBeforePress(stays, "role")).toBeUndefined();
  expect(refusedBeforePress(undefined, "role")).toBeUndefined();
});

test("the press sends the account that was shown", () => {
  expect(shownArgs(preview("a"))).toEqual({ expect_account_id: "a" });
  expect(shownArgs(preview("a", {}))).toEqual({ expect_account_id: "mine" });
  expect(shownArgs(preview("a", { applies: false }))).toEqual({
    expect_account_id: "a",
  });
  expect(shownAccount(preview("a", {}), true)).toBe("a");
  expect(shownArgs(preview(null))).toEqual({});
  expect(shownArgs(undefined)).toEqual({});
});

test("the list's first item is the plan, whatever the person chose", () => {
  expect(planItem(preview("a", {}), name)).toBe(text.byPlan("A"));
  expect(planItem(preview(null, {}), name)).toBe(text.byPlanNone);
});

test("a refusal names the person's account and its reason", () => {
  const chosen = { chosen_by: "person", account_id: "mine", role_id: "role" };
  expect(
    launchErrorText(
      refusal({ ...chosen, reason: "vendor_limit_reached", resets_at: until }),
      name,
    ),
  ).toBe(text.refused("MINE", text.reasons.limitUntil(until)));
  expect(
    launchErrorText(refusal({ ...chosen, reason: "share_reached" }), name),
  ).toBe(text.refused("MINE", text.reasons.share));
  // The earlier agent works on.
  expect(
    launchErrorText(
      refusal({ ...chosen, reason: "share_reached" }),
      name,
      true,
    ),
  ).toBe(text.refusedRunning("MINE", text.reasons.share));
  // The account of a request that the person did not choose keeps its own words.
  expect(
    launchErrorText(
      refusal({ account_id: "mine", reason: "signed_out" }),
      name,
    ),
  ).toBeUndefined();
  expect(launchErrorText(new Error("lost"), name)).toBeUndefined();
});

test("an account that changed names both", () => {
  const changed = refusal({
    reason: "account_changed",
    expected_account_id: "a",
    account_id: "b",
  });
  expect(launchErrorText(changed, name)).toBe(text.changed("A", "B"));
  expect(launchErrorText(changed, name, true)).toBe(
    text.changedRunning("A", "B"),
  );
  expect(changedAccount(changed)).toBe("b");
  expect(changedAccount(refusal({ account_id: "b" }))).toBeUndefined();
});

test("a reason the app has no words for is still a sentence", () => {
  expect(choiceReason("something_new", null)).toBe(text.reasons.unavailable);
  expect(choiceReason("vendor_limit_reached", null)).toBe(text.reasons.limit);
});

test("a new session runs the plan's client and model, or the chosen account's client", () => {
  const role = { client: "codex", model: "gpt-5.6" } as const;
  const next = { client: "claude_code", model: "claude-opus-5-6" } as const;
  const byPlan = { ...preview("a"), next } as LaunchPreview;
  expect(newSessionPair(byPlan, role)).toEqual(next);
  expect(newSessionPair(preview(null), role)).toBeUndefined();
  expect(newSessionPair(undefined, role)).toBeUndefined();
  // The chosen account is Codex: the role's own model goes with its own client only.
  const chosen = { ...preview("a", {}), next } as LaunchPreview;
  expect(newSessionPair(chosen, role)).toEqual(role);
  expect(newSessionPair(chosen, next)).toEqual({
    client: "codex",
    model: null,
  });
  const other = { ...preview("a", { applies: false }), next } as LaunchPreview;
  expect(newSessionPair(other, role)).toEqual(next);
});
