import { createRoot, flush } from "solid-js";
import { expect, it, vi } from "vitest";
import { createCoreSource } from "../data/core-source";
import { fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness, type Request } from "../ipc/fake/harness";
import type { Args } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
} from "../ipc/wire.generated";
import { createStarts, readStarts, startLine } from "./StartAccounts";

const at = "2026-12-01T00:00:00Z";
const project = "01a254bc-f780-7001-8001-000000000001";
const clients = ["codex", "claude_code"] as const;

function account(client: Common_AccountClient): Common_Account {
  return {
    id:
      client === "codex"
        ? "01a254bc-f780-7001-8001-000000000002"
        : "01a254bc-f780-7001-8001-000000000003",
    client,
    label: client === "codex" ? "Earlier payer" : "Other account",
    kind: "subscription",
    overage: "none",
    home: {
      path: "/accounts/test",
      canonical_path: "/accounts/test",
      location: "ade",
      origin: "created",
      state: "ok",
    },
    is_default: true,
    sign_in: {
      state: "signed_in",
      source: "vendor_status",
      method: null,
      identity: null,
      plan: null,
      expires_at: null,
      checked_at: at,
    },
    limits: null,
    projection: "none",
    created_at: at,
    updated_at: at,
  };
}

async function withStartList(
  shownClients: readonly Common_AccountClient[],
  autoAnswer: boolean,
  use: (fixture: {
    requests: () => readonly Request[];
    update: (value: Common_Account) => void;
    usage: (value: Common_Account) => void;
    answer: (request: Request, value: Common_Account) => void;
    caption: (client: Common_AccountClient) => string;
    ready: () => boolean;
    readAgain: (client: Common_AccountClient) => ReturnType<typeof readStarts>;
  }) => Promise<void>,
) {
  vi.stubGlobal("window", new EventTarget());
  const core = new CoreHarness();
  const accounts = new Map<Common_AccountClient, Common_Account>(
    clients.map((client) => [client, account(client)]),
  );
  const coreInfo = fixtureWelcome.core;
  let ev = 5;
  const answer = (request: Request, value: Common_Account) =>
    core.reply(
      request,
      {
        account: value,
        binding: {
          client: value.client,
          account_id: value.id,
          resolved_by: "client_default",
        },
      },
      ev,
    );
  core.onRequest = (request) => {
    if (request.op === "core.status") core.reply(request, { core: coreInfo });
    if (request.op === "events.subscribe") {
      core.reply(
        request,
        {
          sub: 1,
          cursor: { epoch: coreInfo.instance_id, ev },
          snapshot: { projects: [], accounts: [...accounts.values()] },
        },
        ev,
      );
    }
    if (autoAnswer && request.op === "account.resolve") {
      const current = accounts.get(
        (request.args as Args<"account.resolve">).client,
      );
      if (!current) throw new Error("No test account for this request");
      answer(request, current);
    }
  };
  const source = createCoreSource({
    connect: () =>
      core.connect({ ...fixtureWelcome, features: ["accounts", "usage"] }),
    listRepositories: async () => [],
  });
  source.start();
  try {
    await source.listProjects();
    const actions = source.core.accounts();
    if (!actions) throw new Error("Account actions did not come up");
    await createRoot(async (dispose) => {
      const starts = createStarts(
        () => actions,
        () => project,
        shownClients,
        () => true,
      );
      try {
        await use({
          requests: () =>
            core.requests.filter((request) => request.op === "account.resolve"),
          update(value) {
            if (value.client === "codex" || value.client === "claude_code")
              accounts.set(value.client, value);
            core.frame({
              t: "evt",
              sub: 1,
              ev: ++ev,
              name: "account.updated",
              data: { account: value },
            });
          },
          usage(value) {
            core.frame({
              t: "evt",
              sub: 1,
              ev: ++ev,
              name: "usage.changed",
              data: {
                project_id: project,
                first_hour: at,
                last_hour: at,
                account_ids: [value.id],
              },
            });
          },
          answer,
          caption(client) {
            const row = starts.starts()?.find((item) => item.client === client);
            return row ? startLine(row.client, row.start) : "";
          },
          ready: () => starts.starts() !== null,
          readAgain: (client) => readStarts(actions, project, [client]),
        });
      } finally {
        dispose();
      }
    });
  } finally {
    source.stop();
    vi.unstubAllGlobals();
  }
}

async function pageTurn() {
  flush();
  await new Promise<void>((resolve) => setTimeout(resolve, 0));
  flush();
}

it("refreshes only the start-list client whose account decision changed", async () => {
  await withStartList(clients, true, async ({ requests, update, caption }) => {
    const counts = () =>
      clients.map(
        (client) =>
          requests().filter(
            ({ args }) => (args as Args<"account.resolve">).client === client,
          ).length,
      );
    await vi.waitFor(() => expect(caption("codex")).toContain("Earlier payer"));
    const opened = counts();
    update({ ...account("codex"), overage: "possible" });
    await pageTurn();
    const payerChanged = counts();
    const other = account("claude_code");
    update({ ...other, sign_in: { ...other.sign_in, state: "signed_out" } });
    await pageTurn();
    const otherClientChanged = counts();
    update({
      ...account("codex"),
      overage: "possible",
      label: "Renamed payer",
    });
    await pageTurn();
    const labelOnly = counts();

    console.log("Start-list requests in codex, claude_code order", {
      opened,
      payerChanged,
      otherClientChanged,
      labelOnly,
    });
    expect([opened, payerChanged, otherClientChanged, labelOnly]).toEqual([
      [1, 1],
      [2, 1],
      [2, 2],
      [2, 2],
    ]);
  });
});

it("keeps the old payer out of the start list and asks once after a change", async () => {
  await withStartList(["codex"], false, async (scene) => {
    await vi.waitFor(() => expect(scene.requests()).toHaveLength(1));
    const before = scene.requests()[0]!;
    const current = {
      ...account("codex"),
      label: "Current payer",
      overage: "possible",
    } as const;
    scene.update(current);
    const afterEvent = scene.readAgain("codex");
    await pageTurn();
    const whileHeld = scene.requests().length;

    scene.answer(before, account("codex"));
    await pageTurn();
    const captionWhileWaiting = scene.caption("codex");
    console.log("Start-list payer update", {
      whileHeld,
      afterOldReply: scene.requests().length,
      captionWhileWaiting,
    });
    // Even relabeling the obsolete account would still show an old decision.
    expect(captionWhileWaiting).toBe("");
    expect(whileHeld).toBe(1);
    await vi.waitFor(() => expect(scene.requests()).toHaveLength(2));
    scene.answer(scene.requests()[1]!, current);
    expect(await afterEvent).toMatchObject([
      { start: { kind: "account", label: "Current payer" } },
    ]);
    await vi.waitFor(() =>
      expect(scene.caption("codex")).toContain("Current payer"),
    );
    expect(scene.requests()).toHaveLength(2);
  });
});

it("keeps the displayed decision and skips all three usage updates", async () => {
  await withStartList(clients, true, async (scene) => {
    await vi.waitFor(() =>
      expect(scene.caption("codex")).toContain("Earlier payer"),
    );
    for (let event = 0; event < 3; event++) {
      scene.usage(account("codex"));
      await pageTurn();
      expect(scene.requests()).toHaveLength(2);
      expect(scene.caption("codex")).toContain("Earlier payer");
    }
  });
});

it("keeps the current caption while the focus refresh is held", async () => {
  await withStartList(["codex"], false, async (scene) => {
    await vi.waitFor(() => expect(scene.requests()).toHaveLength(1));
    const earlier = account("codex");
    scene.answer(scene.requests()[0]!, earlier);
    await vi.waitFor(() =>
      expect(scene.caption("codex")).toContain(earlier.label),
    );
    window.dispatchEvent(new Event("focus"));
    await vi.waitFor(() => expect(scene.requests()).toHaveLength(2));
    expect(scene.caption("codex")).toContain(earlier.label);

    const current = {
      ...earlier,
      id: "01a254bc-f780-7001-8001-000000000004",
      label: "Current payer",
    };
    scene.answer(scene.requests()[1]!, current);
    await vi.waitFor(() =>
      expect(scene.caption("codex")).toContain(current.label),
    );
  });
});

it("keeps the list pending until both clients answer", async () => {
  await withStartList(clients, false, async (scene) => {
    const requestFor = (client: Common_AccountClient) =>
      scene
        .requests()
        .find(
          ({ args }) => (args as Args<"account.resolve">).client === client,
        )!;
    await vi.waitFor(() => expect(scene.requests()).toHaveLength(2));
    scene.answer(requestFor("codex"), account("codex"));
    await pageTurn();
    expect(scene.ready()).toBe(false);
    scene.answer(requestFor("claude_code"), account("claude_code"));
    await vi.waitFor(() => expect(scene.ready()).toBe(true));
  });
});

it("asks once more for the palette if its first answer is obsolete", async () => {
  await withStartList([], false, async (scene) => {
    const result = scene.readAgain("codex");
    await vi.waitFor(() => expect(scene.requests()).toHaveLength(1));
    const earlier = account("codex");
    const current = {
      ...earlier,
      label: "Current payer",
      overage: "possible",
    } as const;
    scene.update(current);
    scene.answer(scene.requests()[0]!, earlier);
    await vi.waitFor(() => expect(scene.requests()).toHaveLength(2));
    scene.answer(scene.requests()[1]!, current);
    expect(await result).toMatchObject([
      { start: { kind: "account", label: current.label } },
    ]);
    expect(scene.requests()).toHaveLength(2);
  });
});
