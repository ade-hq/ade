// The overview layout (ADE-11 base): a stored layout is made safe, new blocks
// take their default place, and the default places the blocks as the overview
// always stood at 1440.
import { describe, expect, test } from "vitest";
import { blockIds, type BlockId } from "./blocks";
import { besideLimits } from "./layout";
import { defaultLayout, normalizeLayout, placeBlocks } from "./layout";

const all = () => true;

describe("normalizeLayout", () => {
  test("anything that is not a layout gives the default", () => {
    for (const value of [null, 3, "pm", [], { order: "pm" }])
      expect(normalizeLayout(value).order).toEqual(defaultLayout.order);
  });

  test("drops unknown and repeated ids and gives new blocks their default place", () => {
    const layout = normalizeLayout({
      order: ["ci", "gone", "pm", "ci", "waiting", "spend"],
      hidden: ["models", "pm", "nonsense"],
      span: { worktree: { columns: 40, rows: 0 }, gone: { columns: 3 } },
    });
    expect(layout.order).toEqual([
      "ci",
      "limits",
      "worktree",
      "load",
      "spend",
      "deploy",
      "pm",
      "waiting",
      "strictness",
    ] satisfies BlockId[]);
    expect(new Set(layout.order).size).toBe(blockIds.length);
    // The PM block cannot be hidden; unknown ids go.
    expect(layout.hidden).toEqual([]);
    // Sizes stay inside the grid and the block's minimum.
    expect(layout.span).toEqual({ worktree: { columns: 12, rows: 1 } });
  });
});

describe("placeBlocks", () => {
  test("the default stands as the v3 references at 1440 (ADE-73)", () => {
    const { blocks, rows } = placeBlocks(defaultLayout, all);
    const at = Object.fromEntries(
      blocks.map((block) => [
        block.id,
        [block.row, block.column, block.rows, block.columns],
      ]),
    );
    expect(at).toEqual({
      pm: [0, 0, 1, 6],
      waiting: [0, 6, 1, 6],
      strictness: [1, 0, 1, 12],
      ci: [2, 0, 1, 7],
      limits: [2, 7, 1, 5],
      worktree: [3, 0, 1, 12],
      load: [4, 0, 1, 12],
      spend: [5, 0, 1, 12],
      deploy: [6, 0, 1, 12],
    });
    expect(rows).toEqual([
      "minmax(max-content, auto)",
      "max-content",
      "minmax(max-content, auto)",
      "max-content",
      "max-content",
      "max-content",
      "max-content",
    ]);
  });

  test("a spanning card and a compact row both have content-sized tracks", () => {
    const { blocks, rows } = placeBlocks(
      { ...defaultLayout, span: { ci: { columns: 7, rows: 2 } } },
      (id) => id === "ci" || id === "worktree",
    );
    expect(blocks).toEqual([
      { id: "ci", column: 0, row: 0, columns: 7, rows: 2 },
      { id: "worktree", column: 0, row: 2, columns: 12, rows: 1 },
    ]);
    expect(rows).toEqual([
      "minmax(max-content, auto)",
      "max-content",
      "max-content",
    ]);
  });

  test("hidden and absent blocks take no place", () => {
    const { blocks } = placeBlocks(
      { ...defaultLayout, hidden: ["limits"] },
      (id) => id !== "deploy",
    );
    const ids = blocks.map((block) => block.id);
    expect(ids).not.toContain("limits");
    expect(ids).not.toContain("deploy");
    expect(blocks.find((block) => block.id === "ci")).toMatchObject({
      row: 2,
      column: 0,
    });
  });
});

describe("besideLimits", () => {
  test("Usage stays under Load in the left column without changing reading order", () => {
    const original = placeBlocks(defaultLayout, all);
    const beside = besideLimits(original);
    const at = (id: BlockId) => beside.blocks.find((block) => block.id === id);

    expect(at("limits")).toMatchObject({ rows: 5 });
    expect(at("load")).toMatchObject({ row: 4, columns: 7, fillTrack: false });
    expect(at("spend")).toMatchObject({ row: 5, columns: 7, fillTrack: false });
    expect(at("deploy")).toMatchObject({ row: 6, columns: 7, fillTrack: true });
    expect(beside.rows[6]).toBe("minmax(max-content, 1fr)");
    expect(beside.blocks.map(({ id }) => id)).toEqual(
      original.blocks.map(({ id }) => id),
    );
  });

  test("a project without Deploy or Usage keeps its compact rows in the left column", () => {
    for (const absent of ["deploy", "spend"] as const) {
      const original = placeBlocks(defaultLayout, (id) => id !== absent);
      const beside = besideLimits(original);
      const last = absent === "deploy" ? "spend" : "deploy";
      expect(beside.blocks.find(({ id }) => id === last)).toMatchObject({
        columns: 7,
        fillTrack: true,
      });
    }
  });

  test("Usage keeps the left slot when Load, Limits or both are hidden", () => {
    for (const hidden of [["load"], ["limits"], ["load", "limits"]] as const) {
      const placed = besideLimits(
        placeBlocks({ ...defaultLayout, hidden }, all),
      );
      expect(placed.blocks.find(({ id }) => id === "spend")).toMatchObject({
        column: 0,
        columns: 7,
        row: hidden.some((id) => id === "load") ? 4 : 5,
      });
    }
  });

  test("a compact row with a custom span keeps the saved placement", () => {
    for (const id of ["worktree", "deploy"] as const) {
      const original = placeBlocks(
        { ...defaultLayout, span: { [id]: { columns: 7, rows: 1 } } },
        all,
      );
      const placed = besideLimits(original);
      expect(placed.blocks.find((block) => block.id === id)).toEqual(
        original.blocks.find((block) => block.id === id),
      );
      expect(placed.blocks.find((block) => block.id === "spend")).toMatchObject(
        { column: 0, columns: 7 },
      );
    }
  });
});

test("legacy Usage is hidden only if both old cards were hidden", () => {
  for (const hidden of [[], ["models"], ["spend"], ["models", "spend"]]) {
    expect(normalizeLayout({ hidden }).hidden).toEqual(
      hidden.length === 2 ? ["spend"] : [],
    );
  }
  expect(normalizeLayout({ version: 2, hidden: ["spend"] }).hidden).toEqual([
    "spend",
  ]);
});
