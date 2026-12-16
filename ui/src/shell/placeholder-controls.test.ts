import { readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "vitest";
import { showPlaceholderControls } from "./placeholder-controls";

test("placeholder notices only appear inside disabled placeholder controls", () => {
  expect(showPlaceholderControls).toBe(false);

  const src = fileURLToPath(new URL("../", import.meta.url));
  const shipped: string[] = [];
  for (const entry of readdirSync(src, {
    recursive: true,
    withFileTypes: true,
  })) {
    if (!entry.isFile() || !/\.(ts|tsx)$/.test(entry.name)) continue;
    if (entry.name.endsWith(".test.ts")) continue;
    const path = join(entry.parentPath, entry.name);
    const source = readFileSync(path, "utf8");
    const unguarded = source.replace(
      /<Show when=\{showPlaceholderControls\}>[\s\S]*?<\/Show>/g,
      "",
    );
    if (
      /\.later\s*(?:\.|\[)/.test(unguarded) ||
      /\.plan\s*(?:\.\s*demo\b|\[\s*["']demo["']\s*\])/.test(unguarded)
    )
      shipped.push(relative(src, path));
  }
  expect(shipped).toEqual([]);
});
