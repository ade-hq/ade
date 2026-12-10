import { describe, expect, it } from "vitest";
import { createKept, sameStamp } from "./kept";

describe("kept answers", () => {
  it("returns what an owner last wrote for a key under the same stamp", () => {
    const kept = createKept<string>();
    const owner = {};
    const stamp = [[1], 2];
    expect(kept.read(owner, "project", stamp)).toBeUndefined();
    kept.write(owner, "project", stamp, "first");
    kept.write(owner, "project", stamp, "second");
    expect(kept.read(owner, "project", stamp)).toBe("second");
    expect(kept.read(owner, "other", stamp)).toBeUndefined();
  });

  it("drops an answer when the accounts list or the revision has changed", () => {
    const kept = createKept<string>();
    const owner = {};
    const list = [{ id: "a" }];
    kept.write(owner, "project", [list, 1], "first");
    expect(kept.read(owner, "project", [list, 1])).toBe("first");
    // An accounts event or a new snapshot replaces the list; a revision moves.
    expect(kept.read(owner, "project", [[{ id: "a" }], 1])).toBeUndefined();
    expect(kept.read(owner, "project", [list, 2])).toBeUndefined();
  });

  it("starts empty for a new owner, as a new source does", () => {
    const kept = createKept<number>();
    kept.write({}, "project", [], 1);
    expect(kept.read({}, "project", [])).toBeUndefined();
  });

  it("compares stamps part by part", () => {
    const part = {};
    expect(sameStamp([part, 1], [part, 1])).toBe(true);
    expect(sameStamp([part, 1], [{}, 1])).toBe(false);
    expect(sameStamp([part], [part, 1])).toBe(false);
  });
});
