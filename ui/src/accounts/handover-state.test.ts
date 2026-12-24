// A folder that a person handed over (ADE-682): the page says what the core
// names, right after the handover and in the account's row until it is settled.
import { createRoot, createSignal, flush } from "solid-js";
import { describe, expect, it, test, vi } from "vitest";
import { fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import { createCoreStore } from "../ipc/store";
import type {
  Common_Account,
  Common_AccountProjectionState,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  createHandoverLine,
  handoverSaved,
  handoverTrouble,
} from "./handover-state";

const text = strings.accounts.generator;
const rules = "/fixture/.qwen/rules";

const state = (
  name: Common_AccountProjectionState["state"],
  reason: Common_AccountProjectionState["reason"] = null,
  paths: string[] = [],
): Common_AccountProjectionState => ({ state: name, reason, paths });

const account = (
  projection_state: Common_AccountProjectionState | undefined,
  more: Partial<Common_Account> = {},
): Common_Account => ({
  id: "01a254bc-f780-7004-8004-5eed00000001",
  client: "qwen_code",
  label: "Orchard",
  kind: "subscription",
  overage: "none",
  home: {
    path: "/fixture/.qwen",
    canonical_path: "/fixture/.qwen",
    location: "client_default",
    origin: "adopted",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "signed_in",
    source: "vendor_status",
    method: null,
    checked_at: null,
    identity: null,
    plan: null,
    expires_at: null,
  },
  limits: null,
  projection: "ade",
  ...(projection_state && { projection_state }),
  created_at: "2026-12-24T10:00:00.000Z",
  updated_at: "2026-12-24T10:00:00.000Z",
  ...more,
});

test("the answer to a handover claims only what the core says", () => {
  expect(handoverSaved(state("ok"))).toBe(text.saved.written);
  for (const name of ["never", "waiting", "paused", "failed"] as const)
    expect(handoverSaved(state(name))).toBe(text.saved.unwritten);
  expect(handoverSaved(undefined)).toBe(text.saved.unnamed);
});

test("what was written stays written in the answer, whatever comes after", () => {
  const { unwritten, written } = text.saved;
  const waiting = state("waiting", "client_running");
  const failed = state("failed", "io");
  const changed = state("paused", "foreign_write", [rules]);
  /** The answer, then each state of the account after it, with the line. */
  for (const steps of [
    [
      [state("ok"), written],
      [changed, written],
      [failed, written],
    ],
    [
      [waiting, unwritten],
      [failed, unwritten],
      [state("ok"), written],
      [changed, written],
    ],
  ] as const) {
    const { saved, setNow, dispose } = createRoot((dispose) => {
      // Left from before the handover: the answer counts, not this.
      const [now, setNow] = createSignal<
        Common_AccountProjectionState | undefined
      >(state("ok"));
      return { saved: createHandoverLine(now), setNow, dispose };
    });
    flush();
    expect(saved.line()).toBeUndefined();
    steps.forEach(([next, line], step) => {
      if (step === 0) saved.answered(next);
      else setNow(next);
      flush();
      expect(saved.line()).toBe(line);
    });
    dispose();
  }
});

describe("the row of the account", () => {
  const said = (...now: Parameters<typeof account>) =>
    handoverTrouble(account(...now));

  it("asks to close the client that the core waits for", () => {
    expect(
      said(state("waiting", "client_running", ["/fixture/.qwen"])),
    ).toEqual({ line: text.state.waiting("Qwen Code"), fix: null, paths: [] });
  });

  it("names why nothing was written, and offers another try", () => {
    const { failed } = text.state;
    for (const [reason, line] of [
      ["rulesync", failed.rulesync],
      ["io", failed.io],
      ["source", failed.other],
      ["not_approved", failed.other],
      [null, failed.other],
    ] as const)
      expect(said(state("failed", reason, [rules]))).toEqual({
        line,
        fix: "retry",
        paths: [],
      });
    // The person has to find the link.
    expect(said(state("failed", "link", [rules]))).toEqual({
      line: failed.link,
      fix: "retry",
      paths: [rules],
    });
  });

  it("leads to the files again when their Rulesync changed since the review", () => {
    expect(said(state("failed", "source_changed"))).toEqual({
      line: text.state.failed.source_changed,
      fix: "review",
      paths: [],
    });
  });

  it("names the files that something else changed", () => {
    expect(said(state("paused", "foreign_write", [rules]))).toEqual({
      line: text.state.changed,
      fix: "restore",
      paths: [rules],
    });
  });

  it("says nothing of what is written, still being written or not handed over", () => {
    const failed = state("failed", "io");
    expect(said(state("ok"))).toBeNull();
    expect(said(state("never"))).toBeNull();
    expect(said(state("waiting"))).toBeNull();
    expect(said(undefined)).toBeNull();
    expect(said(failed, { projection: "external" })).toBeNull();
    const { home } = account(failed);
    expect(said(failed, { home: { ...home, origin: "created" } })).toBeNull();
    // Its row says first that the folder itself cannot be used.
    expect(said(failed, { home: { ...home, changed: true } })).toBeNull();
  });
});

it("a later end of the write reaches the account without another read", async () => {
  const waiting = account(state("waiting", "client_running"));
  const other = account(undefined, {
    id: "01a254bc-f780-7004-8004-5eed00000002",
  });
  const epoch = fixtureWelcome.core.instance_id;
  const store = createCoreStore({ topics: ["projects"] }, { accounts: true });
  const core = new CoreHarness();
  const client = await core.connect({
    ...fixtureWelcome,
    features: ["accounts"],
  });
  core.onRequest = (request) =>
    core.reply(
      request,
      {
        sub: 1,
        cursor: { epoch, ev: 1 },
        snapshot: { projects: [], accounts: [waiting, other] },
      },
      1,
    );
  await store.connect(client);
  flush();
  const lines = () =>
    store.accounts().map((each) => handoverTrouble(each)?.line);
  expect(lines()).toEqual([text.state.waiting("Qwen Code"), undefined]);

  core.frame({
    t: "evt",
    sub: 1,
    name: "account.projection.updated",
    ev: 2,
    data: { account_id: waiting.id, projection: state("failed", "io") },
  });
  await vi.waitFor(() =>
    expect(lines()).toEqual([text.state.failed.io, undefined]),
  );
  store.disconnect();
  client.close();
});
