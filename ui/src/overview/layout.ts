// How one project's «Обзор» is arranged on this device: the blocks' order,
// which are hidden and their sizes (ADE-11 base, lead decision 42). Saved per
// device and per project under a versioned key; a stored layout drops block
// ids it no longer knows and gives new blocks their default place. There is
// no editor yet: the deploy block's «Скрыть» and the «Настройки» switch and
// «Сбросить расположение» are the only ways in.
import { createSignal } from "solid-js";
import {
  blockIds,
  blockSpec,
  gridColumns,
  isBlockId,
  overviewBlocks,
  type BlockId,
  type Span,
} from "./blocks";

export interface OverviewLayout {
  order: readonly BlockId[];
  hidden: readonly BlockId[];
  span: Readonly<Partial<Record<BlockId, Span>>>;
}

export const layoutVersion = 1;

export function layoutKey(projectId: string): string {
  return `ade.ui.overview.v${String(layoutVersion)}:${projectId}`;
}

export const defaultLayout: OverviewLayout = {
  order: overviewBlocks.map((block) => block.id),
  hidden: [],
  span: {},
};

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value)
    ? (value as Record<string, unknown>)
    : null;
}

function clampSpan(id: BlockId, value: unknown): Span | null {
  const span = record(value);
  if (!span) return null;
  const { minSpan } = blockSpec(id);
  const whole = (raw: unknown, min: number, max: number) =>
    typeof raw === "number" && Number.isFinite(raw)
      ? Math.min(max, Math.max(min, Math.round(raw)))
      : null;
  const columns = whole(span.columns, minSpan.columns, gridColumns);
  const rows = whole(span.rows, minSpan.rows, 4);
  return columns === null || rows === null ? null : { columns, rows };
}

/** A stored layout made safe: known ids once each, new ones in their default place. */
export function normalizeLayout(value: unknown): OverviewLayout {
  const stored = record(value);
  if (!stored) return defaultLayout;
  const listed = Array.isArray(stored.order) ? stored.order : [];
  const order: BlockId[] = [];
  for (const id of listed)
    if (isBlockId(id) && !order.includes(id)) order.push(id);
  // A block the stored order lacks goes right after its default predecessor.
  blockIds.forEach((id, index) => {
    if (order.includes(id)) return;
    const before = blockIds
      .slice(0, index)
      .reverse()
      .find((prior) => order.includes(prior));
    order.splice(before ? order.indexOf(before) + 1 : 0, 0, id);
  });
  const hidden = (Array.isArray(stored.hidden) ? stored.hidden : []).filter(
    (id): id is BlockId => isBlockId(id) && blockSpec(id).hideable,
  );
  const span: Partial<Record<BlockId, Span>> = {};
  const spans = record(stored.span) ?? {};
  for (const [id, raw] of Object.entries(spans)) {
    if (!isBlockId(id)) continue;
    const clamped = clampSpan(id, raw);
    if (clamped) span[id] = clamped;
  }
  return { order, hidden: [...new Set(hidden)], span };
}

const memory = new Map<string, OverviewLayout>();

function readStored(projectId: string): OverviewLayout {
  try {
    const raw = localStorage.getItem(layoutKey(projectId));
    return raw ? normalizeLayout(JSON.parse(raw)) : defaultLayout;
  } catch {
    return memory.get(projectId) ?? defaultLayout;
  }
}

function writeStored(projectId: string, layout: OverviewLayout | null): void {
  if (layout) memory.set(projectId, layout);
  else memory.delete(projectId);
  try {
    if (layout)
      localStorage.setItem(layoutKey(projectId), JSON.stringify(layout));
    else localStorage.removeItem(layoutKey(projectId));
  } catch {
    // Storage is off or full: `memory` keeps the layout for this page.
  }
}

// Changes made on this page, so the overview and «Настройки» agree at once.
const [changed, setChanged] = createSignal<
  Readonly<Record<string, OverviewLayout>>
>({});

export function projectLayout(projectId: string): OverviewLayout {
  return changed()[projectId] ?? readStored(projectId);
}

function saveLayout(projectId: string, layout: OverviewLayout | null): void {
  writeStored(projectId, layout);
  setChanged((all) => ({ ...all, [projectId]: layout ?? defaultLayout }));
}

export function setBlockHidden(
  projectId: string,
  id: BlockId,
  hidden: boolean,
): void {
  const layout = projectLayout(projectId);
  const others = layout.hidden.filter((block) => block !== id);
  saveLayout(projectId, {
    ...layout,
    hidden: hidden && blockSpec(id).hideable ? [...others, id] : others,
  });
}

export function resetLayout(projectId: string): void {
  saveLayout(projectId, null);
}

export interface PlacedBlock {
  id: BlockId;
  /** Zero-based grid line indexes. */
  column: number;
  row: number;
  columns: number;
  rows: number;
  fillTrack?: boolean;
}

export type ModelsPlacement = "below" | "beside";

interface SpendColumn {
  rows: string[];
  limitRows: number;
  columns: number;
}

/**
 * Where each shown block lands on the twelve-column grid, in layout order:
 * each block takes the first free place at or after the previous one, as CSS
 * grid's own placement does, so the default looks as the overview always did.
 */
export function placeBlocks(
  layout: OverviewLayout,
  shown: (id: BlockId) => boolean,
): { blocks: PlacedBlock[]; rows: string[] } {
  const taken: boolean[][] = [];
  const free = (row: number, column: number, span: Span) => {
    for (let r = row; r < row + span.rows; r++)
      for (let c = column; c < column + span.columns; c++)
        if (taken[r]?.[c]) return false;
    return true;
  };
  const blocks: PlacedBlock[] = [];
  let row = 0;
  let column = 0;
  for (const id of layout.order) {
    if (layout.hidden.includes(id) || !shown(id)) continue;
    const span = layout.span[id] ?? blockSpec(id).span;
    for (;;) {
      if (column + span.columns > gridColumns) {
        row += 1;
        column = 0;
      }
      if (free(row, column, span)) break;
      column += 1;
    }
    for (let r = row; r < row + span.rows; r++) {
      taken[r] ??= [];
      for (let c = column; c < column + span.columns; c++)
        (taken[r] ?? [])[c] = true;
    }
    blocks.push({ id, column, row, columns: span.columns, rows: span.rows });
    column += span.columns;
  }
  // Every track can fit its contents. Rows that start with a full block
  // also share any spare height in the pane.
  const rows = Array.from({ length: taken.length }, (_, index) =>
    blocks.some((block) => block.row === index && !blockSpec(block.id).compact)
      ? "minmax(max-content, auto)"
      : "max-content",
  );
  return { blocks, rows };
}

/** Full-width rows that move up beside «Лимиты проекта». */
const rowsBesideLimits = 3;

/**
 * ADE-206, the arrangement chosen in ADE-201 (round 4): «Лимиты проекта» is
 * taller than CI beside it. When CI starts the row at the left edge, the
 * limits fill the rest of it, and the next three blocks are one-line rows the
 * width of the grid (Worktree, Нагрузка, Деплой by default), those rows move
 * up into CI's columns and the limits run down beside them.
 * The last of the three rows becomes a flexible track. Its card fills the
 * track beside a short, folded limits preview so the columns end level.
 * With a taller preview or an open list, the card keeps its content height.
 * A full quota preview can also take Models under Deploy. It keeps its
 * content height while its track takes the remaining room beside Limits.
 * Any other arrangement stays as placed.
 */
export function besideLimits(
  placed: { blocks: PlacedBlock[]; rows: string[] },
  models: ModelsPlacement,
): {
  blocks: PlacedBlock[];
  rows: string[];
  spendColumn?: SpendColumn;
  sharedLimitRows?: string[];
} {
  const ci = placed.blocks.find((block) => block.id === "ci");
  const limits = placed.blocks.find((block) => block.id === "limits");
  if (
    !ci ||
    !limits ||
    ci.rows !== 1 ||
    limits.rows !== 1 ||
    ci.row !== limits.row ||
    ci.column !== 0 ||
    limits.column !== ci.columns ||
    ci.columns + limits.columns !== gridColumns
  )
    return placed;
  const under: PlacedBlock[] = [];
  for (let step = 1; step <= rowsBesideLimits; step++) {
    const inRow = placed.blocks.filter(
      (block) =>
        block.row <= limits.row + step &&
        block.row + block.rows > limits.row + step,
    );
    const [row] = inRow;
    if (
      inRow.length !== 1 ||
      !row ||
      row.row !== limits.row + step ||
      row.rows !== 1 ||
      row.columns !== gridColumns ||
      !blockSpec(row.id).compact
    )
      return placed;
    under.push(row);
  }
  const last = under.at(-1)?.id;
  const next = placed.blocks.find((block) => block.id === "models");
  const canMoveModels =
    last === "deploy" &&
    next?.row === limits.row + rowsBesideLimits + 1 &&
    next.columns === gridColumns &&
    next.rows === 1;
  const moveModels = canMoveModels && models === "beside";
  if (moveModels) under.push(next);
  const moved = new Set(under.map((block) => block.id));
  const finalRow = limits.row + under.length;
  const spend = placed.blocks.find((block) => block.id === "spend");
  const packSpend =
    under.at(-1)?.id === "models" &&
    spend?.row === finalRow + 1 &&
    spend.columns === gridColumns &&
    spend.rows === 1;
  const shareStrip =
    last === "models" && under[0]?.id === "worktree" && under[1]?.id === "load";
  const tracks = (flexibleRow: number) =>
    placed.rows.map((track, index) =>
      index === flexibleRow ? "minmax(max-content, 1fr)" : track,
    );

  return {
    blocks: placed.blocks.map((block) =>
      block.id === "limits"
        ? { ...block, rows: 1 + under.length }
        : moved.has(block.id)
          ? {
              ...block,
              columns: ci.columns,
              fillTrack: !moveModels && block.id === last,
            }
          : block,
    ),
    rows: tracks(finalRow),
    ...(shareStrip && {
      // The three intrinsic tracks above Models share the spare height.
      // Models has an intrinsic minimum and does not share their growth.
      sharedLimitRows: placed.rows.map((track, index) =>
        index === finalRow
          ? "minmax(max-content, 0px)"
          : index >= limits.row && index < finalRow
            ? "max-content"
            : track,
      ),
    }),
    ...(packSpend && {
      spendColumn: {
        rows: tracks(finalRow + 1),
        limitRows: under.length + 2,
        columns: ci.columns,
      },
    }),
  };
}
