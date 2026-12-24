// ADE-664: a first project meets a missing account or client on the plan. A
// wrong button here leaves the person before a problem it does not solve, a
// missed check leaves a solved plan switched off, and lost answers are typed
// again.
import { createRoot, createSignal, flush } from "solid-js";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { reportedKind } from "../accounts/clients";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountInstall,
  Common_ProjectCreatePlan,
  Common_ProjectCreateProblem,
} from "../ipc/wire.generated";
import { catalogs, language, setLanguage } from "../strings";
import {
  clientsToSetUp,
  draftArgs,
  isSetUp,
  problemActions,
  setupLabel,
} from "./creation";
import { emptyDraft, newPick } from "./draft";
import { createPlanCheck } from "./plan-check";

const at = "2026-12-24T09:00:00.000Z";

const role = (
  key: string,
  client: Common_AccountClient,
  start: "now" | "later",
  account_id: string | null = null,
) => ({ key, title: key, client, account_id, start });

const roles = [
  role("pm", "codex", "now"),
  role("lead", "claude_code", "later"),
];

const problem = (code: string, details = {}): Common_ProjectCreateProblem => ({
  code,
  pointer: "/roles/0/account_id",
  details,
});

type Planned = Pick<Common_ProjectCreatePlan, "problems" | "roles">;

const account = (
  id: string,
  state: Common_Account["sign_in"]["state"],
  client: Common_AccountClient = "codex",
): Common_Account => ({
  id,
  client,
  label: id,
  kind: "subscription",
  overage: "none",
  home: {
    path: `/accounts/${id}`,
    canonical_path: `/accounts/${id}`,
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state,
    source: "vendor_status",
    method: null,
    checked_at: at,
    identity: null,
    plan: null,
    expires_at: null,
  },
  limits: null,
  projection: "none",
  created_at: at,
  updated_at: at,
});

describe("the button of each problem", () => {
  const before = language();
  afterEach(() => {
    setLanguage(before);
    flush();
  });

  test.each([
    [problem("no_account", { client: "codex" }), "Добавить аккаунт"],
    [
      problem("no_account", { client: "codex", reason: "no_default" }),
      "Открыть аккаунты",
    ],
    [problem("account_unusable", { reason: "signed_out" }), "Войти"],
    [problem("account_unusable", { reason: "expired" }), "Войти"],
    [problem("account_unusable", { reason: "own_home" }), "Добавить аккаунт"],
    [
      problem("account_unusable", { reason: "home_missing" }),
      "Открыть аккаунты",
    ],
    [
      problem("account_unusable", { reason: "ceiling_reached" }),
      "Открыть аккаунты",
    ],
    [
      problem("account_unusable", { reason: "client_not_installed" }),
      "Установить",
    ],
    [problem("client_not_installed", { client: "codex" }), "Установить"],
  ])("%j", (met, label) => {
    setLanguage("ru");
    flush();
    const [setup, other, ...rest] = problemActions(met, roles);
    expect(setup).toMatchObject({ kind: "setup", client: "codex" });
    expect(setup?.kind === "setup" && setupLabel(setup.need)).toBe(label);
    // Beside it: another agent for the role that is stopped.
    expect(other).toEqual({ kind: "agent", role: "pm" });
    expect(rest).toEqual([]);
  });

  test("another problem of a role still leads to its step", () => {
    const named = { ...problem("invalid_argument"), pointer: "/roles/0/key" };
    expect(problemActions(named, roles)).toEqual([
      { kind: "step", step: "agents" },
    ]);
    expect(clientsToSetUp({ problems: [named], roles })).toEqual([]);
  });

  test("both languages have the words", () => {
    for (const { wizard } of Object.values(catalogs))
      expect(new Set(Object.values(wizard.core.setup)).size).toBe(8);
  });
});

test("a client is set up once its account is signed in, not once the plan is clean", () => {
  const clean = { problems: [], roles: [role("pm", "codex", "now", "new")] };
  expect(isSetUp(clean, "codex", [account("new", "unknown")])).toBe(false);
  expect(isSetUp(clean, "codex", [account("new", "signed_in")])).toBe(true);
  expect(isSetUp(clean, "codex", [account("new", "configured")])).toBe(true);
  const stopped = { ...clean, problems: [problem("no_account")] };
  expect(isSetUp(stopped, "codex", [account("new", "signed_in")])).toBe(false);
});

test("a found folder that is paid by use is proposed as one, any other is a subscription", () => {
  for (const method of ["api_key", "apiKey", "api_key_helper", "third_party"])
    expect(reportedKind({ method }), method).toBe("api_key");
  // Signed in to a plan, signed out, and a client that gave no answer.
  for (const method of ["claude.ai", "oauth_token", "chatgpt", "none", null])
    expect(reportedKind({ method }), String(method)).toBe("subscription");
  expect(reportedKind(null)).toBe("subscription");
});

test("an account removed since it was chosen is not sent", () => {
  const chosen = {
    ...emptyDraft,
    agents: { ...emptyDraft.agents, pm: { ...newPick(), account: "old" } },
  };
  const sent = (accounts?: { id: string }[]) =>
    draftArgs(chosen, true, accounts).roles[0];
  expect(sent([{ id: "old" }])).toHaveProperty("account_id", "old");
  expect(sent([{ id: "new" }])).not.toHaveProperty("account_id");
  // While the connection is away nobody knows the accounts: the choice stays.
  expect(sent()).toHaveProperty("account_id", "old");
});

describe("the plan asks again by itself", () => {
  const page = Object.assign(new EventTarget(), {
    visibilityState: "visible",
  });
  let view: EventTarget;
  beforeEach(() => {
    view = new EventTarget();
    vi.stubGlobal("window", view);
    vi.stubGlobal("document", page);
  });
  afterEach(() => vi.unstubAllGlobals());

  const install = (state: Common_AccountInstall["state"], output = "") =>
    new Map([
      ["codex", { install_id: "i", state, output } as Common_AccountInstall],
    ]);

  /** The check as the plan step holds it: each question is one answer later. */
  function stand(first: Planned) {
    const [plan, setPlan] = createSignal<Planned | null>(first);
    const [asking, setAsking] = createSignal(false);
    const [list, setList] = createSignal<readonly Common_Account[]>([]);
    const [installs, setInstalls] = createSignal<
      ReadonlyMap<string, Common_AccountInstall>
    >(new Map());
    const again = vi.fn(() => {
      check.asked();
      setAsking(true);
    });
    let dispose = () => undefined as void;
    const check = createRoot((end) => {
      dispose = end;
      return createPlanCheck({
        plan,
        asking,
        accounts: () => ({ list, installs }),
        again,
      });
    });
    check.asked();
    flush();
    return {
      again,
      dispose,
      act(change: () => void) {
        change();
        flush();
      },
      answer(next: Planned) {
        setPlan(next);
        setAsking(false);
        flush();
      },
      setList,
      setInstalls,
    };
  }

  const missing = { problems: [problem("no_account")], roles };

  test("after an account is added, and again after it is signed in", () => {
    const { again, act, answer, setList, dispose } = stand(missing);
    expect(again).not.toHaveBeenCalled();
    act(() => setList([account("new", "signed_out")]));
    expect(again).toHaveBeenCalledTimes(1);
    answer({
      problems: [problem("account_unusable", { reason: "signed_out" })],
      roles,
    });
    // The same accounts give the same answer: no second question.
    expect(again).toHaveBeenCalledTimes(1);
    act(() => setList([account("new", "signed_in")]));
    expect(again).toHaveBeenCalledTimes(2);
    dispose();
  });

  test("for what changed while the answer was on its way", () => {
    const { again, act, answer, setList, dispose } = stand(missing);
    act(() => setList([account("new", "signed_out")]));
    act(() => setList([account("new", "signed_in")]));
    expect(again).toHaveBeenCalledTimes(1);
    answer(missing);
    expect(again).toHaveBeenCalledTimes(2);
    dispose();
  });

  test("when the client is installed, not at each line of its installer", () => {
    const { again, act, setInstalls, dispose } = stand({
      problems: [problem("client_not_installed", { client: "codex" })],
      roles,
    });
    act(() => setInstalls(install("running", "one")));
    act(() => setInstalls(install("running", "one, two")));
    expect(again).not.toHaveBeenCalled();
    act(() => setInstalls(install("succeeded")));
    expect(again).toHaveBeenCalledTimes(1);
    dispose();
  });

  test("when the person comes back to the window or the page", () => {
    const { again, act, answer, dispose } = stand(missing);
    act(() => view.dispatchEvent(new Event("focus")));
    expect(again).toHaveBeenCalledTimes(1);
    answer(missing);
    act(() => page.dispatchEvent(new Event("visibilitychange")));
    expect(again).toHaveBeenCalledTimes(2);
    dispose();
  });

  test("not when nothing about accounts stops it", () => {
    const { again, act, setList, dispose } = stand({
      problems: [{ code: "folder_taken", details: {} }],
      roles,
    });
    act(() => setList([account("new", "signed_in")]));
    act(() => view.dispatchEvent(new Event("focus")));
    expect(again).not.toHaveBeenCalled();
    dispose();
  });
});

describe("the answers of a closed window", () => {
  const link = "https://git.example.org/shop.git";
  let device: Storage;

  function storage(): Storage {
    const items = new Map<string, string>();
    return {
      getItem: (key) => items.get(key) ?? null,
      setItem: (key, value) => void items.set(key, value),
      removeItem: (key) => void items.delete(key),
      clear: () => items.clear(),
      key: (index) => [...items.keys()][index] ?? null,
      get length() {
        return items.size;
      },
    };
  }

  /** A window: its own session, and the device's storage they share. */
  async function open(session = storage()) {
    vi.resetModules();
    vi.stubGlobal("localStorage", device);
    vi.stubGlobal("sessionStorage", session);
    const window = await import("./draft");
    const { flush: settle } = await import("solid-js");
    return {
      ...window,
      session,
      change(patch: Parameters<typeof window.changeDraft>[0]) {
        window.changeDraft(patch);
        settle();
      },
      clear() {
        window.clearDraft();
        settle();
      },
    };
  }

  beforeEach(() => {
    device = storage();
  });
  afterEach(() => vi.unstubAllGlobals());

  test("come back in the next one with the step and a role half typed", async () => {
    const adding = {
      area: "other",
      name: "Checks",
      reason: "queue",
      introduction: "worker",
      prompt: "Look at",
    } as const;
    const first = await open();
    first.change({ title: "Shop", folder: "shop", step: "agents", adding });
    const second = await open();
    expect(second.resumed()).toBe(true);
    expect(second.draft()).toMatchObject({
      title: "Shop",
      folder: "shop",
      step: "agents",
      adding,
    });
    expect(second.linkNotKept()).toBe(false);
    // A reload of the same window goes on without a word about it.
    expect((await open(first.session)).resumed()).toBe(false);
  });

  test("come back without the clone link, and say so until it is typed", async () => {
    const first = await open();
    first.change({ title: "Shop", code: "clone", cloneUrl: link });
    expect(device.length).toBe(1);
    expect(device.getItem(device.key(0) ?? "")).not.toContain("example");
    const second = await open();
    expect(second.draft()).toMatchObject({ code: "clone", cloneUrl: "" });
    expect(second.linkNotKept()).toBe(true);
    // A window closed again before the link is typed still owes the word.
    second.change({ title: "Shop 2" });
    expect((await open()).linkNotKept()).toBe(true);
    second.change({ cloneUrl: link });
    expect(second.linkNotKept()).toBe(false);
  });

  test("are gone after «Отмена», and a creation is the core's to keep", async () => {
    const first = await open();
    first.change({ title: "Shop" });
    expect(device.length).toBe(1);
    first.clear();
    expect(device.length).toBe(0);
    first.change({ title: "Shop" });
    first.change({ creation: "op" });
    expect(device.length).toBe(0);
    expect((await open()).resumed()).toBe(false);
  });
});
