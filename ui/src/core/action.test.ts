// ADE-658: how long an action says that there is no connection. A request that
// was never sent says so until there is one again. What had gone out may have
// been done, and its line stays, unless the page shows the outcome (ADE-671).
import { createRoot, createSignal, flush } from "solid-js";
import { expect, test, vi } from "vitest";
import type { CoreActions, CoreConnection } from "../data/projects-source";
import { CoreError, deferred, type CoreClient } from "../ipc/client";
import { CoreHarness } from "../ipc/fake/harness";
import { strings } from "../strings";
import { createAction } from "./action";
import { describeError } from "./errors";

/** How a connection ends: this side closes it, or its socket does. */
const ends = [
  ["this side closes", (_: CoreHarness, own: CoreClient) => own.close()],
  ["the socket ends", (core: CoreHarness) => core.disconnect()],
] as const;

async function setup() {
  const core = new CoreHarness();
  const first = await core.connect();
  const next = await new CoreHarness().connect();
  return {
    core,
    first,
    next,
    ...createRoot((dispose) => {
      const [client, setClient] = createSignal<CoreClient | undefined>(first);
      const [connection, setConnection] = createSignal<CoreConnection>({
        state: "connecting",
        last: null,
      });
      const source = { terminalClient: client, phase: () => null, connection };
      return {
        dispose,
        action: createAction(source as unknown as CoreActions),
        show(shown: CoreClient | undefined) {
          setClient(() => shown);
          flush();
        },
        connects(state: "connecting" | "live") {
          setConnection(state === "live" ? { state } : { state, last: null });
          flush();
        },
      };
    }),
  };
}

test.each(ends)(
  "a press after %s says so until there is a connection again",
  async (_, end) => {
    const { core, first, next, action, show, dispose } = await setup();
    end(core, first);
    await action.run(() => first.request("core.status", {}));
    flush();
    const said = {
      text: strings.core.errors.not_connected,
      detail: null,
    };
    expect(describeError(action.error())).toEqual(said);
    show(undefined);
    expect(describeError(action.error())).toEqual(said);
    show(next);
    expect(action.error()).toBeNull();
    dispose();
  },
);

test("a press refused while the connection was in doubt says so until that connection proves to live (ADE-676)", async () => {
  const { core, first, action, connects, dispose } = await setup();
  first.hold(true);
  await action.run(() =>
    first.request("settings.set", { id: "language", value: "en" }),
  );
  flush();
  expect(describeError(action.error())?.text).toBe(
    strings.core.errors.not_connected,
  );
  first.hold(false);
  connects("live");
  expect(action.error()).toBeNull();
  expect(core.requests, "nothing was sent").toHaveLength(0);
  dispose();
});

test("a press refused by a connection that breaks in that moment keeps its line (ADE-676)", async () => {
  const { first, next, action, show, connects, dispose } = await setup();
  connects("live");
  first.close();
  await action.run(() => first.request("core.status", {}));
  flush();
  const said = () => describeError(action.error())?.text;
  expect(said(), "the page still calls it live").toBe(
    strings.core.errors.not_connected,
  );
  connects("connecting");
  expect(said()).toBe(strings.core.errors.not_connected);
  show(next);
  expect(action.error()).toBeNull();
  dispose();
});

test("nor does it say so when it fails after the next connection has come", async () => {
  const { first, next, action, show, dispose } = await setup();
  const asks = deferred<void>();
  const run = action.run(async () => {
    await asks.promise;
    await first.request("core.status", {});
  });
  first.close();
  show(next);
  asks.resolve();
  expect(await run).toBe(false);
  flush();
  expect(action.error()).toBeNull();
  dispose();
});

test.each(ends)(
  "a request on its way when %s keeps its line",
  async (_, end) => {
    const { core, first, next, action, show, dispose } = await setup();
    const run = action.run(() => first.request("core.status", {}));
    await vi.waitFor(() => expect(core.requests).toHaveLength(1));
    end(core, first);
    expect(await run).toBe(false);
    show(undefined);
    show(next);
    expect(describeError(action.error())).toEqual({
      text: strings.core.errors.request_cut,
      detail: null,
    });
    dispose();
  },
);

test.each(ends)(
  "a request on its way when %s says so until the next connection where the page shows the outcome",
  async (_, end) => {
    const { core, first, next, action, show, dispose } = await setup();
    const run = action.run(() => first.request("core.status", {}), "shown");
    await vi.waitFor(() => expect(core.requests).toHaveLength(1));
    end(core, first);
    expect(await run).toBe(false);
    show(undefined);
    expect(describeError(action.error())).toEqual({
      text: strings.core.errors.request_cut,
      detail: null,
    });
    show(next);
    expect(action.error()).toBeNull();
    dispose();
  },
);

test("a refusal by the core stays there too", async () => {
  const { next, action, show, dispose } = await setup();
  const refusal = new CoreError({
    code: "conflict",
    message: "refused",
    retryable: false,
    admitted: false,
    details: {},
  });
  await action.run(() => Promise.reject(refusal), "shown");
  show(undefined);
  show(next);
  expect(action.error()).toBe(refusal);
  dispose();
});
