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
      "deploy",
      "models",
      "pm",
      "waiting",
      "strictness",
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
      deploy: [5, 0, 1, 12],
      models: [6, 0, 1, 12],
      spend: [7, 0, 1, 12],
    });
    expect(rows).toEqual([
      "minmax(max-content, auto)",
      "max-content",
      "minmax(max-content, auto)",
      "max-content",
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
  test("Models can follow Deploy in the narrow column without changing reading order", () => {
    const original = placeBlocks(defaultLayout, all);
    const below = besideLimits(original, "below");
    const beside = besideLimits(original, "beside");
    const at = (result: typeof original, id: BlockId) =>
      result.blocks.find((block) => block.id === id);

    expect(at(below, "limits")).toMatchObject({ rows: 4 });
    expect(at(below, "deploy")).toMatchObject({ columns: 7, fillTrack: true });
    expect(at(below, "models")).toMatchObject({ columns: 12 });
    expect(below.rows[5]).toBe("minmax(max-content, 1fr)");

    expect(at(beside, "limits")).toMatchObject({ rows: 5 });
    expect(at(beside, "deploy")).toMatchObject({
      columns: 7,
      fillTrack: false,
    });
    expect(at(beside, "models")).toMatchObject({
      row: 6,
      columns: 7,
      fillTrack: false,
    });
    expect(beside.rows[6]).toBe("minmax(max-content, 1fr)");
    expect(beside.blocks.map(({ id }) => id)).toEqual(
      original.blocks.map(({ id }) => id),
    );
  });

  test("a project without Deploy or Models keeps its three compact rows", () => {
    for (const absent of ["deploy", "models"] as const) {
      const original = placeBlocks(defaultLayout, (id) => id !== absent);
      const below = besideLimits(original, "below");
      const beside = besideLimits(original, "beside");
      expect(beside).toEqual(below);
      const last = absent === "deploy" ? "models" : "deploy";
      expect(beside.blocks.find(({ id }) => id === last)).toMatchObject({
        columns: 7,
        fillTrack: true,
      });
    }
  });

  test("Expense can share the column only when it follows Models there", () => {
    const original = placeBlocks(defaultLayout, all);
    expect(besideLimits(original, "below").spendColumn).toBeUndefined();

    const beside = besideLimits(original, "beside");
    expect(beside.spendColumn).toEqual({
      columns: 7,
      limitRows: 6,
      rows: original.rows.map((track, index) =>
        index === 7 ? "minmax(max-content, 1fr)" : track,
      ),
    });
    expect(beside.blocks.at(-1)).toMatchObject({ id: "spend", columns: 12 });

    const noDeploy = placeBlocks(defaultLayout, (id) => id !== "deploy");
    expect(besideLimits(noDeploy, "below").spendColumn).toMatchObject({
      columns: 7,
      limitRows: 5,
    });
    const customExpense = placeBlocks(
      { ...defaultLayout, span: { spend: { columns: 8, rows: 1 } } },
      all,
    );
    expect(besideLimits(customExpense, "beside").spendColumn).toBeUndefined();
  });

  test("a compact row with a custom span keeps the saved placement", () => {
    const original = placeBlocks(
      { ...defaultLayout, span: { deploy: { columns: 7, rows: 1 } } },
      all,
    );
    expect(besideLimits(original, "beside")).toBe(original);
  });
});
