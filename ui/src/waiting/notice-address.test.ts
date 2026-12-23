// The address of a notice's row, as the core writes it (`waiting_address` in
// crates/ade-core/src/remote/mod.rs), for the window and a paired phone alike.
import { expect, test } from "vitest";
import { rowOf } from "./waiting";

const row = "01a254bc-f780-7041-8041-000000000210";

test("the row is read from the address the core writes", () => {
  expect(rowOf(`?section=overview&waiting=${row}`)).toBe(row);
});

test("an address without a row names none", () => {
  expect(rowOf("?section=overview")).toBeUndefined();
  expect(rowOf("?section=overview&waiting=")).toBeUndefined();
  expect(rowOf("")).toBeUndefined();
});
