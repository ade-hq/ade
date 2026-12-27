import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";

it("rewrites a cell after moving back two tab stops", async () => {
  const terminal = new Terminal({ cols: 24, rows: 4 });
  try {
    // The core's snapshot test in pty/screen.rs uses this same stream.
    await new Promise<void>((resolve) =>
      terminal.write("0123456789abcdefghi\x1b[2ZX", resolve),
    );
    const buffer = terminal.buffer.active;
    const text = buffer.getLine(0)?.translateToString(true);
    expect(text).toBe("01234567X9abcdefghi");
    expect(buffer.cursorX).toBe(9);
    expect(buffer.cursorY).toBe(0);
  } finally {
    terminal.dispose();
  }
});
