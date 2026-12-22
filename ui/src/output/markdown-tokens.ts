// The Markdown of an agent's text as tokens (adapters.md 13.5). marked only
// parses here: the page is drawn from the tokens by Markdown.tsx with ADE's own
// elements, so no text of an agent becomes HTML.
import {
  Lexer,
  Tokenizer,
  type MarkedToken,
  type Token,
  type Tokens,
} from "marked";
import { shell, trimUrl, webTarget, type OutputAction } from "./detect";

/** Containers inside each other past this are shown as their source. */
export const MAX_DEPTH = 12;

const bareLink = /^https?:\/\/[^\s<>"'`«»“”‘’]+/i;

class AgentTokenizer extends Tokenizer {
  constructor(private readonly cut: string | undefined) {
    super();
  }

  /** Bare HTTP(S) addresses only, ended by the same rule as in the terminal. */
  override url(src: string): Tokens.Link | undefined {
    const match = bareLink.exec(src)?.[0];
    if (!match) return;
    // A cut at the end of the text may have cut the address in half.
    if (match.length === src.length && this.cut?.endsWith(match)) return;
    const href = trimUrl(match);
    if (!webTarget(href)) return;
    return {
      type: "link",
      raw: href,
      href,
      text: href,
      tokens: [{ type: "text", raw: href, text: href }],
    };
  }

  override def(src: string): Tokens.Def | undefined {
    const token = super.def(src);
    // As above: the last definition of a cut text may name half an address.
    return this.cut && token && token.raw.length >= src.length
      ? undefined
      : token;
  }

  /** One tilde is a home folder or "about" in agents' prose: `3~4`, `~/a`. */
  override del(
    src: string,
    masked: string,
    previous?: string,
  ): Tokens.Del | undefined {
    return src.startsWith("~~") ? super.del(src, masked, previous) : undefined;
  }
}

/** marked's own tokens: no extension adds a kind here. */
export function known(tokens: Token[] | undefined): MarkedToken[] {
  return (tokens ?? []) as MarkedToken[];
}

export function parseMarkdown(body: string, truncated = false): MarkedToken[] {
  let tokens: MarkedToken[];
  try {
    tokens = known(
      new Lexer({
        gfm: true,
        tokenizer: new AgentTokenizer(truncated ? body : undefined),
      }).lex(body),
    );
  } catch {
    // Thousands of nested quotes or lists run marked out of stack.
    return [{ type: "text", raw: body, text: body }];
  }
  const blocks = codeTokens(tokens);
  // The line end before the closing fence is not part of the code.
  for (const token of blocks) token.text = token.text.replace(/\n$/, "");
  if (/[\t\r]/.test(body)) restoreCode(body, blocks);
  return tokens;
}

function codeTokens(tokens: MarkedToken[]): Tokens.Code[] {
  return tokens.flatMap((token) => {
    if (token.type === "code") return [token];
    if (token.type === "list")
      return token.items.flatMap((item) => codeTokens(known(item.tokens)));
    return token.type === "blockquote" ? codeTokens(known(token.tokens)) : [];
  });
}

/** Columns that `text` takes from the start of a line, with tabs at every 4. */
function columns(text: string): number {
  let column = 0;
  for (const char of text) column += char === "\t" ? 4 - (column % 4) : 1;
  return column;
}

/** What `line` holds from `column` on, past the quotes and lists around it. */
function fromColumn(line: string, column: number): string {
  let at = 0;
  let passed = 0;
  while (passed < column && /[\s>]/.test(line.charAt(at)))
    passed = columns(line.slice(0, ++at));
  // A tab across the edge leaves its rest as spaces.
  return " ".repeat(Math.max(0, passed - column)) + line.slice(at);
}

/**
 * marked turns CRLF into LF, and some of the tabs that indent code inside
 * lists and quotes into spaces. Copied code must be the agent's own, so each
 * block is found again in the source and its lines are taken from there.
 */
function restoreCode(body: string, blocks: Tokens.Code[]) {
  const lines = body.split("\n");
  const plain = lines.map((line) => line.replace(/\r$/, ""));
  let from = 0;
  for (const token of blocks) {
    const rows = token.text.split("\n");
    const fence =
      token.codeBlockStyle === "indented"
        ? undefined
        : token.raw.split("\n", 1)[0]?.trim();
    // The block's text starts at the column of its fence or first line.
    const opening = fence ?? rows[0]?.trimStart() ?? "";
    const inset = fence ? 0 : columns(rows[0] ?? "") - opening.length;
    for (let at = from; at < lines.length; at++) {
      const line = plain[at]?.trimEnd() ?? "";
      if (!line.endsWith(opening.trimEnd())) continue;
      const first = fence ? at + 1 : at;
      const column =
        columns(line.slice(0, line.length - opening.trimEnd().length)) - inset;
      const source = rows.map((row, index) =>
        // The end of an unfinished block can lie past the last line.
        row.trim() ? fromColumn(plain[first + index] ?? "", column) : row,
      );
      if (
        !source.every(
          (row, index) => row.trimStart() === rows[index]?.trimStart(),
        )
      )
        continue;
      token.text = source
        .map((row, index) =>
          index < rows.length - 1 && lines[first + index]?.endsWith("\r")
            ? row + "\r"
            : row,
        )
        .join("\n");
      from = first + rows.length;
      break;
    }
  }
}

/** Whether a fenced block has its closing fence. */
function closed(raw: string): boolean {
  const marker = /^ {0,3}(`{3,}|~{3,})/.exec(raw)?.[1];
  if (!marker) return true;
  const last = raw.trimEnd().split("\n").slice(1).at(-1)?.trim() ?? "";
  return (
    last.length >= marker.length &&
    last === marker.charAt(0).repeat(last.length)
  );
}

/** A code block as the row that shows and copies it. */
export function codeAction(token: Tokens.Code): OutputAction {
  const label = token.lang?.split(/\s+/, 1)[0] ?? "";
  return {
    kind: !closed(token.raw)
      ? "partial"
      : shell.test(label)
        ? "command"
        : "code",
    value: token.text,
    label,
    start: 0,
    end: token.raw.length,
  };
}

/** The text a reader sees for a link's label. */
function plainText(tokens: MarkedToken[]): string {
  return tokens
    .map((token) => {
      switch (token.type) {
        case "strong":
        case "em":
        case "del":
          return plainText(known(token.tokens));
        case "codespan":
        case "escape":
          return token.text;
        case "br":
          return " ";
        default:
          return token.raw;
      }
    })
    .join("");
}

export function linkAction(href: string, label = ""): OutputAction {
  return {
    kind: "link",
    value: href,
    label: label.trim() ? label : href,
    start: 0,
    end: 0,
  };
}

export function tokenLink(token: Tokens.Link): OutputAction {
  return linkAction(token.href, plainText(known(token.tokens)));
}
