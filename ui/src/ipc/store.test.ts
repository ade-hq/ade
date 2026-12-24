import { flush } from "solid-js";
import { expect, it, vi } from "vitest";
import { createCoreStore } from "./store";
import { CoreHarness } from "./fake/harness";
import { fixtureCore, fixtureTerminalId, fixtureWelcome } from "./fake/core";
import { CoreClient } from "./client";
import type { Common_AccountMove } from "./wire.generated";

const epoch = fixtureWelcome.core.instance_id;
const projectId = "01a254bc-f780-7001-8001-5eed00000001";

it.each(["reconnect", "events.lagged"])(
  "applies both journal events after %s even when the response cursor is at head",
  async (recovery) => {
    const fixture = await CoreClient.connect(fixtureCore());
    const { terminals } = await fixture.request("terminal.list", {});
    fixture.close();
    const [terminal] = terminals;
    if (!terminal) throw new Error("Missing fixture terminal");
    const replayed = { ...terminal, id: projectId, title: "Replayed" };
    const store = createCoreStore({ topics: ["terminals"] });
    const core = new CoreHarness();
    const first = await core.connect();
    core.onRequest = (request) =>
      core.reply(
        request,
        { sub: 1, cursor: { epoch, ev: 10 }, snapshot: { terminals } },
        10,
      );
    await store.connect(first);
    expect(store.terminals().map(({ id }) => id)).toEqual([fixtureTerminalId]);

    const resumed = recovery === "reconnect" ? new CoreHarness() : core;
    resumed.onRequest = (request) => {
      if (request.op !== "events.subscribe") return;
      resumed.reply(request, { sub: 2, cursor: { epoch, ev: 12 } }, 12);
      resumed.frame({
        t: "evt",
        sub: 2,
        name: "terminal.added",
        ev: 11,
        data: { terminal: replayed },
      });
      resumed.frame({
        t: "evt",
        sub: 2,
        name: "terminal.removed",
        ev: 12,
        data: { terminal_id: fixtureTerminalId },
      });
    };
    if (recovery === "reconnect") {
      core.disconnect();
      await store.connect(await resumed.connect());
    } else {
      core.frame({
        t: "evt",
        sub: 1,
        name: "events.lagged",
        data: { cursor: { epoch, ev: 10 } },
      });
    }

    await vi.waitFor(() =>
      expect(resumed.requests.at(-1)?.args).toEqual({
        topics: ["terminals"],
        cursor: { epoch, ev: 10 },
      }),
    );
    expect(store.terminals().map(({ id }) => id)).toEqual([replayed.id]);
    resumed.disconnect();
  },
);

it("counts the subscriptions taken up again, since a file's growth is not in the journal", async () => {
  const store = createCoreStore({ topics: ["terminals"] });
  const core = new CoreHarness();
  const client = await core.connect();
  core.onRequest = (request) =>
    core.reply(
      request,
      { sub: 1, cursor: { epoch, ev: 10 }, snapshot: { terminals: [] } },
      10,
    );
  await store.connect(client);
  expect(store.dialogueResync()).toBe(0);

  core.onRequest = (request) => {
    if (request.op === "events.subscribe")
      core.reply(request, { sub: 2, cursor: { epoch, ev: 10 } }, 10);
  };
  core.frame({
    t: "evt",
    sub: 1,
    name: "events.lagged",
    data: { cursor: { epoch, ev: 10 } },
  });
  await vi.waitFor(() => expect(store.dialogueResync()).toBe(1));
  // A resume from the journal is not a fresh install.
  expect(store.dialogueSnapshots()).toBe(0);
  core.disconnect();
});

it("keeps the last cleanup of each project as its event tells it", async () => {
  const store = createCoreStore({ topics: ["worktrees"] });
  const core = new CoreHarness();
  const client = await core.connect();
  core.onRequest = (request) =>
    core.reply(
      request,
      { sub: 1, cursor: { epoch, ev: 10 }, snapshot: { worktrees: [] } },
      10,
    );
  await store.connect(client);
  expect(store.cleanupPasses().size).toBe(0);

  const pass = (at: string) => ({
    at,
    mode: "suggest" as const,
    removed: 0,
    freed_bytes: 0,
    removable: 1,
    kept: { waiting: 1 },
  });
  const passes = [
    pass("2026-12-24T01:00:00.000Z"),
    pass("2026-12-24T02:00:00.000Z"),
  ];
  for (const [n, last_pass] of passes.entries())
    core.frame({
      t: "evt",
      sub: 1,
      name: "worktree.cleanup.passed",
      ev: 11 + n,
      data: { project_id: projectId, last_pass },
    });
  await vi.waitFor(() =>
    expect(store.cleanupPasses().get(projectId)).toEqual(passes[1]),
  );
  expect(store.cleanupPasses().size).toBe(1);
  core.disconnect();
});

it("counts a snapshot installed after a journal expiry, which reads the files again", async () => {
  const store = createCoreStore({ topics: ["terminals"] });
  const core = new CoreHarness();
  const client = await core.connect();
  core.onRequest = (request) => {
    const attempt = core.requests.filter(
      (entry) => entry.op === "events.subscribe",
    ).length;
    if (attempt === 2) {
      core.refuse(
        request,
        {
          code: "cursor_expired",
          admitted: false,
          retryable: false,
          message: "gone",
          details: {},
        },
        10,
      );
    } else {
      core.reply(
        request,
        {
          sub: attempt,
          cursor: { epoch, ev: 10 },
          snapshot: { terminals: [] },
        },
        10,
      );
    }
  };
  await store.connect(client);
  expect(store.dialogueSnapshots()).toBe(0);
  core.frame({
    t: "evt",
    sub: 1,
    name: "events.lagged",
    data: { cursor: { epoch, ev: 10 } },
  });
  await vi.waitFor(() => expect(store.dialogueSnapshots()).toBe(1));
  expect(store.dialogueResync()).toBe(1);
  core.disconnect();
});

it("uses the lag notice cursor, fences responses, and snapshots after cursor expiry", async () => {
  const store = createCoreStore({ topics: ["projects"] });
  const core = new CoreHarness();
  const client = await core.connect();
  core.onRequest = (request) => {
    if (request.op === "events.subscribe") {
      const attempt = core.requests.filter(
        (entry) => entry.op === "events.subscribe",
      ).length;
      if (attempt === 2) {
        core.refuse(
          request,
          {
            code: "cursor_expired",
            admitted: false,
            retryable: false,
            message: "gone",
            details: {},
          },
          10,
        );
      } else {
        core.reply(
          request,
          {
            sub: attempt,
            cursor: { epoch, ev: 1 },
            snapshot: { projects: [] },
          },
          1,
        );
        // The first event can follow the response in the same carrier callback.
        core.frame({
          t: "evt",
          sub: attempt,
          name: "project.removed",
          ev: 3,
          data: { project_id: projectId },
        });
      }
    } else {
      core.reply(request, { terminals: [] }, 9);
    }
  };
  await store.connect(client);
  expect(store.status()).toBe("live");
  const fence = client.request("terminal.list", {});
  core.frame({
    t: "evt",
    sub: 1,
    name: "events.lagged",
    data: { cursor: { epoch, ev: 3 } },
  });
  await fence;
  await vi.waitFor(() =>
    expect(
      core.requests.filter(({ op }) => op === "events.subscribe"),
    ).toHaveLength(3),
  );
  const subscribe = core.requests.filter(({ op }) => op === "events.subscribe");
  expect(subscribe.map(({ args }) => args)).toEqual([
    { topics: ["projects"], snapshot: true },
    { topics: ["projects"], cursor: { epoch, ev: 3 } },
    { topics: ["projects"], snapshot: true },
  ]);
  expect(store.status()).toBe("live");

  core.disconnect();
  const resumed = new CoreHarness();
  const next = await resumed.connect();
  resumed.onRequest = (request) =>
    resumed.reply(request, { sub: 1, cursor: { epoch, ev: 3 } }, 3);
  await store.connect(next);
  expect(resumed.requests[0]?.args).toEqual({
    topics: ["projects"],
    cursor: { epoch, ev: 3 },
  });
  store.disconnect();
  next.close();
});

it("the fixture returns the requested cursor before replaying its journal and sending live events", async () => {
  const client = await CoreClient.connect(fixtureCore());
  const { cursor } = await client.request("events.subscribe", {
    topics: ["terminals"],
    snapshot: true,
  });
  const attach = () =>
    client.request("terminal.attach", { terminal_id: fixtureTerminalId });
  const { stream } = await attach();
  await client.request("terminal.detach", { stream });

  const trace = vi.fn();
  let resumedSub: number | undefined;
  const unlisten = client.onEvent((event) => {
    if (event.name === "terminal.updated" && event.sub === resumedSub)
      trace(event.ev, event.data.terminal.attached);
  });
  await client.request(
    "events.subscribe",
    { topics: ["terminals"], cursor },
    (result) => {
      resumedSub = result.sub;
      trace(result.cursor);
    },
  );
  await attach();
  expect(trace.mock.calls).toEqual([[cursor], [1, 1], [2, 0], [3, 1]]);
  unlisten();
  client.close();
});

it("keeps the last move of each role that ended, and none that still runs", async () => {
  const store = createCoreStore({ topics: ["terminals"] });
  const core = new CoreHarness();
  const client = await core.connect();
  core.onRequest = (request) =>
    core.reply(
      request,
      { sub: 1, cursor: { epoch, ev: 10 }, snapshot: { terminals: [] } },
      10,
    );
  await store.connect(client);
  const role = "01a254bc-f780-7003-8003-5eed00000005";
  const neighbour = "01a254bc-f780-7003-8003-5eed00000006";
  let ev = 10;
  const told = (
    move_id: string,
    state: Common_AccountMove["state"],
    role_id: string | null = role,
  ) => {
    const at = "2026-12-24T10:00:00.000Z";
    const move: Common_AccountMove = {
      move_id,
      terminal_id: fixtureTerminalId,
      role_id,
      client: "claude_code",
      from_account_id: "01a254bc-f780-7004-8004-5eed00000008",
      to_account_id: "01a254bc-f780-7004-8004-5eed00000009",
      trigger: "manual",
      evidence: null,
      vendor_session_id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
      state,
      outcome: null,
      lost: [],
      failure: null,
      created_at: at,
      updated_at: at,
    };
    core.frame({
      t: "evt",
      sub: 1,
      name: "account.move.updated",
      ev: ++ev,
      data: { move },
    });
  };
  // A write to a Solid signal is read once the batch is flushed.
  const seen = (role_id: string, move_id: string) =>
    vi.waitFor(() => {
      flush();
      expect(store.moveEnds().get(role_id)).toBe(move_id);
    });
  const [first, second, running, roleless, last] = [1, 2, 3, 4, 5].map(
    (n) => `01a254bc-f780-7012-8012-5eed0000000${String(n)}`,
  ) as [string, string, string, string, string];

  // The events come in order, so an end that is seen has the ones before it.
  told(running, "verifying", neighbour);
  told(running, "rolling_back", neighbour);
  told(first, "done");
  await seen(role, first);
  expect([...store.moveEnds()]).toEqual([[role, first]]);

  // A tab without a role has no plan to ask about.
  told(roleless, "done", null);
  told(second, "failed");
  await seen(role, second);
  expect([...store.moveEnds()]).toEqual([[role, second]]);

  told(last, "done", neighbour);
  await seen(neighbour, last);
  expect(store.moveEnds().get(role)).toBe(second);
  core.disconnect();
});
