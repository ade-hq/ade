import { expect, test } from "vitest";
import { defaultName, entryName, modelEntry } from "./model-entry";

const entry = (id: string, resolved?: string, name?: string) => ({
  id,
  output_micros_per_mtok: null,
  efforts: null,
  ...(resolved ? { resolved_id: resolved } : {}),
  ...(name ? { display_name: name } : {}),
});

const claude = [
  entry("sonnet", "claude-sonnet-5-6", "Sonnet"),
  entry("opus[1m]", "claude-opus-5-6[1m]", "Opus"),
  entry("claude-opus-4-1"),
];

test("an entry is named by the version behind its launch name", () => {
  expect(claude.map(entryName)).toEqual([
    "Claude Sonnet 5.6",
    "Claude Opus 5.6 (1M)",
    "Claude Opus 4.1",
  ]);
  expect(entryName(entry("opus"))).toBe("Claude Opus");
  expect(entryName(entry("fast", "vendor-7", "Fast"))).toBe("Fast");
});

test("a model is found by its own name or by the version behind it", () => {
  expect(modelEntry(claude, "sonnet")?.id).toBe("sonnet");
  expect(modelEntry(claude, "claude-sonnet-5-6")?.id).toBe("sonnet");
  expect(modelEntry(claude, "claude-sonnet-4-5")).toBeUndefined();
  for (const nothing of ["", null, undefined]) {
    expect(modelEntry(claude, nothing)).toBeUndefined();
  }
});

test("the default row names a version where the list knows it", () => {
  expect(defaultName(claude, "sonnet")).toBe("Claude Sonnet 5.6");
  expect(defaultName(claude, "haiku")).toBe("Claude Haiku");
  expect(defaultName([], "claude-haiku-5-5")).toBe("Claude Haiku 5.5");
});
