// An agent's text (a reply, a review report, a task's description) drawn from
// its Markdown tokens with ADE's own elements. HTML and images are shown as
// their source, and nothing here writes HTML into the page.
import { isTauri } from "@tauri-apps/api/core";
import type { MarkedToken, Token, Tokens } from "marked";
import { createMemo, onCleanup } from "solid-js";
import type { JSX } from "@solidjs/web";
import { strings } from "../strings";
import { webTarget, type OutputAction } from "./detect";
import {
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

/**
 * A table cell's text with its longer words marked. Runs of more than 20
 * characters (addresses, paths, hashes) break inside their cell; words from 9
 * on only in a table that fits its box in no other way.
 */
function cellWords(value: string): JSX.Element {
  const parts = value.split(/(\S{9,})/);
  if (parts.length === 1) return value;
  return parts.map((part, index) =>
    index % 2 ? (
      <span class={part.length > 20 ? "markdown-long" : "markdown-word"}>
        {part}
      </span>
    ) : (
      part
    ),
  );
}

/**
 * A table in its own box. One that is too wide first gets tighter cells, then
 * breaks its longer words. With more columns than that helps, it keeps its
 * normal look, scrolls, and shows at which sides it has more.
 */
function ScrollingTable(props: { children: JSX.Element }) {
  let scroll!: HTMLDivElement;
  let frame = 0;
  const showMore = () => {
    const start = scroll.scrollLeft;
    const end = scroll.scrollWidth - scroll.clientWidth - start;
    scroll.toggleAttribute("data-more-start", start > 0.5);
    scroll.toggleAttribute("data-more-end", end > 0.5);
  };
  const fit = () => {
    const start = scroll.scrollLeft;
    for (const step of ["normal", "tight", "break", "normal"]) {
      scroll.dataset.fit = step;
      if (scroll.scrollWidth <= scroll.clientWidth) break;
    }
    scroll.scrollLeft = start;
    showMore();
  };
  // In the next frame: a new size inside the callback would call it again.
  const observer = new ResizeObserver(() => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(fit);
  });
  onCleanup(() => {
    observer.disconnect();
    cancelAnimationFrame(frame);
  });
  return (
    <div class="markdown-table">
      <div
        ref={(element) => {
          scroll = element;
          observer.observe(element);
        }}
        class="markdown-table-scroll"
        role="region"
        aria-label={text.table}
        tabindex="0"
        onScroll={showMore}
      >
        <table ref={(element) => observer.observe(element)}>
          {props.children}
        </table>
      </div>
    </div>
  );
}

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

  const link = (item: OutputAction, raw: string, cell = false) => {
    const shown = <ReplyLink item={item} desktop={desktop} raw={raw} />;
    if (!cell) return shown;
    const long = /\S{21}/.test((webTarget(item.value) && item.label) || raw);
    return (
      <span class={long ? "markdown-long" : "markdown-word"}>{shown}</span>
    );
  };

  function inline(children: Token[] | undefined, cell = false): JSX.Element {
    return known(children).map((token) => inlineToken(token, cell));
  }

  function inlineToken(token: MarkedToken, cell = false): JSX.Element {
    switch (token.type) {
      case "text":
        return token.tokens
          ? inline(token.tokens, cell)
          : cell
            ? cellWords(token.raw)
            : token.raw;
      case "escape":
        return token.text;
      case "strong":
        return <strong>{inline(token.tokens, cell)}</strong>;
      case "em":
        return <em>{inline(token.tokens, cell)}</em>;
      case "del":
        return <del>{inline(token.tokens, cell)}</del>;
      case "codespan":
        return webTarget(token.text) ? (
          link(linkAction(token.text), token.raw, cell)
        ) : (
          <code class="markdown-code" translate="no">
            {cell ? cellWords(token.text) : token.text}
          </code>
        );
      case "br":
        return <br />;
      case "link":
        return link(tokenLink(token), token.raw, cell);
      case "image":
        // Never loaded: the reader opens it if they want to.
        return link(
          linkAction(token.href, token.text.trim() || text.image),
          token.raw,
          cell,
        );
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
        return cell ? cellWords(token.raw) : token.raw;
    }
  }

  function blocks(children: Token[] | undefined): JSX.Element {
    return known(children).map((token) => block(token));
  }

  function block(token: MarkedToken): JSX.Element {
    switch (token.type) {
      case "space":
        return null;
      case "heading":
        return props.heading === 5 ? (
          <h5 class="markdown-heading" data-depth={token.depth}>
            {inline(token.tokens)}
          </h5>
        ) : (
          <h6 class="markdown-heading" data-depth={token.depth}>
            {inline(token.tokens)}
          </h6>
        );
      case "paragraph":
        return <p>{inline(token.tokens)}</p>;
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
          <blockquote class="markdown-flow">{blocks(token.tokens)}</blockquote>
        );
      case "list":
        return list(token);
      case "table":
        return table(token);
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
        return inlineToken(token);
    }
  }

  function list(token: Tokens.List) {
    const items = () =>
      token.items.map((item) => (
        <li class={["markdown-flow", { "markdown-task": item.task }]}>
          {blocks(item.tokens)}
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

  function table(token: Tokens.Table) {
    return (
      <ScrollingTable>
        <thead>
          <tr>
            {token.header.map((cell) => (
              <th scope="col" data-align={cell.align ?? undefined}>
                {inline(cell.tokens, true)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {token.rows.map((row) => (
            <tr>
              {row.map((cell) => (
                <td data-align={cell.align ?? undefined}>
                  {inline(cell.tokens, true)}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </ScrollingTable>
    );
  }

  return <div class="markdown">{blocks(tokens())}</div>;
}
