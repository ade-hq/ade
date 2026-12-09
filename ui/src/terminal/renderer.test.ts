import { expect, it, vi } from "vitest";
import { selectRenderer } from "./renderer";

it("selects DOM with the override even when WebGL would load", async () => {
  const enableWebgl = vi.fn(async () => {});
  const setRenderer = vi.fn();

  await selectRenderer("dom", enableWebgl, setRenderer);

  expect(setRenderer.mock.calls).toEqual([["dom"]]);
  expect(enableWebgl).not.toHaveBeenCalled();
});

it("falls back to DOM when WebGL is unavailable", async () => {
  const setRenderer = vi.fn();
  await selectRenderer(
    "",
    async () => {
      throw new Error("WebGL unavailable");
    },
    setRenderer,
  );

  expect(setRenderer.mock.calls).toEqual([["dom"]]);
});

it("selects WebGL by default and falls back on context loss", async () => {
  const setRenderer = vi.fn();
  let loseContext: (() => void) | undefined;
  await selectRenderer(
    "",
    async (onContextLoss) => {
      loseContext = onContextLoss;
    },
    setRenderer,
  );

  expect(setRenderer.mock.calls).toEqual([["webgl"]]);
  loseContext?.();
  expect(setRenderer.mock.calls).toEqual([["webgl"], ["dom"]]);
});
