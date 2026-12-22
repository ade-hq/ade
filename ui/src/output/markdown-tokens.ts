// The Markdown of an agent's text as tokens (adapters.md 13.5). marked only
// parses here: the page is drawn from the tokens by Markdown.tsx with ADE's own
// elements, so no text of an agent becomes HTML.
import {
  Lexer,
  Tokenizer,
  type MarkedToken,
  type Token,
  type Tokens,
  type TokensList,
} from "marked";
import { shell, trimUrl, webTarget, type OutputAction } from "./detect";

/** Marks inside each other past this are not parsed but shown as source. */
const MAX_DEPTH = 12;
/** A line that starts with more quote and list marks than that. */
const nestedMarks = new RegExp(
  `^(?:[ \\t]*(?:>|(?:[-*+]|\\d{1,9}[.)])(?=[ \\t]))){${MAX_DEPTH + 1}}`,
);

const bareLink = /^https?:\/\/[^\s<>"'`«»“”‘’]+/i;

/**
 * A model that repeats a mark in a loop would keep marked busy for seconds: its
 * time grows with the square of the nesting. Text past the limit stays as it is.
 */
class AgentLexer extends Lexer {
  private depth = 0;

  override blockTokens(
    src: string,
    tokens?: Token[],
    clipped?: boolean,
  ): Token[];
  override blockTokens(
    src: string,
    tokens?: TokensList,
    clipped?: boolean,
  ): TokensList;
  override blockTokens(src: string, tokens?: Token[], clipped?: boolean) {
    return this.nested(src, tokens, () =>
      super.blockTokens(src, tokens, clipped),
    );
  }

  override inlineTokens(src: string, tokens?: Token[]) {
    return this.nested(src, tokens, () => super.inlineTokens(src, tokens));
  }

  private nested(src: string, tokens: Token[] = [], lex: () => Token[]) {
    // The text itself is the first call.
    if (this.depth > MAX_DEPTH) {
      if (src) tokens.push({ type: "text", raw: src, text: src });
      return tokens;
    }
    this.depth++;
    try {
      return lex();
    } finally {
      this.depth--;
    }
  }
}

class AgentTokenizer extends Tokenizer {
  constructor(private readonly cut: string | undefined) {
    super();
  }

  override blockquote(src: string): Tokens.Blockquote | undefined {
    return nestedMarks.test(src) ? undefined : super.blockquote(src);
  }

  override list(src: string): Tokens.List | undefined {
    return nestedMarks.test(src) ? undefined : super.list(src);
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
  const tokens = known(
    new AgentLexer({
      gfm: true,
      tokenizer: new AgentTokenizer(truncated ? body : undefined),
    }).lex(body),
  );
  finishCode(tokens, body.match(/[^\r\n]*(?:\r\n|\r|\n|$)/g) ?? [], 0);
  return tokens;
}

/**
 * Gives every code block the agent's own text. A token's `raw` has the line
 * breaks of its source, so the ones before it give the block's first line.
 */
function finishCode(tokens: MarkedToken[], lines: string[], line: number) {
  for (const token of tokens) {
    if (token.type === "code") {
      // The line end before the closing fence is not part of the code.
      token.text = token.text.replace(/\n$/, "");
      token.text = sourceCode(token, lines, line) ?? token.text;
    } else if (token.type === "blockquote") {
      finishCode(known(token.tokens), lines, line);
    } else if (token.type === "list") {
      let at = line;
      for (const item of token.items) {
        finishCode(known(item.tokens), lines, at);
        at += lineBreaks(item.raw);
      }
    }
    line += lineBreaks(token.raw);
  }
}

function lineBreaks(raw: string): number {
  return raw.split("\n").length - 1;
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
 * The text of a block that starts at line `first` of the source. marked turns
 * CRLF into LF, and some of the tabs that indent code inside lists and quotes
 * into spaces; a copy must have the agent's own.
 */
function sourceCode(
  token: Tokens.Code,
  lines: string[],
  first: number,
): string | undefined {
  const rows = token.text.split("\n");
  const fenced = token.codeBlockStyle !== "indented";
  const opening =
    (fenced ? token.raw.split("\n", 1)[0] : rows[0])?.trim() ?? "";
  const start = lines[first]?.trimEnd() ?? "";
  if (!start.endsWith(opening)) return;
  // The block's text starts at the column of its fence or first line.
  const column =
    columns(start.slice(0, start.length - opening.length)) -
    (fenced ? 0 : columns(/^\s*/.exec(rows[0] ?? "")?.[0] ?? ""));
  let text = "";
  for (const [index, row] of rows.entries()) {
    const line = lines[first + index + (fenced ? 1 : 0)] ?? "";
    const own = line.replace(/[\r\n]+$/, "");
    if (!own.endsWith(row.trimStart())) return;
    // Only where marked changed a tab does its row differ from the source.
    text +=
      row.trim() && own.includes("\t") && !own.endsWith(row)
        ? fromColumn(own, column)
        : row;
    if (index < rows.length - 1) text += line.slice(own.length);
  }
  return text;
}

/** Whether a fenced block has its closing fence, by marked's own rule. */
function closed(raw: string): boolean {
  const marker = /^ {0,3}(`{3,}|~{3,})/.exec(raw)?.[1];
  if (!marker) return true;
  const last = raw.trimEnd().split("\n").slice(1).at(-1) ?? "";
  return new RegExp(`^ {0,3}${marker}${marker.charAt(0)}*$`).test(last);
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
        case "image":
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
