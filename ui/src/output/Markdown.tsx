// An agent's text (a reply, a review report, a task's description) drawn from
// its Markdown tokens with ADE's own elements. HTML and images are shown as
// their source, and nothing here writes HTML into the page.
import { isTauri } from "@tauri-apps/api/core";
import type { MarkedToken, Token, Tokens } from "marked";
import { createMemo } from "solid-js";
import type { JSX } from "@solidjs/web";
import { strings } from "../strings";
import { webTarget, type OutputAction } from "./detect";
import {
  MAX_DEPTH,
  codeAction,
  known,
  linkAction,
  parseMarkdown,
  tokenLink,
} from "./markdown-tokens";
import { OutputRow } from "./OutputActions";
import { ReplyLink } from "./ReplyLink";
import "./markdown.css";

const text = strings.terminal.output;

export function Markdown(props: {
  body: string;
  /** The text was cut at its end. */
  truncated?: boolean;
  phone: boolean;
  /** The level for every heading in the text: one below the page's own. */
  heading: 5 | 6;
}) {
  const desktop = isTauri();
  // Parsed again only when this text changes.
  const tokens = createMemo(() => parseMarkdown(props.body, props.truncated));

  const link = (item: OutputAction, raw: string) => (
    <ReplyLink item={item} desktop={desktop} raw={raw} />
  );

  function inline(children: Token[] | undefined, depth: number): JSX.Element {
    return known(children).map((token) => inlineToken(token, depth + 1));
  }

  function inlineToken(token: MarkedToken, depth: number): JSX.Element {
    if (depth > MAX_DEPTH) return token.raw;
    switch (token.type) {
      case "text":
        return token.tokens ? inline(token.tokens, depth) : token.raw;
      case "escape":
        return token.text;
      case "strong":
        return <strong>{inline(token.tokens, depth)}</strong>;
      case "em":
        return <em>{inline(token.tokens, depth)}</em>;
      case "del":
        return <del>{inline(token.tokens, depth)}</del>;
      case "codespan":
        return webTarget(token.text) ? (
          link(linkAction(token.text), token.raw)
        ) : (
          <code class="markdown-code" translate="no">
            {token.text}
          </code>
        );
      case "br":
        return <br />;
      case "link":
        return link(tokenLink(token), token.raw);
      case "checkbox":
        return (
          <input
            type="checkbox"
            disabled
            checked={token.checked}
            aria-label={token.checked ? text.taskDone : text.taskOpen}
          />
        );
      default:
        return token.raw;
    }
  }

  function blocks(children: Token[] | undefined, depth: number): JSX.Element {
    return known(children).map((token) => block(token, depth + 1));
  }

  function block(token: MarkedToken, depth: number): JSX.Element {
    if (depth > MAX_DEPTH) return token.raw;
    switch (token.type) {
      case "space":
        return null;
      case "heading":
        return props.heading === 5 ? (
          <h5 class="markdown-heading" data-depth={token.depth}>
            {inline(token.tokens, depth)}
          </h5>
        ) : (
          <h6 class="markdown-heading" data-depth={token.depth}>
            {inline(token.tokens, depth)}
          </h6>
        );
      case "paragraph":
        return <p>{inline(token.tokens, depth)}</p>;
      case "code":
        return (
          <OutputRow
            item={codeAction(token)}
            inline
            desktop={desktop}
            phone={!desktop && props.phone}
          />
        );
      case "blockquote":
        return (
          <blockquote class="markdown-flow">
            {blocks(token.tokens, depth)}
          </blockquote>
        );
      case "list":
        return list(token, depth);
      case "table":
        return table(token, depth);
      case "hr":
        return <hr />;
      case "html":
        return <p>{token.raw}</p>;
      case "def": {
        const at = token.raw.indexOf(token.href, token.raw.indexOf("]:"));
        return (
          <p>
            {token.raw.slice(0, at)}
            {link(linkAction(token.href), token.href)}
            {token.raw.slice(at + token.href.length)}
          </p>
        );
      }
      default:
        return inlineToken(token, depth);
    }
  }

  function list(token: Tokens.List, depth: number) {
    const items = () =>
      token.items.map((item) => (
        <li class={["markdown-flow", { "markdown-task": item.task }]}>
          {blocks(item.tokens, depth)}
        </li>
      ));
    if (!token.ordered) return <ul class="markdown-list">{items()}</ul>;
    const start = Number(token.start);
    return (
      <ol
        class="markdown-list"
        start={start}
        // Room for the longest number, which stands outside the text.
        style={{
          "--markdown-digits": String(start + token.items.length - 1).length,
        }}
      >
        {items()}
      </ol>
    );
  }

  function table(token: Tokens.Table, depth: number) {
    return (
      <div
        class="markdown-table"
        role="region"
        aria-label={text.table}
        tabindex="0"
      >
        <table>
          <thead>
            <tr>
              {token.header.map((cell) => (
                <th scope="col" data-align={cell.align ?? undefined}>
                  {inline(cell.tokens, depth)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {token.rows.map((row) => (
              <tr>
                {row.map((cell) => (
                  <td data-align={cell.align ?? undefined}>
                    {inline(cell.tokens, depth)}
                  </td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    );
  }

  return <div class="markdown">{blocks(tokens(), 0)}</div>;
}
