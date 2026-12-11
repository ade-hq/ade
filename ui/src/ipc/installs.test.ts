// ADE-90 B4: the cached install of a client follows the core, within one core instance by
// freshness and across instances by being dropped.
import { expect, it, vi } from "vitest";
import { CoreHarness } from "./fake/harness";
import { fixtureWelcome } from "./fake/core";
import { replacesInstall } from "./installs";
import { createCoreStore } from "./store";
import type { Common_AccountInstall } from "./wire.generated";

const first = "01a254bc-f780-7006-8006-82000000006a";
const second = "01a254bc-f780-7006-8006-82000000007b";
const epoch = fixtureWelcome.core.instance_id;

// A write to a Solid signal is visible to readers once the batch is flushed.
const settled = () => new Promise<void>((done) => setTimeout(done, 0));

function install(patch: Partial<Common_AccountInstall>): Common_AccountInstall {
  return {
    install_id: first,
    client: "qwen_code",
    state: "running",
    script_sha256: null,
    exit_code: null,
    output: "",
    output_truncated: false,
    failure: null,
    failure_detail: null,
    program: null,
    version: null,
    started_at: "2026-12-11T04:00:00.000Z",
    finished_at: null,
    ...patch,
  };
}

it("takes a later stage, more output, or a later install, and never the reverse", () => {
  const running = install({ state: "running", output: "a\n" });
  const done = install({ state: "succeeded", exit_code: 0, output: "a\nb\n" });
  expect(replacesInstall(running, undefined)).toBe(true);
  // A missed end of the same install: the answer is further along.
  expect(replacesInstall(done, running)).toBe(true);
  // An answer older than what an event already showed.
  expect(replacesInstall(running, done)).toBe(false);
  expect(replacesInstall(install({ state: "downloading" }), running)).toBe(
    false,
  );
  // The same stage: the longer output wins, the same record is harmless.
  expect(
    replacesInstall(install({ output: "a\nb\n" }), install({ output: "a\n" })),
  ).toBe(true);
  expect(
    replacesInstall(install({ output: "a\n" }), install({ output: "a\nb\n" })),
  ).toBe(false);
  expect(replacesInstall(running, running)).toBe(true);
  // A later install replaces an earlier one whatever its stage; an earlier one never does.
  expect(
    replacesInstall(
      install({ install_id: second, state: "downloading" }),
      done,
    ),
  ).toBe(true);
  expect(replacesInstall(done, install({ install_id: second }))).toBe(false);
});

it("drops cached installs when a new core instance starts the picture over", async () => {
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
        snapshot: { projects: [], accounts: [] },
      },
      1,
    );
  await store.connect(client);
  await settled();
  const startedWith = store.installsEpoch();

  // An event shows the install running, then a read brings its end that no event carried.
  core.frame({
    t: "evt",
    sub: 1,
    name: "account.install.updated",
    ev: 2,
    data: { install: install({ state: "running", output: "a\n" }) },
  });
  await vi.waitFor(() =>
    expect(store.installs().get("qwen_code")?.state).toBe("running"),
  );
  store.rememberInstall(
    install({ state: "failed", failure: "exit_nonzero", exit_code: 1 }),
  );
  await settled();
  expect(store.installs().get("qwen_code")?.state).toBe("failed");
  // An older answer does not bring the running state back.
  store.rememberInstall(install({ state: "running" }));
  await settled();
  expect(store.installs().get("qwen_code")?.state).toBe("failed");

  // The core restarted: another instance, a snapshot, and no install is remembered.
  core.disconnect();
  const restarted = new CoreHarness();
  const next = await restarted.connect({
    ...fixtureWelcome,
    features: ["accounts"],
    core: {
      ...fixtureWelcome.core,
      instance_id: "01a254bc-f780-7000-8000-000000000999",
    },
  });
  restarted.onRequest = (request) =>
    restarted.reply(
      request,
      {
        sub: 1,
        cursor: { epoch: "01a254bc-f780-7000-8000-000000000999", ev: 1 },
        snapshot: { projects: [], accounts: [] },
      },
      1,
    );
  await store.connect(next);
  await settled();
  expect(store.installs().size).toBe(0);
  expect(store.installsEpoch()).toBeGreaterThan(startedWith);

  // A read that finds nothing forgets what a view still held.
  store.rememberInstall(install({ state: "running" }));
  await settled();
  expect(store.installs().has("qwen_code")).toBe(true);
  store.forgetInstall("qwen_code");
  await settled();
  expect(store.installs().has("qwen_code")).toBe(false);
  store.disconnect();
  next.close();
});
