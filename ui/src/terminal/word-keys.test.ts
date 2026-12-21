import { expect, it } from "vitest";
import type { KeyLike } from "../actions/keys";
import { wordMove } from "./word-keys";

const press = (fields: Partial<KeyLike>): KeyLike => ({
  key: "ArrowLeft",
  code: "ArrowLeft",
  ctrlKey: false,
  metaKey: false,
  shiftKey: false,
  altKey: true,
  ...fields,
});

it("moves by word with Option and an arrow on a Mac", () => {
  expect(wordMove(press({}), "mac")).toBe("\x1bb");
  expect(
    wordMove(press({ key: "ArrowRight", code: "ArrowRight" }), "mac"),
  ).toBe("\x1bf");
});

it("leaves every other key and every other system to xterm", () => {
  expect(wordMove(press({}), "other")).toBeUndefined();
  expect(wordMove(press({ altKey: false }), "mac")).toBeUndefined();
  for (const modifier of ["ctrlKey", "metaKey", "shiftKey"] as const)
    expect(wordMove(press({ [modifier]: true }), "mac")).toBeUndefined();
  expect(
    wordMove(press({ key: "ArrowUp", code: "ArrowUp" }), "mac"),
  ).toBeUndefined();
  expect(wordMove(press({ key: "∫", code: "KeyB" }), "mac")).toBeUndefined();
});
