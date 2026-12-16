import { describe, expect, it } from "vitest";
import { detectOutput, onHost, webTarget } from "./detect";

describe("agent output actions", () => {
  it("copies a complete shell fence with its whitespace and no final Enter", () => {
    const command = "printf '%s' 'with spaces'\ncat <<'END'\n\tline  \nEND";
    expect(
      detectOutput("Try this:\n````bash\n" + command + "\n````\n"),
    ).toEqual([
      expect.objectContaining({
        kind: "command",
        label: "bash",
        value: command,
      }),
    ]);
  });

  it("keeps non-shell code and incomplete fences distinct", () => {
    const source = "~~~ts\nconst sample = 'hello';\n~~~\n```sh\nprintf 'part";
    expect(detectOutput(source, { truncated: true })).toEqual([
      expect.objectContaining({
        kind: "code",
        value: "const sample = 'hello';",
      }),
      expect.objectContaining({ kind: "partial", value: "printf 'part" }),
    ]);
    expect(
      detectOutput("See https://example.org/c", { truncated: true }),
    ).toEqual([]);
  });

  it("recognizes prompt candidates without stripping the prompt", () => {
    expect(detectOutput("PS C:\\src> Get-Location\n$ printf 'here'  ")).toEqual(
      [
        expect.objectContaining({
          kind: "text",
          value: "PS C:\\src> Get-Location",
        }),
        expect.objectContaining({ kind: "text", value: "$ printf 'here'  " }),
      ],
    );
  });

  it("locates links and explicit paths with their location suffix", () => {
    const source =
      '([API](https://example.org/a(b)?q=1!)), https://example.org/a(b). Open `./src/file.ts:7:2` or "C:\\My Project\\index.ts":3.';
    expect(
      detectOutput(source).map(({ kind, label, value }) => ({
        kind,
        label,
        value,
      })),
    ).toEqual([
      { kind: "link", label: "API", value: "https://example.org/a(b)?q=1!" },
      { kind: "link", label: undefined, value: "https://example.org/a(b)" },
      { kind: "path", label: undefined, value: "./src/file.ts:7:2" },
      { kind: "path", label: undefined, value: "C:\\My Project\\index.ts:3" },
    ]);
  });

  it("distinguishes qualified paths from slash-separated prose", () => {
    expect(
      detectOutput(
        "and/or TCP/IP client/server 24/7 1/2 16/12/2026 I/O ru/en 3/4 km/h " +
          "390/1024 Chromium/WebKit APPROVE/CHANGES HTTP/2.0",
      ),
    ).toEqual([]);
    expect(
      detectOutput(
        "src/main.rs:20:4 src/bin/app ~/notes ./tools ../scripts /etc/hosts " +
          "src\\build.ps1:2:3 index.ts:5 README/.env",
      ).map(({ kind, value }) => [kind, value]),
    ).toEqual([
      ["path", "src/main.rs:20:4"],
      ["path", "src/bin/app"],
      ["path", "~/notes"],
      ["path", "./tools"],
      ["path", "../scripts"],
      ["path", "/etc/hosts"],
      ["path", "src\\build.ps1:2:3"],
      ["path", "index.ts:5"],
      ["path", "README/.env"],
    ]);
  });

  it("does not reinterpret an OSC 8 label that looks like a different URL", () => {
    const label = "https://label.example/";
    const target = "https://destination.example/guide";
    expect(
      detectOutput(label + " ./notes.md", {
        terminal: true,
        links: [{ start: 0, end: label.length, target }],
      }),
    ).toEqual([
      expect.objectContaining({ kind: "link", label, value: target }),
      expect.objectContaining({ kind: "path", value: "./notes.md" }),
    ]);
  });

  it("opens HTTP(S) only and recognizes canonical loopback hosts", () => {
    for (const value of [
      "file:///etc/hosts",
      "javascript:confirm(1)",
      "https://name@example.org/",
      "https://@example.org/",
      "https:///example.org/",
      "https://example.org/\tfile",
      "https://example.org/\u202efile",
      "https://example.org\\file",
    ]) {
      expect(webTarget(value), value).toBeUndefined();
    }
    for (const value of [
      "http://127.1/",
      "http://[::1]:4500/",
      "http://dev.localhost./",
    ]) {
      const url = webTarget(value);
      expect(url && onHost(url), value).toBe(true);
    }
    const url = webTarget("http://127.example.org/");
    expect(url && onHost(url)).toBe(false);
  });
});
