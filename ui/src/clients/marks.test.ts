// ADE-23e: a client's mark is the owner's own icon when the core served one
// (core-ipc 14), else the mark ADE ships: the vendor's own file for Codex, a
// neutral letter for the rest. An image that failed to load is skipped.
import { describe, expect, it } from "vitest";
import type { Common_ClientIcon } from "../ipc/wire.generated";
import { type ClientIconId, localIconUrls, markSource } from "./marks";
import openAiBlossomBlack from "./marks/OAI_OpenAI-Blossom_Black.svg";
import openAiBlossom from "./marks/OAI_OpenAI-Blossom_White.svg";

const svg = btoa('<svg xmlns="http://www.w3.org/2000/svg"/>');
const png = btoa("\x89PNG\r\n\x1a\nfixture");

describe("client marks", () => {
  it("shows the icon the core served for its client", () => {
    const local = localIconUrls([
      { client: "claude_code", media_type: "image/svg+xml", data: svg },
      { client: "codex", media_type: "image/png", data: png },
    ]);
    expect(markSource("claude_code", local)).toEqual({
      kind: "image",
      src: `data:image/svg+xml;base64,${svg}`,
    });
    // The owner's own icon wins over a shipped vendor mark too.
    expect(markSource("codex", local)).toEqual({
      kind: "image",
      src: `data:image/png;base64,${png}`,
    });
  });

  it("falls back to the shipped mark when the core sent nothing for the client", () => {
    const local = localIconUrls([
      { client: "qwen_code", media_type: "image/svg+xml", data: svg },
    ]);
    expect(markSource("claude_code", local)).toEqual({
      kind: "neutral",
      letter: "C",
    });
    expect(markSource("codex", local)).toEqual({
      kind: "image",
      src: openAiBlossom,
    });
  });

  it("ships no vendor artwork for Anthropic, Google, Qwen, Copilot or Cursor", () => {
    const neutral: [ClientIconId, string][] = [
      ["claude_code", "C"],
      ["gemini_cli", "G"],
      ["antigravity", "A"],
      ["qwen_code", "Q"],
      ["copilot_cli", "P"],
      ["cursor", "U"],
    ];
    for (const [client, letter] of neutral)
      expect(markSource(client, {})).toEqual({ kind: "neutral", letter });
  });

  it("gives way to the shipped mark when an image fails to load", () => {
    const local = localIconUrls([
      { client: "claude_code", media_type: "image/png", data: png },
      { client: "codex", media_type: "image/png", data: png },
    ]);
    const damaged = new Set([`data:image/png;base64,${png}`]);
    expect(markSource("claude_code", local, damaged)).toEqual({
      kind: "neutral",
      letter: "C",
    });
    expect(markSource("codex", local, damaged)).toEqual({
      kind: "image",
      src: openAiBlossom,
    });
    // Even the shipped vendor mark has a letter behind it.
    damaged.add(openAiBlossom);
    expect(markSource("codex", local, damaged)).toEqual({
      kind: "neutral",
      letter: "O",
    });
  });

  it("ships OpenAI's black mark for Codex on the light theme and keeps the letter behind it", () => {
    expect(markSource("codex", {}, new Set(), "light")).toEqual({
      kind: "image",
      src: openAiBlossomBlack,
    });
    expect(markSource("codex", {}, new Set(), "dark")).toEqual({
      kind: "image",
      src: openAiBlossom,
    });
    // The owner's icon still wins, and a failed black mark falls back to the letter.
    const local = localIconUrls([
      { client: "codex", media_type: "image/png", data: png },
    ]);
    expect(markSource("codex", local, new Set(), "light")).toEqual({
      kind: "image",
      src: `data:image/png;base64,${png}`,
    });
    expect(
      markSource("codex", {}, new Set([openAiBlossomBlack]), "light"),
    ).toEqual({
      kind: "neutral",
      letter: "O",
    });
  });

  it("keeps the first icon the core sent for a client", () => {
    const icons: Common_ClientIcon[] = [
      { client: "antigravity", media_type: "image/svg+xml", data: svg },
      { client: "antigravity", media_type: "image/png", data: png },
    ];
    expect(localIconUrls(icons)).toEqual({
      antigravity: `data:image/svg+xml;base64,${svg}`,
    });
  });
});
