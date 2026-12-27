import assert from "node:assert/strict";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { checkCoreAfterAppExit } from "../macos-launch-exit.mjs";

function files(t, record) {
  const directory = mkdtempSync(join(tmpdir(), "ade-macos-launch-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const instanceFile = join(directory, "core.instance");
  if (record) writeFileSync(instanceFile, JSON.stringify(record));
  return { instanceFile, coreLog: join(directory, "core.log") };
}

const stopping = { process: { pid: 42 }, phase: "Stopping" };
const quitStarted = Date.parse("2026-01-01T00:00:01Z");

async function exitWithinTenSeconds(message, bound, ended) {
  assert.equal(message, "the core stayed after the app");
  assert.equal(bound, 10_000);
  assert.equal(await ended(), false);
  assert.equal(await ended(), true);
}

test("a core still alive with an unready record fails after the app exits", async (t) => {
  let listings = 0;
  await assert.rejects(
    checkCoreAfterAppExit({
      ...files(t, stopping),
      quitStarted,
      listCore: () => {
        listings += 1;
        return [42];
      },
      until: () => assert.fail("the core has not shown that shutdown is ready"),
    }),
    { message: "the app ended before its core" },
  );
  assert.equal(listings, 1);
});

test("an unready core fails even if a later listing would show it gone", async (t) => {
  const listings = [[42], []];
  await assert.rejects(
    checkCoreAfterAppExit({
      ...files(t, stopping),
      quitStarted,
      listCore: () => listings.shift(),
      until: () => assert.fail("the core has not shown that shutdown is ready"),
    }),
    { message: "the app ended before its core" },
  );
  assert.deepEqual(listings, [[]]);
});

test("shutdown readiness gives the core ten seconds to exit by itself", async (t) => {
  const listings = [[42], [42], []];
  await checkCoreAfterAppExit({
    ...files(t, { ...stopping, shutdown_ready: {} }),
    quitStarted,
    listCore: () => listings.shift(),
    until: exitWithinTenSeconds,
  });
  assert.equal(listings.length, 0);
});

test("a core whose record is gone can log a clean stop as it exits", async (t) => {
  const paths = files(t);
  const listings = [[42], [42], []];
  await checkCoreAfterAppExit({
    ...paths,
    quitStarted,
    listCore: () => {
      const pids = listings.shift();
      if (!pids.length) {
        writeFileSync(
          paths.coreLog,
          "2026-01-01T00:00:02.123456Z  INFO ade_core: core stopped version=build\n",
        );
      }
      return pids;
    },
    until: exitWithinTenSeconds,
  });
  assert.equal(listings.length, 0);
});

for (const [state, output] of [
  ["no stop line", ""],
  [
    "a stop from an earlier run",
    "2026-01-01T00:00:00Z  INFO ade_core: core stopped version=build\n",
  ],
  [
    "an error exit",
    "2026-01-01T00:00:02Z ERROR ade_core: core stopped version=build exit_status=1\n",
  ],
]) {
  test(`a core whose record is gone fails with ${state}`, async (t) => {
    const paths = files(t);
    writeFileSync(paths.coreLog, output);
    const listings = [[42], [42], []];
    await assert.rejects(
      checkCoreAfterAppExit({
        ...paths,
        quitStarted,
        listCore: () => listings.shift(),
        until: exitWithinTenSeconds,
      }),
      { message: "the core did not log an orderly stop after the app" },
    );
    assert.equal(listings.length, 0);
  });
}
