// The picker and the approval card name a model the way the vendor does; an
// id the helper does not know must stay exactly as the client gave it.
import { describe, expect, test } from "vitest";
import { modelName } from "./model-name";

describe("model names", () => {
  test("name Claude ids by family and version", () => {
    expect(modelName("claude-opus-5-5")).toBe("Claude Opus 5.5");
    expect(modelName("claude-sonnet-5-5")).toBe("Claude Sonnet 5.5");
    expect(modelName("claude-haiku-5-5")).toBe("Claude Haiku 5.5");
    expect(modelName("claude-fable-5-2")).toBe("Claude Fable 5.2");
    expect(modelName("claude-fable-5")).toBe("Claude Fable 5");
  });

  test("leave every other id as it is", () => {
    for (const id of [
      "gpt-6.2-sol",
      "gemini-3-pro",
      "qwen3-coder-plus",
      "claude-opus-5-5-20261101",
      "claude-3-opus",
      "claude-unknown-5-5",
      "Opus 5.5",
      "",
    ])
      expect(modelName(id)).toBe(id);
  });
});
