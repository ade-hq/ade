// ADE-771: a page asks the core from its effects, and what an effect throws takes
// the whole page down. So whatever the source promises, it refuses by the promise.
import { flush } from "solid-js";
import { expect, it, vi } from "vitest";
import { fixtureWelcome } from "../ipc/fake/core";
import { CoreHarness } from "../ipc/fake/harness";
import { createCoreSource } from "./core-source";
import { notConnected } from "./start-reason";

const epoch = fixtureWelcome.core.instance_id;

type Call = { name: string; threw?: string; answer?: Promise<unknown> };

const isPlain = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" &&
  value !== null &&
  Object.getPrototypeOf(value) === Object.prototype;

/**
 * Calls every function it finds under `value`, and those in what they return, so
 * that a function added to the source later is called here too.
 */
function callAll(value: unknown, name: string, calls: Call[], depth = 0) {
  if (depth > 6) return;
  if (typeof value === "function") {
    let result: unknown;
    try {
      result = (value as (...args: string[]) => unknown)("x", "x", "x");
    } catch (error) {
      calls.push({ name, threw: String(error) });
      return;
    }
    if (result instanceof Promise) {
      result.catch(() => undefined);
      calls.push({ name, answer: result });
    } else callAll(result, `${name}()`, calls, depth + 1);
  } else if (isPlain(value))
    for (const [key, part] of Object.entries(value))
      callAll(part, name ? `${name}.${key}` : key, calls, depth + 1);
}

it("throws nothing at once without a connection, whatever a page asks", async () => {
  const core = new CoreHarness();
  core.onRequest = (request) => {
    if (request.op === "core.status")
      core.reply(request, {
        core: fixtureWelcome.core,
        projects_root: "/home/owner/project",
        control: { available: true },
      });
    if (request.op === "events.subscribe")
      core.reply(request, {
        sub: 1,
        cursor: { epoch, ev: 5 },
        snapshot: { projects: [], worktrees: [], operations: [] },
      });
  };
  let dials = 0;
  const source = createCoreSource({
    connect: () =>
      (dials += 1) === 1
        ? core.connect({
            ...fixtureWelcome,
            features: [
              "accounts",
              "account_plan",
              "account_profile_recovery",
              "account_model_catalog",
              "account_model_catalog_passive",
              "agents",
              "control",
              "create_project",
            ],
          })
        : new Promise(() => undefined),
    listRepositories: async () => [],
    wait: () => Promise.resolve(),
  });
  source.start();
  try {
    await vi.waitFor(() => expect(source.core.connection().state).toBe("live"));
    // Closed by this side, as a phone's page is: the pages stay as they were.
    source.core.terminalClient()?.close();
    await vi.waitFor(() =>
      expect(source.core.connection().state).toBe("connecting"),
    );
    flush();
    expect(source.core.terminalClient()).toBeDefined();

    const calls: Call[] = [];
    callAll(source, "", calls);
    expect(calls.filter(({ threw }) => threw !== undefined)).toEqual([]);

    // Every part of the source was there to be called, and did refuse.
    const refused: string[] = [];
    await Promise.all(
      calls.map(({ name, answer }) =>
        Promise.race([
          answer,
          // Some wait for the next connection and never answer here.
          new Promise((resolve) => setTimeout(resolve, 50)),
        ]).catch((error: unknown) => {
          if (notConnected(error)) refused.push(name);
        }),
      ),
    );
    for (const part of [
      "core.search",
      "core.accounts().getPlan",
      "core.accounts().pageReads.getPlan",
      "core.accounts().passiveModelOptions()",
      "core.accounts().profileRecovery().review",
      "core.creation().plan",
      "control().actions.endSession",
      "projectCi",
    ])
      expect(refused).toContain(part);
  } finally {
    source.stop();
  }
});
