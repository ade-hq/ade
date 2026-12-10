// ADE-23e: a client's mark is the owner's own icon when the core served one
// (core-ipc 14), else the mark ADE ships: the vendor's own file for Codex,
// Copilot and Cursor, a neutral letter for the rest.
import { describe, expect, it } from "vitest";
import type { Common_ClientIcon } from "../ipc/wire.generated";
import { type ClientIconId, localIconUrls, markSource } from "./marks";
import cursorCube from "./marks/CUBE_2D_DARK.svg";
import githubInvertocat from "./marks/GitHub_Invertocat_White.svg";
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
    expect(markSource("copilot_cli", {})).toEqual({
      kind: "image",
      src: githubInvertocat,
    });
    expect(markSource("cursor", {})).toEqual({
      kind: "image",
      src: cursorCube,
    });
  });

  it("ships no vendor artwork for Anthropic, Google or Qwen", () => {
    const neutral: [ClientIconId, string][] = [
      ["claude_code", "C"],
      ["gemini_cli", "G"],
      ["antigravity", "A"],
      ["qwen_code", "Q"],
    ];
    for (const [client, letter] of neutral)
      expect(markSource(client, {})).toEqual({ kind: "neutral", letter });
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
