// The dialogue's blocks (adapters.md 13.5): what the core read from the agent
// CLI's own record, folded for display. A block keeps its identity while the feed
// grows, so a keyed list renders only the blocks that are new. A tool call takes its
// result when it arrives, in place, through a signal of its own.
import { createSignal, type Accessor } from "solid-js";
import type {
  Common_DialogueItem,
  Common_DialoguePaste,
  Common_DialogueSender,
} from "../ipc/wire.generated";

export type Item = Common_DialogueItem;

export interface ToolResult {
  text: string;
  truncated: boolean;
  isError: boolean;
}

interface Base {
  /** `offset.n` of the item that made the block: unique and in file order. */
  key: string;
  /** The byte offset of the line the block came from. */
  offset: number;
  at: string | undefined;
}
export type MessageBlock = Base & {
  kind: "message";
  role: "user" | "assistant";
  /** Who sent a user message that the person did not write. */
  from?: Common_DialogueSender;
  text: string;
  truncated: boolean;
  pastes?: Common_DialoguePaste[];
};
export type ToolBlock = Base & {
  kind: "tool";
  callId: string;
  name: string;
  summary: string;
  result: Accessor<ToolResult | undefined>;
};
/** A result whose call is not held: the call is on an older page. */
export type ResultBlock = Base & {
  kind: "result";
  callId: string;
  result: ToolResult;
};
export type ErrorBlock = Base & { kind: "error"; text: string };
/** The client compacted the session's context here; `text` is its own summary. */
export type CompactionBlock = Base & {
  kind: "compaction";
  text: string;
  truncated: boolean;
};
/** A text of the client's own stood here; only which one it was is known. */
export type NoticeBlock = Base & {
  kind: "notice";
  notice: Extract<Item, { kind: "notice" }>["notice"];
};
export type Block =
  | MessageBlock
  | ToolBlock
  | ResultBlock
  | ErrorBlock
  | CompactionBlock
  | NoticeBlock;

/** What the line of a notice says: how many it stands for, and the last one's time. */
export interface NoticeRow {
  count: number;
  at: string | undefined;
}

/**
 * Several of the same notice in a row are one line with their number (adapters.md
 * 13.5). The first of the row stands for it, so the line stays in its place while
 * the number grows; those after it count 0.
 */
export function noticeRows(
  blocks: readonly Block[],
): ReadonlyMap<Block, NoticeRow> {
  const rows = new Map<Block, NoticeRow>();
  let open: { notice: NoticeBlock["notice"]; row: NoticeRow } | undefined;
  for (const block of blocks) {
    if (block.kind !== "notice") {
      open = undefined;
    } else if (open?.notice === block.notice) {
      open.row.count += 1;
      open.row.at = block.at;
      rows.set(block, { count: 0, at: block.at });
    } else {
      open = { notice: block.notice, row: { count: 1, at: block.at } };
      rows.set(block, open.row);
    }
  }
  return rows;
}

/** How a change happened, for the view's scroll. */
export type Change = { kind: "reset" | "append" | "prepend"; count: number };

interface Call {
  block: ToolBlock;
  settle(result: ToolResult): void;
}

function toResult(item: Extract<Item, { kind: "tool_result" }>): ToolResult {
  return {
    text: item.text,
    truncated: item.truncated,
    isError: item.is_error,
  };
}

export function createFeed() {
  const [shown, setShown] = createSignal<readonly Block[]>([]);
  // What the feed holds right now. A signal's write shows after the next flush, and
  // the feed's own next step must see this one.
  let held: readonly Block[] = [];
  const hold = (next: readonly Block[]) => {
    held = next;
    setShown(next);
  };
  const [change, setChange] = createSignal<Change>({ kind: "reset", count: 0 });
  const calls = new Map<string, Call>();
  const orphans = new Map<string, ResultBlock>();

  /** The blocks of items in file order; results find their call among those held. */
  function fold(items: readonly Item[], absorbed: Set<Block>): Block[] {
    const folded: Block[] = [];
    for (const item of items) {
      const base = {
        key: `${item.offset}.${item.n}`,
        offset: item.offset,
        at: item.at,
      };
      switch (item.kind) {
        case "message": {
          const block: MessageBlock = {
            ...base,
            kind: "message",
            role: item.role,
            from: item.from,
            text: item.text,
            truncated: item.truncated,
            pastes: item.pastes,
          };
          const last = folded.at(-1);
          if (
            last?.kind === "compaction" &&
            item.role === "user" &&
            /^\/compact(\s|$)/.test(item.text)
          ) {
            // Claude Code records the command after what it did. With one offset
            // for both, a trim keeps or drops them together.
            folded.splice(-1, 0, { ...block, offset: last.offset });
          } else folded.push(block);
          break;
        }
        case "error":
          folded.push({ ...base, kind: "error", text: item.text });
          break;
        case "notice":
          folded.push({ ...base, kind: "notice", notice: item.notice });
          break;
        case "compaction":
          folded.push({
            ...base,
            kind: "compaction",
            text: item.text,
            truncated: item.truncated,
          });
          break;
        case "tool_call": {
          const [result, setResult] = createSignal<ToolResult | undefined>();
          const block: ToolBlock = {
            ...base,
            kind: "tool",
            callId: item.call_id,
            name: item.name,
            summary: item.summary,
            result,
          };
          calls.set(item.call_id, {
            block,
            settle: (value) => setResult(value),
          });
          const orphan = orphans.get(item.call_id);
          if (orphan) {
            setResult(orphan.result);
            orphans.delete(item.call_id);
            absorbed.add(orphan);
          }
          folded.push(block);
          break;
        }
        case "tool_result": {
          const call = calls.get(item.call_id);
          if (call) {
            call.settle(toResult(item));
          } else {
            const block: ResultBlock = {
              ...base,
              kind: "result",
              callId: item.call_id,
              result: toResult(item),
            };
            orphans.set(item.call_id, block);
            folded.push(block);
          }
          break;
        }
      }
    }
    return folded;
  }

  function forget(dropped: readonly Block[]) {
    for (const block of dropped) {
      if (block.kind === "tool") calls.delete(block.callId);
      if (block.kind === "result") orphans.delete(block.callId);
    }
  }

  return {
    blocks: shown,
    change,
    /** Replaces everything held with `items`. */
    reset(items: readonly Item[]) {
      calls.clear();
      orphans.clear();
      const folded = fold(items, new Set());
      hold(folded);
      setChange({ kind: "reset", count: folded.length });
    },
    /** Items after the newest held. */
    append(items: readonly Item[]) {
      if (items.length === 0) return;
      const absorbed = new Set<Block>();
      const folded = fold(items, absorbed);
      if (folded.length === 0) return;
      hold([...held, ...folded]);
      setChange({ kind: "append", count: folded.length });
    },
    /** Items before the oldest held. */
    prepend(items: readonly Item[]) {
      if (items.length === 0) return;
      const absorbed = new Set<Block>();
      const folded = fold(items, absorbed);
      hold([
        ...folded,
        ...(absorbed.size
          ? held.filter((block) => !absorbed.has(block))
          : held),
      ]);
      setChange({ kind: "prepend", count: folded.length });
    },
    /**
     * Drops the newest blocks past `limit`, at a line's edge. Returns the offset of
     * the first line dropped, which is where the held part now ends, or null when
     * nothing was dropped.
     */
    trimNewest(limit: number): number | null {
      if (held.length <= limit) return null;
      let cut = limit;
      while (cut < held.length && held[cut]?.offset === held[cut - 1]?.offset) {
        cut += 1;
      }
      const edge = held[cut]?.offset;
      if (edge === undefined) return null;
      forget(held.slice(cut));
      hold(held.slice(0, cut));
      return edge;
    },
    /**
     * Drops the oldest blocks past `limit`, at a line's edge. Returns the offset of
     * the first line kept, which is where the held part now starts, or null when
     * nothing was dropped.
     */
    trimOldest(limit: number): number | null {
      if (held.length <= limit) return null;
      let cut = held.length - limit;
      while (cut < held.length && held[cut]?.offset === held[cut - 1]?.offset) {
        cut += 1;
      }
      const edge = held[cut]?.offset;
      if (edge === undefined) return null;
      forget(held.slice(0, cut));
      hold(held.slice(cut));
      return edge;
    },
  };
}

export type Feed = ReturnType<typeof createFeed>;

/** A message in the order it was written: typed words and pastes, each on its own. */
export function pasteParts(text: string, pastes: Common_DialoguePaste[]) {
  const parts: { pasted: boolean; text: string }[] = [];
  let done = 0;
  const typed = (end: number) => {
    // The newline that joins words to a paste is the break between the two blocks.
    let words = text.slice(done, end);
    if (done > 0) words = words.replace(/^\n/, "");
    if (end < text.length) words = words.replace(/\n$/, "");
    if (words) parts.push({ pasted: false, text: words });
  };
  for (const { start, end } of pastes) {
    typed(start);
    parts.push({ pasted: true, text: text.slice(start, end) });
    done = end;
  }
  typed(text.length);
  return parts;
}
