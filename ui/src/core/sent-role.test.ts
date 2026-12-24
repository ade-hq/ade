// ADE-689: a role whose first agent could not be started gives its place to the
// role of the form's next press; every other role is left alone.
import { createRoot, createSignal, flush } from "solid-js";
import { expect, test } from "vitest";
import type { CoreActions } from "../data/projects-source";
import { prepareOperation, type CoreError } from "../ipc/client";
import { CoreHarness } from "../ipc/fake/harness";
import { createAction } from "./action";
import {
  closeWhenStarted,
  nextPress,
  sentRole,
  startInPlace,
  teamAround,
} from "./sent-role";
import { nameProblem } from "../team/roles";
import { createRoleDraft } from "./start-draft";

type Roles = Parameters<typeof sentRole>[1];
type Tabs = Parameters<typeof sentRole>[2];

const key = "role-other-1";
const roles: Roles = [{ id: "r", key, removed_at: null }];
const tab = (state: string, generation = 1, reason?: string) =>
  [
    {
      agent: { role_id: "r" },
      state,
      generation,
      exit: reason ? { reason } : null,
    },
  ] as unknown as Tabs;
const neverRan = tab("exited", 1, "spawn_failed");
const press = (sent: string | undefined, all: Roles, tabs: Tabs) =>
  nextPress(sent, all, tabs, () => "role-other-2");

/** What the page shows of the sent role, and what the next press makes of it. */
const shown: {
  after: string;
  all?: Roles;
  tabs: Tabs;
  state?: string;
  next: { key: string; instead?: string };
}[] = [
  { after: "a start the core has not seen", all: [], tabs: [], next: { key } },
  { after: "lists that are not read yet", tabs: [], next: { key } },
  {
    after: "a role that was removed",
    all: [{ id: "r", key, removed_at: "2026-12-24T12:00:00.000Z" }],
    tabs: neverRan,
    next: { key },
  },
  {
    after: "a start under way",
    tabs: tab("starting"),
    state: "starting",
    next: { key },
  },
  {
    after: "a role that runs",
    tabs: tab("running"),
    state: "started",
    next: { key },
  },
  {
    after: "a role that ran",
    tabs: tab("exited", 1, "exited"),
    state: "started",
    next: { key },
  },
  {
    after: "a role that was started again from its own tab",
    tabs: tab("running", 2),
    state: "restarted",
    next: { key: "role-other-2" },
  },
  {
    after: "a role that could not be started from its own tab either",
    tabs: tab("exited", 2, "spawn_failed"),
    state: "restarted",
    next: { key: "role-other-2" },
  },
  {
    after: "a role whose agent never ran",
    tabs: neverRan,
    state: "neverRan",
    next: { key: "role-other-2", instead: "r" },
  },
];

test.each(shown)(
  "the next press after $after",
  ({ all = roles, tabs, state, next }) => {
    expect(sentRole(key, all, tabs)?.state).toBe(state);
    expect(press(key, all, tabs)).toEqual(next);
  },
);

test("a new form has nothing to do with the roles there are", () => {
  expect(press(undefined, roles, neverRan)).toEqual({ key: "role-other-2" });
});

test("the name of a role is taken, but not by the one that gives its place", () => {
  const named = roles.map((role) => ({ ...role, title: "Ревьюер" }));
  const problem = (sent: string | undefined, tabs: Tabs) =>
    nameProblem("Ревьюер", teamAround(sent, named, tabs));
  expect(problem(key, neverRan)).toBeNull();
  expect(problem(undefined, neverRan)).toBe("taken");
  expect(problem(key, tab("exited", 2, "spawn_failed"))).toBe("taken");
  expect(problem(key, tab("exited", 1, "exited"))).toBe("taken");
});

/** The form of a role whose agent never ran, and the core that answers its presses. */
async function form() {
  const harness = new CoreHarness();
  const client = await harness.connect();
  const draft = createRoleDraft();
  draft.opened[1](true);
  draft.key[1](key);
  draft.name[1]("Ревьюер");
  flush();
  const { action, dispose } = createRoot((leave) => ({
    dispose: leave,
    action: createAction({
      terminalClient: () => client,
      phase: () => null,
    } as unknown as CoreActions),
  }));
  /** One press with the roles the page shows at that moment. */
  const send = (all: Roles, tabs: Tabs) => {
    const next = press(draft.key[0](), all, tabs);
    const { instead } = next;
    return action.run((track) =>
      startInPlace(
        client,
        track,
        instead
          ? { roleId: instead, removed: () => draft.key[1](next.key) }
          : undefined,
        () =>
          prepareOperation("agent.start", {
            project_id: "p",
            role: { key: next.key, title: draft.name[0]() },
            client: "claude_code",
            cwd: { kind: "project" },
          }).attempt(client),
      ),
    );
  };
  const sent = () => harness.requests.map(({ op }) => op);
  const settled = async () => {
    await new Promise((resolve) => setTimeout(resolve));
    flush();
  };
  /** The core's answer to the last request that went out. */
  const answer = async (refused?: string) => {
    await settled();
    const request = harness.requests.at(-1)!;
    if (refused)
      harness.refuse(request, {
        code: refused,
        message: refused,
        retryable: false,
        admitted: false,
        details: {},
      } as Parameters<CoreHarness["refuse"]>[1]);
    else harness.reply(request, {});
    await settled();
  };
  return { action, answer, dispose, draft, harness, send, sent };
}

test("a refused removal starts nothing, and the person sees why", async () => {
  const { action, answer, dispose, draft, send, sent } = await form();
  const pressed = send(roles, neverRan);
  await answer("busy");
  expect(await pressed).toBe(false);
  expect(sent()).toEqual(["role.remove"]);
  expect((action.error() as CoreError).code).toBe("busy");
  expect(draft.key[0]()).toBe(key);
  expect(draft.name[0]()).toBe("Ревьюер");
  dispose();
});

test("without a connection nothing is removed", async () => {
  const { dispose, draft, harness, send, sent } = await form();
  harness.disconnect();
  expect(await send(roles, neverRan)).toBe(false);
  expect(sent()).toEqual([]);
  expect(draft.key[0]()).toBe(key);
  dispose();
});

test("a start refused after the removal leaves the form, and the next press only starts", async () => {
  const { answer, dispose, draft, harness, send, sent } = await form();
  const pressed = send(roles, neverRan);
  await answer();
  expect(harness.requests.at(-1)).toMatchObject({
    op: "agent.start",
    args: { role: { key: "role-other-2", title: "Ревьюер" } },
  });
  await answer("no_account");
  expect(await pressed).toBe(false);
  expect(draft.opened[0]()).toBe(true);
  expect(draft.name[0]()).toBe("Ревьюер");

  // The page may still show the old role for a moment.
  const again = send(roles, neverRan);
  await answer();
  expect(await again).toBe(true);
  expect(sent()).toEqual(["role.remove", "agent.start", "agent.start"]);
  expect(harness.requests.at(-1)).toMatchObject({
    args: { role: { key: "role-other-2" } },
  });
  dispose();
});

test("a form without its answer closes when its role has the agent, not before", () => {
  const closed: string[] = [];
  const page = createRoot((dispose) => {
    const [sent, setSent] = createSignal<string>();
    const [waits, setWaits] = createSignal(false);
    const [tabs, setTabs] = createSignal<Tabs>([]);
    closeWhenStarted(sent, {
      waits,
      roles: () => roles,
      terminals: tabs,
      close: (started) => closed.push(started),
    });
    return { dispose, setSent, setWaits, setTabs };
  });
  const see = (tabs: Tabs) => {
    page.setTabs(tabs);
    flush();
  };
  flush();
  page.setSent(key);
  page.setWaits(true);
  see(tab("starting"));
  // The core's own answer closes the form of an ordinary start.
  see(tab("running"));
  expect(closed).toEqual([]);

  // The answer was lost: the role is shown after the page has connected again.
  see([]);
  page.setWaits(false);
  see(neverRan);
  // Started from its own tab it runs without the task that stands in the form.
  see(tab("running", 2));
  expect(closed).toEqual([]);
  see(tab("running"));
  expect(closed).toEqual([key]);
  page.dispose();
});
