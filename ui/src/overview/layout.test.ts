// The overview layout (ADE-11 base): a stored layout is made safe, new blocks
// take their default place, and the default places the blocks as the overview
// always stood at 1440.
import { describe, expect, test } from "vitest";
import { blockIds, type BlockId } from "./blocks";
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
      "deploy",
      "models",
      "pm",
      "waiting",
      "spend",
    ] satisfies BlockId[]);
    expect(new Set(layout.order).size).toBe(blockIds.length);
    // The PM block cannot be hidden; unknown ids go.
    expect(layout.hidden).toEqual(["models"]);
    // Sizes stay inside the grid and the block's minimum.
    expect(layout.span).toEqual({ worktree: { columns: 12, rows: 1 } });
  });
});

describe("placeBlocks", () => {
  test("the default stands as the overview always did at 1440", () => {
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
      ci: [1, 0, 1, 7],
      limits: [1, 7, 1, 5],
      worktree: [2, 0, 2, 6],
      load: [2, 6, 1, 6],
      deploy: [3, 6, 1, 6],
      models: [4, 0, 1, 7],
      spend: [4, 7, 1, 5],
    });
    // The deploy row takes its own height; the others share the rest.
    expect(rows).toEqual(["auto", "auto", "auto", "min-content", "auto"]);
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
      row: 1,
      column: 0,
    });
  });
});
