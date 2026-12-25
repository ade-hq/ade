// The «Обзор» blocks, each declared once (ADE-11 base, lead decision 42): its
// id, title, default size on the twelve-column grid at 1440, the smallest size
// it still reads at, and whether the owner may hide it. The grid renders from
// a layout (layout.ts) whose default is this order and these sizes. As in the
// v3 references (ADE-73), the first four are cards and the rest are rows the
// width of the page that open in place.
import { strings } from "../strings";

const text = strings.overview;

export const blockIds = [
  "pm",
  "waiting",
  "strictness",
  "ci",
  "limits",
  "worktree",
  "load",
  "deploy",
  "models",
  "spend",
] as const;

export type BlockId = (typeof blockIds)[number];

/** Grid columns out of twelve, and rows. */
export interface Span {
  columns: number;
  rows: number;
}

export interface BlockSpec {
  id: BlockId;
  title: string;
  span: Span;
  minSpan: Span;
  hideable: boolean;
  /** A one-line row: its grid row takes its own height, not a share. */
  compact?: boolean;
}

export const gridColumns = 12;

export const overviewBlocks: readonly BlockSpec[] = [
  {
    id: "pm",
    title: text.pm.title,
    span: { columns: 6, rows: 1 },
    minSpan: { columns: 4, rows: 1 },
    hideable: false,
  },
  {
    id: "waiting",
    title: text.waiting.title,
    span: { columns: 6, rows: 1 },
    minSpan: { columns: 4, rows: 1 },
    hideable: false,
  },
  {
    id: "strictness",
    title: text.strictness.title,
    span: { columns: 12, rows: 1 },
    minSpan: { columns: 4, rows: 1 },
    hideable: false,
    compact: true,
  },
  {
    id: "ci",
    title: text.ci.title,
    span: { columns: 7, rows: 1 },
    minSpan: { columns: 4, rows: 1 },
    hideable: false,
  },
  {
    id: "limits",
    title: text.limits.title,
    span: { columns: 5, rows: 1 },
    minSpan: { columns: 4, rows: 1 },
    hideable: true,
  },
  {
    id: "worktree",
    title: text.worktree.title,
    span: { columns: 12, rows: 1 },
    minSpan: { columns: 4, rows: 1 },
    hideable: true,
    compact: true,
  },
  {
    id: "load",
    title: text.load.title,
    span: { columns: 12, rows: 1 },
    minSpan: { columns: 3, rows: 1 },
    hideable: true,
    compact: true,
  },
  {
    id: "deploy",
    title: text.deploy.title,
    span: { columns: 12, rows: 1 },
    minSpan: { columns: 4, rows: 1 },
    hideable: true,
    compact: true,
  },
  {
    id: "models",
    title: text.models.title,
    span: { columns: 12, rows: 1 },
    minSpan: { columns: 4, rows: 1 },
    hideable: true,
    compact: true,
  },
  {
    id: "spend",
    title: text.spend.title,
    span: { columns: 12, rows: 1 },
    minSpan: { columns: 3, rows: 1 },
    hideable: true,
    compact: true,
  },
];

export function blockSpec(id: BlockId): BlockSpec {
  const spec = overviewBlocks.find((block) => block.id === id);
  if (!spec) throw new Error(`Unknown overview block ${id}`);
  return spec;
}

export function isBlockId(value: unknown): value is BlockId {
  return blockIds.some((id) => id === value);
}
