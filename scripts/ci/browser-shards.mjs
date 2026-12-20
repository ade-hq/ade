import { readFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";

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
  for (const browser of ["webkit", "chromium"]) {
    if (plan?.skipped[`browser-${browser}`]) continue;
    const shards = [1, 2, 3].map((shard) =>
      JSON.parse(
        readFileSync(
          join(
            directory,
            `ade-shard-selection-${browser}-${shard}`,
            "browser-selection.json",
          ),
          "utf8",
        ),
      ),
    );
    console.log(
      `${browser}: ${verifyBrowserShards(...shards)} test IDs across ${shards.length} shards`,
    );
  }
}
