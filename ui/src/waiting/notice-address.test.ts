// The address of a notice's row, as the core writes it (`waiting_address` in
// crates/ade-core/src/remote/mod.rs), for the window and a paired phone alike.
import { expect, test } from "vitest";
import { noticeOf, rowOf, tabOf } from "./waiting";

const row = "01a254bc-f780-7041-8041-000000000210";

test("the row is read from the address the core writes", () => {
  expect(rowOf(`?section=overview&waiting=${row}`)).toBe(row);
});

test("an address without a row names none", () => {
  expect(rowOf("?section=overview")).toBeUndefined();
  expect(rowOf("?section=overview&waiting=")).toBeUndefined();
  expect(rowOf("")).toBeUndefined();
});

test("a wait's own id leaves its row readable", () => {
  expect(
    rowOf(`?section=overview&waiting=${row}&wait=permission%3A3%3Arequest-1`),
  ).toBe(row);
});

test("a wait is named only beside its row", () => {
  const address = `?section=overview&waiting=${row}`;
  expect(noticeOf(`${address}&wait=permission%3A3%3Arequest-1`)).toEqual({
    id: row,
    wait: "permission:3:request-1",
  });
  expect(noticeOf(address)).toEqual({ id: row });
  expect(noticeOf("?section=overview&wait=limit%3A3%3A1")).toBeUndefined();
});

test("the notice of a finished turn names a tab, and a row does not", () => {
  const project = "01a254bc-f780-7001-8001-000000000001";
  expect(tabOf(`?project=${project}&tab=worktree&terminal=${row}`)).toEqual({
    projectId: project,
    terminalId: row,
  });
  expect(tabOf(`?section=overview&waiting=${row}`)).toBeUndefined();
  expect(tabOf(`?project=${project}`)).toBeUndefined();
});
