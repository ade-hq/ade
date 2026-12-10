import { describe, expect, it } from "vitest";
import { createKept } from "./kept";

describe("kept answers", () => {
  it("returns what an owner last wrote for a key, and nothing for another", () => {
    const kept = createKept<string>();
    const owner = {};
    expect(kept.read(owner, "project")).toBeUndefined();
    kept.write(owner, "project", "first");
    kept.write(owner, "project", "second");
    expect(kept.read(owner, "project")).toBe("second");
    expect(kept.read(owner, "other")).toBeUndefined();
  });

  it("starts empty for a new owner, as a new connection does", () => {
    const kept = createKept<number>();
    kept.write({}, "project", 1);
    expect(kept.read({}, "project")).toBeUndefined();
  });
});
