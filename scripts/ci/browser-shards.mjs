import { existsSync, readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

// How many shards each browser engine has in a full run. gate.yml cannot import
// this, so scripts/check-policy.mjs compares its numbers with these.
export const browserShards = { webkit: 6, chromium: 5 };

export function shardNumbers(engine) {
  return Array.from({ length: browserShards[engine] }, (_, index) =>
    String(index + 1),
  );
}

export const engineNames = { webkit: "WebKit", chromium: "Chromium" };

// The names of an engine's jobs in a full run, as GitHub lists them.
export function browserJobNames(engine) {
  return shardNumbers(engine).map(
    (shard) =>
      `Browser e2e (${engineNames[engine]}) shard ${shard}/${browserShards[engine]}`,
  );
}

// The artifact in which a shard's runner reports the tests it selected.
export function receiptName(engine, shard) {
  return `ade-shard-selection-${engine}-${shard}-of-${browserShards[engine]}`;
}

// The tag of the tests that WebKit runs only in the night run of main.
// Chromium runs them every time.
export const nightTag = "@nightly-webkit";

/**
 * What the shards of an engine had to run: at night the whole list, otherwise
 * the list without the tests that WebKit leaves to the night. Each runner names
 * those in `nightOnly`, and all of them must name the same.
 */
export function requiredShards(engine, shards, night) {
  const nightOnly = shards[0].nightOnly ?? [];
  if (engine !== "webkit" && shards.some((shard) => shard.nightOnly?.length))
    throw new Error(`${engineNames[engine]} leaves no test to the night run`);
  for (const shard of shards)
    if ((shard.nightOnly ?? []).join() !== nightOnly.join())
      throw new Error("The runners left different tests to the night run");
  const left = new Set(nightOnly);
  if (nightOnly.some((id) => !shards[0].baseline.includes(id)))
    throw new Error("The runners left unknown tests to the night run");
  return {
    nightOnly,
    shards: night
      ? shards
      : shards.map(({ baseline, selected }) => ({
          baseline: baseline.filter((id) => !left.has(id)),
          selected,
        })),
  };
}

export function verifyBrowserShards(first, ...rest) {
  const { baseline } = first;
  const expected = new Set(baseline);
  if (!expected.size || expected.size !== baseline.length)
    throw new Error("Expected a nonempty baseline with unique test IDs");
  for (const shard of rest)
    if (
      shard.baseline.length !== baseline.length ||
      baseline.some((id, index) => id !== shard.baseline[index])
    )
      throw new Error("The runners discovered different unsharded test lists");

  const seen = new Set();
  for (const { selected } of [first, ...rest]) {
    if (!selected.length) throw new Error("Empty browser shard");
    for (const id of selected) {
      if (!expected.has(id)) throw new Error(`Unexpected test ID ${id}`);
      if (seen.has(id)) throw new Error(`Duplicate test ID ${id}`);
      seen.add(id);
    }
    const inShard = new Set(selected);
    if (
      baseline
        .filter((id) => inShard.has(id))
        .some((id, index) => id !== selected[index])
    )
      throw new Error("Browser shard changed test order");
  }
  const missing = baseline.filter((id) => !seen.has(id));
  if (missing.length)
    throw new Error(`Missing test IDs: ${missing.join(", ")}`);
  return seen.size;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const directory = process.argv[2];
  // The aggregate already checked that both browser jobs were skipped as planned.
  const plan =
    process.env.GATE_JOB_PLAN && JSON.parse(process.env.GATE_JOB_PLAN);
  const receipts = Object.keys(browserShards)
    .filter((engine) => !plan?.skipped[`browser-${engine}`])
    .map((engine) => [
      engine,
      shardNumbers(engine).map((shard) => receiptName(engine, shard)),
    ]);
  if (receipts.length) {
    const expected = receipts.flatMap(([, names]) => names);
    const found = existsSync(directory) ? readdirSync(directory) : [];
    const missing = expected.filter((name) => !found.includes(name));
    if (missing.length)
      throw new Error(`Missing browser receipts: ${missing.join(", ")}`);
    const extra = found.filter((name) => !expected.includes(name));
    if (extra.length)
      throw new Error(`Unexpected browser receipts: ${extra.join(", ")}`);
  }
  for (const [engine, names] of receipts) {
    const shards = names.map((name) =>
      JSON.parse(
        readFileSync(join(directory, name, "browser-selection.json"), "utf8"),
      ),
    );
    const required = requiredShards(engine, shards, plan?.night);
    const count = verifyBrowserShards(...required.shards);
    const atNight = required.nightOnly.length;
    console.log(
      `${engine}: ${count} test IDs across ${shards.length} shards${
        atNight
          ? plan?.night
            ? `, ${atNight} of them only at night`
            : `, ${atNight} left to the night run`
          : ""
      }`,
    );
  }
}
