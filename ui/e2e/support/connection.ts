// The connection of a window to its core, which a case ends and gives back.
// `page.addInitScript(breakable)` goes after the fake core's own bridge.
import type { Page } from "@playwright/test";

/** Around the fake core's bridge: an end of the connection, and the way back. */
export function breakable() {
  type Message = { index: number; message: unknown };
  const bridge = (
    window as unknown as {
      __TAURI_INTERNALS__: {
        transformCallback(callback: (message: unknown) => void): number;
        invoke(command: string, args: unknown): Promise<unknown>;
      };
    }
  ).__TAURI_INTERNALS__;
  const { invoke, transformCallback } = bridge;
  const ends = new Map<number, () => void>();
  let away = false;
  let end: (() => void) | undefined;
  bridge.transformCallback = (callback) => {
    let next = 0;
    const id = transformCallback((message) => {
      next = (message as Message).index + 1;
      callback(message);
    });
    ends.set(id, () => {
      const said = new TextEncoder().encode(
        JSON.stringify({ reason: "io", detail: "dropped by the test" }),
      );
      callback({ index: next, message: new Uint8Array([0xff, ...said]) });
    });
    return id;
  };
  bridge.invoke = async (command, args) => {
    if (command === "core_open") {
      if (away) throw new Error("the core is not reachable");
      end = ends.get((args as { channel: { id: number } }).channel.id);
    }
    return invoke(command, args);
  };
  Object.assign(window, {
    ADE_LINE: (on: boolean) => {
      away = !on;
      if (away) end?.();
    },
  });
}

export const line = (page: Page, on: boolean) =>
  page.evaluate(
    (value) =>
      (window as unknown as { ADE_LINE: (on: boolean) => void }).ADE_LINE(
        value,
      ),
    on,
  );
