import type { MarkedToken, Tokens } from "marked";
import { describe, expect, it } from "vitest";
import { webTarget } from "./detect";
import { codeAction, known, parseMarkdown, tokenLink } from "./markdown-tokens";

/** Every token of the text, the ones inside others too. */
function all(tokens: MarkedToken[]): MarkedToken[] {
  return tokens.flatMap((token) => {
    if (token.type === "list")
      return [token, ...token.items.flatMap((item) => all(known(item.tokens)))];
    if (token.type === "table")
      return [
        token,
        ...[token.header, ...token.rows]
          .flat()
          .flatMap((cell) => all(known(cell.tokens))),
      ];
    return "tokens" in token ? [token, ...all(known(token.tokens))] : [token];
  });
}

function code(body: string, truncated = false) {
  return all(parseMarkdown(body, truncated))
    .filter((token): token is Tokens.Code => token.type === "code")
    .map(codeAction)
    .map(({ kind, label, value }) => ({ kind, label, value }));
}

/** The labels and targets a reader can open. */
function links(body: string, truncated = false) {
  return all(parseMarkdown(body, truncated))
    .filter((token): token is Tokens.Link => token.type === "link")
    .map(tokenLink)
    .filter(({ value }) => webTarget(value))
    .map(({ label, value }) => [label, value]);
}

const indent = (text: string, by: string) => text.replace(/^(?=.)/gm, () => by);

describe("an agent's Markdown", () => {
  const makefile = "all:\n\tcc\t-o x  \n\t\tdeep\n\n  two spaces\n\t end";
  const fenced = "```make\n" + makefile + "\n```";

  it("copies code with the tabs and line breaks it was written with", () => {
    const quoted = (text: string, by: string) =>
      indent(text, by).replaceAll("\n\n", `\n${by.trimEnd()}\n`);
    for (const [place, body] of [
      ["alone", fenced],
      ["in a list", `- one\n\n${indent(fenced, "  ")}`],
      ["in a nested list", `- one\n  - two\n\n${indent(fenced, "    ")}`],
      [
        "three lists deep",
        `1. one\n   - two\n     - three\n${indent(fenced, "       ")}`,
      ],
      ["in a list with a tab", `-\tone\n\n${indent(fenced, "\t")}`],
      ["in a quote", quoted(fenced, "> ")],
      ["in a list in a quote", `> - one\n${quoted(fenced, ">   ")}`],
      [
        "in a nested list in a quote",
        `> - 1\n>   - 2\n${quoted(fenced, ">     ")}`,
      ],
      ["in a quote in a list", `- one\n${quoted(fenced, "  > ")}`],
    ] as const)
      expect(code(body), place).toEqual([
        { kind: "code", label: "make", value: makefile },
      ]);
  });

  it("takes code from its own block, not from a lookalike before it", () => {
    const spaces = "```make\nall:\n    cc x\n```";
    const tabs = "```make\nall:\n\tcc x\n```";
    for (const before of [
      `<pre>\n${spaces}\n</pre>`,
      `\`\`\`\`md\n${spaces}\n\`\`\`\``,
    ])
      expect(code(`${before}\n\n${tabs}`).at(-1), before).toEqual({
        kind: "code",
        label: "make",
        value: "all:\n\tcc x",
      });
  });

  it("copies code whose quote marks have a space on some lines only", () => {
    for (const [body, value] of [
      [">```text\n> one\n>two\n>```", "one\ntwo"],
      [">```text\r\n> one\r\n>two\r\n>```", "one\r\ntwo"],
      [">```text\n> \tone\n>two\n>```", "\tone\ntwo"],
      ["> ```text\r\n>one\r\n> \ttwo\r\n> ```", "one\r\n\ttwo"],
    ] as const)
      expect(code(body), JSON.stringify(body)).toEqual([
        { kind: "code", label: "text", value },
      ]);
  });

  it("keeps CRLF line breaks inside the code and none at its end", () => {
    const windows = (text: string) => text.replaceAll("\n", "\r\n");
    expect(code(windows(`Run:\n${fenced}\nand look.`))).toEqual([
      { kind: "code", label: "make", value: windows(makefile) },
    ]);
    expect(
      code(windows(`- one\n  - two\n\n${indent(fenced, "    ")}`))[0]?.value,
    ).toBe(windows(makefile));
    expect(code("```\r\na\r\n\r\n```\r\n")[0]?.value).toBe("a\r\n");
  });

  it("tells shell, other and unfinished blocks apart", () => {
    expect(code("~~~sh\nls\n~~~\n\n```ts title=x\nlet a;\n```")).toEqual([
      { kind: "command", label: "sh", value: "ls" },
      { kind: "code", label: "ts", value: "let a;" },
    ]);
    expect(code("````md\n```sh\nls\n```\n````")).toEqual([
      { kind: "code", label: "md", value: "```sh\nls\n```" },
    ]);
    for (const truncated of [true, false])
      expect(code("Run:\n```sh\nprintf 'part", truncated)).toEqual([
        { kind: "partial", label: "sh", value: "printf 'part" },
      ]);
    expect(code("```")).toEqual([{ kind: "partial", label: "", value: "" }]);
    expect(code("- one\n  ```sh\n  ls\n\nafter")[0]?.kind).toBe("partial");
    // A closing fence has at most three spaces before it.
    const open = "```md\ntext\n    ```";
    expect(code(open)).toEqual([
      { kind: "partial", label: "md", value: "text\n    ```" },
    ]);
    expect(code(`${open}\n   \`\`\``)).toEqual([
      { kind: "code", label: "md", value: "text\n    ```" },
    ]);
  });

  it("opens HTTP(S) targets only and keeps the others' source", () => {
    const body =
      "[a](javascript:alert(1)) <javascript:alert(2)> [b](data:text/html,x) " +
      "[c](file:///etc/hosts) [d](./notes.md) [e](https://name@example.org/) " +
      "www.example.org name@example.org ![f](https://example.org/f.png) " +
      "[g](https://example.org/g)";
    expect(links(body)).toEqual([["g", "https://example.org/g"]]);
    expect(
      all(parseMarkdown(body))
        .filter(({ type }) => type === "link" || type === "image")
        .map(({ raw }) => raw),
    ).toEqual(
      expect.arrayContaining([
        "[a](javascript:alert(1))",
        "<javascript:alert(2)>",
        "![f](https://example.org/f.png)",
      ]),
    );
  });

  it("ends a bare address where the sentence goes on", () => {
    expect(
      links(
        "«https://example.org/run». (https://example.org/a(b)) " +
          "**https://example.org/c**, https://example.org/_d_*e*?q=1!",
      ).map(([, target]) => target),
    ).toEqual([
      "https://example.org/run",
      "https://example.org/a(b)",
      "https://example.org/c",
      "https://example.org/_d_*e*?q=1",
    ]);
  });

  it("shows a link's label as text and where it leads", () => {
    expect(
      links("[**Bold** `code`][1]\n\n[1]: https://example.org/one"),
    ).toEqual([["Bold code", "https://example.org/one"]]);
    expect(links("[https://bank.example](https://other.example)")).toEqual([
      ["https://bank.example", "https://other.example"],
    ]);
  });

  it("does not open an address that the cut may have halved", () => {
    const start = "https://example.org/whole and https://example.org/ha";
    expect(links(start, true)).toEqual([
      ["https://example.org/whole", "https://example.org/whole"],
    ]);
    expect(links(start)).toHaveLength(2);
    expect(links(`${start}\n`, true)).toHaveLength(2);
    expect(links("[g][1]\n\n[1]: https://example.org/ha", true)).toEqual([]);
  });

  it("keeps HTML and single tildes as the agent wrote them", () => {
    const body = "<b onclick=x>hi</b> ~/a and 3~4, 5~6 ~~gone~~";
    const tokens = all(parseMarkdown(body));
    expect(
      tokens.filter(({ type }) => type === "html").map(({ raw }) => raw),
    ).toEqual(["<b onclick=x>", "</b>"]);
    expect(
      tokens.filter(({ type }) => type === "del").map(({ raw }) => raw),
    ).toEqual(["~~gone~~"]);
  });

  it("shows marks repeated in a loop as source instead of nesting them", () => {
    const depth = (tokens: MarkedToken[]): number =>
      Math.max(
        0,
        ...tokens.map((token) =>
          token.type === "list"
            ? 1 +
              Math.max(...token.items.map((item) => depth(known(item.tokens))))
            : "tokens" in token
              ? 1 + depth(known(token.tokens))
              : 1,
        ),
      );
    const size = 64 * 1024;
    const loop = (mark: string) => mark.repeat(size / mark.length) + "x";
    for (const mark of ["> ", ">", "- ", "1. ", "> - "]) {
      const body = loop(mark);
      const tokens = parseMarkdown(body);
      expect(
        tokens.map(({ type }) => type),
        mark,
      ).toEqual(["paragraph"]);
      expect(tokens[0]?.raw === body, mark).toBe(true);
    }
    for (const [open, close] of [
      ["**a ", " b**"],
      ["*a ", " b*"],
      ["~~a ", " b~~"],
    ] as const) {
      const body = `${open.repeat(size / 8)}x${close.repeat(size / 8)}`;
      const tokens = parseMarkdown(body);
      expect(tokens.map(({ raw }) => raw).join("") === body, open).toBe(true);
      expect(depth(tokens), open).toBeLessThan(16);
    }
    // A list that goes one step deeper on every line.
    const steps = Array.from({ length: 40 }, (_, n) => "  ".repeat(n) + "- a");
    expect(depth(parseMarkdown(steps.join("\n")))).toBeLessThan(16);
    // Twelve quotes inside each other are still quotes.
    expect(parseMarkdown("> ".repeat(12) + "x")[0]?.type).toBe("blockquote");
  });
});
