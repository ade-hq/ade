import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";

const path = "ui/src/overview/models-placement.ts";
const source = readFileSync(path, "utf8");
const inventory = "  return () => decision()?.inventory;";
const folded =
  "  const paired = windows.slice(0, count).filter((length) => length >= 2).length;";
const index = source.indexOf(folded);
assert.ok(
  source.includes(inventory) && index >= 0,
  "Missing reviewed placement rules",
);

writeFileSync(
  path,
  source.slice(0, index).replace(
    inventory,
    `  return () => {
    const live = preview();
    return typeof live === "object" ? live.inventory : decision()?.inventory;
  };`,
  ) +
    `  const visible = windows.slice(0, count);
  const quotaRows = visible.filter((length) => length > 0).length;
  if (
    quotaRows > idlePreview + 1 ||
    (quotaRows > idlePreview && active >= idlePreview && count > active)
  )
    return "wide";
  if (
    count === idlePreview &&
    active === idlePreview &&
    windows.length > count &&
    visible.every((length) => length >= 2)
  )
    return "narrow";
  return undefined;
}
`,
);
