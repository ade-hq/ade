// The display label uses the vendor's name and preserves unrecognized IDs.
import { describe, expect, test } from "vitest";
import { modelName, resolveClaudeAlias } from "./model-name";

describe("model names", () => {
  test("name Claude ids by family and version", () => {
    expect(modelName("claude-opus-5-5")).toBe("Claude Opus 5.5");
    expect(modelName("claude-sonnet-5-5")).toBe("Claude Sonnet 5.5");
    expect(modelName("claude-haiku-5-5")).toBe("Claude Haiku 5.5");
    expect(modelName("claude-fable-5-2")).toBe("Claude Fable 5.2");
    expect(modelName("claude-fable-5")).toBe("Claude Fable 5");
  });

  test.each([
    ["claude-opus-4-8", "Claude Opus 4.8"],
    ["claude-opus-5-5-20261101", "Claude Opus 5.5"],
    ["claude-haiku-5-20261101", "Claude Haiku 5"],
    ["claude-sonnet-5-5[1m]", "Claude Sonnet 5.5 (1M)"],
    ["opus", "Claude Opus"],
    ["sonnet", "Claude Sonnet"],
    ["haiku", "Claude Haiku"],
    ["opus[1m]", "Claude Opus (1M)"],
    ["opusplan[1m]", "Claude Opus Plan (1M)"],
    ["gpt-6.2-sol", "GPT-6.2 Sol"],
    ["gpt-6.3-astra", "GPT-6.3 Astra"],
    ["gpt-5.2-codex", "GPT-5.2-Codex"],
    ["gpt-5.2-2025-12-11", "GPT-5.2"],
    ["qwen3-coder-plus", "Qwen3-Coder-Plus"],
    ["qwen3-coder-flash", "Qwen3-Coder-Flash"],
    ["qwen3.7-plus", "Qwen3.7-Plus"],
    ["gemini-3-pro", "Gemini 3 Pro"],
    ["gemini-3.1-pro", "Gemini 3.1 Pro"],
    ["gemini-3.1-pro-low", "Gemini 3.1 Pro (Low)"],
    ["gemini-3.1-pro-medium", "Gemini 3.1 Pro (Medium)"],
    ["gemini-3.1-pro-high", "Gemini 3.1 Pro (High)"],
    ["gemini-3.1-pro-preview", "Gemini 3.1 Pro Preview"],
    ["gemini-3.8-flash", "Gemini 3.8 Flash"],
    ["gemini-4-carbon", "Gemini 4 Carbon"],
    ["gemini-4-hydrogen", "Gemini 4 Hydrogen"],
    ["gemini-4-neon", "Gemini 4 Neon"],
  ])("names %s as %s", (id, label) => {
    expect(modelName(id)).toBe(label);
  });

  test("leave every other id as it is", () => {
    for (const id of [
      "default",
      "gpt-6.2-private",
      "provider/claude-opus-4-8",
      "gemini-3-custom",
      "qwen3-coder-custom",
      "claude-3-opus",
      "claude-unknown-5-5",
      "Opus 5.5",
      "",
    ])
      expect(modelName(id)).toBe(id);
  });
});

test("a Claude alias selects the newest listed row for its family and context", () => {
  const models = [
    "claude-opus-5-4",
    "claude-opus-5-5-20261101",
    "claude-sonnet-6",
    "claude-opus-6[1m]",
    "claude-opus-5-5-20261201",
  ];
  expect(resolveClaudeAlias("opus", models)?.id).toBe(
    "claude-opus-5-5-20261201",
  );
  expect(resolveClaudeAlias("claude-opus[1m]", models)?.id).toBe(
    "claude-opus-6[1m]",
  );
  expect(resolveClaudeAlias("opusplan", models)).toBeUndefined();
  expect(resolveClaudeAlias("haiku", models)).toBeUndefined();
});
