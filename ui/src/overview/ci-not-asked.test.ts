// ADE-665: a page that closed its connection by itself has no cause to name, only no core. The CI
// card took that for a load that goes on, while every other card said that it has no data.
import { expect, test } from "vitest";
import { ciNotAsked } from "./CiCard";
import type { CiReadState } from "./overview-source";

const states: CiReadState[] = [
  "loading",
  "unavailable",
  "ready",
  "not_github",
  "connect_github",
];

test("without a core the card says so, unless the runs were read", () => {
  expect(states.filter((state) => ciNotAsked(true, state))).toEqual([
    "loading",
    "unavailable",
  ]);
  expect(states.filter((state) => ciNotAsked(false, state))).toEqual([]);
  // The demo has no state.
  expect(ciNotAsked(true, undefined)).toBe(false);
});
