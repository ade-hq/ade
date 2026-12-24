// ADE-643 (docs/contracts/handover.md 5.1): a client is grey in a replacement only when none of its
// accounts can start, and an account that can cost money is never picked by the form.
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, expect, test, vi } from "vitest";
import { keptStartsOf, readStarts } from "../accounts/StartAccounts";
import type { AccountActions } from "../data/projects-source";
import { CoreError } from "../ipc/client";
import { CoreHarness } from "../ipc/fake/harness";
import type { Args, Result } from "../ipc/wire";
import type { Common_Account } from "../ipc/wire.generated";
import { strings } from "../strings";
import {
  askTarget,
  clientReason,
  createReplaceTargets,
  soleAccount,
} from "./replace-target";

afterEach(() => vi.unstubAllGlobals());

const words = strings.handover.clientReasons;
const args = {
  client: "codex",
  role_id: "role",
  project_id: "project",
} as const;

const account = (id: string, more: Partial<Common_Account> = {}) =>
  ({
    id,
    client: "codex",
    label: id.toUpperCase(),
    kind: "subscription",
    overage: "none",
    home: { state: "ok" },
    sign_in: { state: "signed_in" },
    ...more,
  }) as Common_Account;
const signedOut = {
  sign_in: { state: "signed_out" },
} as Partial<Common_Account>;

const refusal = (code: string, details: object = {}) =>
  new CoreError({
    code,
    message: "refused",
    retryable: false,
    admitted: false,
    details,
  } as ConstructorParameters<typeof CoreError>[0]);
const unusable = (account_id: string, reason: string) =>
  refusal("account_unusable", { account_id, reason });

/** `answers`: why the core refuses the launch order (`order`) or an account that is named. */
function core(
  accounts: readonly Common_Account[],
  answers: Record<string, unknown>,
) {
  const resolve = vi.fn(async (asked: Args<"account.resolve">) => {
    const why = answers[asked.account_id ?? "order"];
    if (why) throw why;
    return {
      account:
        accounts.find(({ id }) => id === asked.account_id) ?? accounts[0],
    } as Result<"account.resolve">;
  });
  return { list: () => accounts, resolve };
}

test("the launch order's account is the answer, and no other is asked for", async () => {
  const [a, b] = [account("a"), account("b")];
  const actions = core([a, b], {});
  expect(await askTarget(actions, args)).toEqual({ account: a });
  expect(actions.resolve.mock.calls).toEqual([[args]]);
});

test.each([
  ["its first account is at a limit", unusable("a", "vendor_limit_reached")],
  [
    "nobody made one the default",
    refusal("no_account", { reason: "no_default" }),
  ],
])("a client can be picked when %s and another can start", async (_, order) => {
  const rows = [
    account("a"),
    account("b"),
    account("c", signedOut),
    account("other", { client: "claude_code" }),
  ];
  const actions = core(rows, {
    order,
    a: unusable("a", "vendor_limit_reached"),
  });
  const target = await askTarget(actions, args);
  expect(target).toMatchObject({ others: [rows[1]] });
  expect(clientReason(target, rows.slice(0, 3), false)).toBeUndefined();
  // A signed-out account and another client's are not asked for.
  expect(actions.resolve.mock.calls.map(([asked]) => asked.account_id)).toEqual(
    [undefined, "a", "b"],
  );
});

// Event: the disk came back from a backup, and an account's folder is another one now.
test("an account whose folder was replaced is not asked for", async () => {
  const { home } = account("a");
  const replaced = account("a", { home: { ...home, changed: true } });
  const rows = [replaced, account("b")];
  const actions = core(rows, { order: unusable("a", "home_changed") });
  expect(await askTarget(actions, args)).toMatchObject({ others: [rows[1]] });
  expect(actions.resolve.mock.calls.map(([asked]) => asked.account_id)).toEqual(
    [undefined, "b"],
  );
});

test("a client with no account that can start is grey and says why", async () => {
  const noDefault = refusal("no_account", { reason: "no_default" });
  const said = async (
    rows: Common_Account[],
    answers: Record<string, unknown>,
    planned = false,
  ) => clientReason(await askTarget(core(rows, answers), args), rows, planned);
  const [a, b] = [account("a", signedOut), account("b", signedOut)];
  expect(await said([], { order: refusal("no_account") })).toBe(words.none);
  expect(await said([a], { order: noDefault })).toBe(words.unusable("A"));
  expect(await said([a, b], { order: noDefault })).toBe(words.allUnusable);
  expect(await said([a, b], { order: unusable("a", "signed_out") }, true)).toBe(
    words.allUnusable,
  );
  // The order's refusal came before the core looked for the program.
  const missing = unusable("a", "client_not_installed");
  const c = account("c");
  expect(await said([c], { order: missing })).toBe(words.notInstalled);
  expect(await said([c], { order: noDefault, c: missing })).toBe(
    words.notInstalled,
  );
  expect(await said([c], { order: noDefault, c: new Error("lost") })).toBe(
    words.unknown,
  );
  expect(await said([c], { order: new Error("lost") })).toBe(words.unknown);
  expect(clientReason(undefined, [c], false)).toBe(words.unknown);
});

test.each([
  "vendor_limit_reached",
  "vendor_limit_unknown",
  "ceiling_reached",
  "ceiling_unknown",
  "share_reached",
  "share_unknown",
])("with a plan %s leaves the client to the plan", async (reason) => {
  const only = account("a");
  const why = unusable("a", reason);
  const target = await askTarget(core([only], { order: why, a: why }), args);
  expect(clientReason(target, [only], true)).toBeUndefined();
  expect(clientReason(target, [only], false)).toBe(words.unusable("A"));
});

// Event: the plan has the client only among the accounts it takes last, and they are used up.
test.each([
  [
    "nobody made one the default",
    refusal("no_account", { reason: "no_default" }),
  ],
  ["its first account is signed out", unusable("a", "signed_out")],
])(
  "with a plan a client at its limits can be picked when %s",
  async (_, order) => {
    const rows = [account("a", signedOut), account("b"), account("c")];
    const answers = {
      order,
      b: unusable("b", "vendor_limit_reached"),
      c: unusable("c", "ceiling_reached"),
    };
    const target = await askTarget(core(rows, answers), args);
    expect(target).toMatchObject({ others: [] });
    expect(clientReason(target, rows, true)).toBeUndefined();
    expect(clientReason(target, rows, false)).toBe(words.allUnusable);
  },
);

test("only an account that is known to cost nothing more is picked by itself", () => {
  const free = account("free");
  const b = account("b");
  expect(soleAccount([free], [free, b])).toBe(free);
  expect(soleAccount([], [free])).toBeUndefined();
  expect(soleAccount([free, b], [free, b])).toBeUndefined();
  for (const costs of [
    { kind: "api_key" },
    { kind: "prepaid" },
    { overage: "possible" },
    { overage: "unknown" },
  ] as const) {
    const paid = account("free", costs);
    expect(soleAccount([paid], [paid])).toBeUndefined();
    // It changed while the form was open, and the core has not answered again yet.
    expect(soleAccount([free], [paid])).toBeUndefined();
  }
  expect(soleAccount([free], [])).toBeUndefined();
});

test("a dropped socket leaves the last answers, and the next connection asks again (ADE-658)", async () => {
  vi.stubGlobal("window", new EventTarget());
  const [a, b] = [account("a"), account("b")];
  const first = new CoreHarness();
  const next = new CoreHarness();
  const [client, setClient] = createSignal(await first.connect());
  const listed = [a, b];
  const actions = {
    list: () => listed,
    projectRevision: () => 0,
    resolve: (asked: Args<"account.resolve">) =>
      client().request("account.resolve", asked),
  } as unknown as AccountActions;
  const answer = (core: CoreHarness, given: Common_Account) => {
    core.onRequest = (request) =>
      core.reply(request, {
        account: given,
        binding: { resolved_by: "default" },
      });
  };
  answer(first, a);
  const { targetOf, dispose } = createRoot((dispose) => ({
    dispose,
    targetOf: createReplaceTargets({
      actions: () => actions,
      connection: client,
      projectId: () => "project",
      roleId: () => "role",
      clients: () => ["codex"],
    }),
  }));
  const target = () => {
    flush();
    return targetOf("codex");
  };
  await vi.waitFor(() => expect(target()).toEqual({ account: a }));
  const known = await readStarts(actions, "project", ["codex"]);
  expect(known).toMatchObject([{ start: { kind: "account", label: "A" } }]);

  // Both ask again, and the socket ends before an answer.
  first.onRequest = undefined;
  const before = first.requests.length;
  window.dispatchEvent(new Event("focus"));
  flush();
  await vi.waitFor(() => expect(first.requests).toHaveLength(before + 1));
  const lost = readStarts(actions, "project", ["codex"]);
  first.disconnect();
  await lost;
  // The panel's own question has ended by then too.
  await new Promise((resolve) => setTimeout(resolve));
  expect(target()).toEqual({ account: a });
  expect(keptStartsOf(actions, "project")).toBe(known);

  answer(next, b);
  const again = await next.connect();
  setClient(() => again);
  await vi.waitFor(() => expect(target()).toEqual({ account: b }));
  dispose();
});
