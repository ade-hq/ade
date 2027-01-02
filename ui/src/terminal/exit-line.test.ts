import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";
import { lastError } from "./exit-line";

it("leaves the exit detail empty when the transcript has no error line", async () => {
  const terminal = new Terminal();
  try {
    await new Promise<void>((resolve) => {
      terminal.write("Starting…\r\n\x1b[32mSession closed\x1b[0m\r\n", resolve);
    });
    expect(lastError(terminal.buffer.active)).toBeUndefined();
  } finally {
    terminal.dispose();
  }
});
