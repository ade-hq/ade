import { expect, test } from "vitest";
import { resolveRegistry, type Registry } from "./registry";

const registry = {
  version: 1,
  entries: [
    { id: "last", titleKey: "last", order: 3, hideable: false },
    { id: "middle", titleKey: "middle", order: 1, hideable: true },
    { id: "new", titleKey: "new", order: 2, hideable: true },
    { id: "first", titleKey: "first", order: 0, hideable: false },
  ],
} satisfies Registry<{
  id: string;
  titleKey: string;
  order: number;
  hideable: boolean;
}>;

test("registry defaults use the declared order", () => {
  expect(resolveRegistry(registry, null).map((entry) => entry.id)).toEqual([
    "first",
    "middle",
    "new",
    "last",
  ]);
});

test("saved order drops unknown and repeated IDs and inserts new entries after their default predecessor", () => {
  const saved = { order: ["stale", "last", "middle", "first", "middle"] };
  expect(resolveRegistry(registry, saved).map((entry) => entry.id)).toEqual([
    "last",
    "middle",
    "new",
    "first",
  ]);
});

test("an unknown first ID does not pull the last default to the front", () => {
  const saved = { order: ["stale", "first"] };
  expect(resolveRegistry(registry, saved).map((entry) => entry.id)).toEqual([
    "first",
    "middle",
    "new",
    "last",
  ]);
});

test("a layout can hide optional entries and keeps required entries available", () => {
  const saved = { hidden: ["stale", "last", "middle"] };
  expect(resolveRegistry(registry, saved).map((entry) => entry.id)).toEqual([
    "first",
    "new",
    "last",
  ]);
});

test("a layout saved with renamed IDs keeps its order and hidden entries", () => {
  const renamed = {
    ...registry,
    renamed: { old: "middle", oneOfTwo: "new", otherOfTwo: "new" },
  };
  // The old ID's place in the order and its hiding go to its successor.
  expect(
    resolveRegistry(renamed, { order: ["last", "old", "first"] }).map(
      (entry) => entry.id,
    ),
  ).toEqual(["last", "middle", "new", "first"]);
  expect(
    resolveRegistry(renamed, { hidden: ["old"] }).map((entry) => entry.id),
  ).toEqual(["first", "new", "last"]);
  // An entry that replaced two stays while either of them was shown.
  expect(
    resolveRegistry(renamed, { hidden: ["oneOfTwo"] }).map((entry) => entry.id),
  ).toEqual(["first", "middle", "new", "last"]);
  expect(
    resolveRegistry(renamed, { hidden: ["oneOfTwo", "otherOfTwo"] }).map(
      (entry) => entry.id,
    ),
  ).toEqual(["first", "middle", "last"]);
  // A layout saved after the rename reads as it is.
  expect(
    resolveRegistry(renamed, { hidden: ["new"] }).map((entry) => entry.id),
  ).toEqual(["first", "middle", "last"]);
});
