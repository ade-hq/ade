import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";
import { suppressTerminalReplies } from "./queries";

it("swallows every CSI, DCS and OSC query using xterm's real parser", async () => {
  const terminal = new Terminal();
  const replies: string[] = [];
  const unhandled: string[] = [];
  const probe = (name: string) => () => {
    unhandled.push(name);
    return false;
  };
  try {
    terminal.onData((data) => replies.push(data));
    const csi = [
      [{ final: "n" }, "5n"],
      [{ final: "n" }, "6n"],
      [{ prefix: "?", final: "n" }, "?6n"],
      [{ final: "c" }, "c"],
      [{ prefix: ">", final: "c" }, ">c"],
      [{ prefix: ">", final: "q" }, ">q"],
      [{ intermediates: "$", final: "p" }, "4$p"],
      [{ prefix: "?", intermediates: "$", final: "p" }, "?7$p"],
      [{ final: "t" }, "18t"],
    ] as const;
    for (const [identifier, sequence] of csi)
      terminal.parser.registerCsiHandler(identifier, probe(sequence));
    terminal.parser.registerDcsHandler(
      { intermediates: "$", final: "q" },
      probe("DCS"),
    );
    for (const id of [4, 10, 11, 12, 52])
      terminal.parser.registerOscHandler(id, probe(`OSC ${id}`));
    suppressTerminalReplies(terminal.parser);
    // Deliberately split escape sequences across writes. The real parser
    // reassembles them in snapshots, replay and live output alike.
    async function write(text: string) {
      await new Promise<void>((done) => terminal.write(text, done));
    }
    for (const [, sequence] of csi) {
      await write("\x1b[");
      await write(sequence);
    }
    await write("\x1bP$qm\x1b\\");
    await write(
      "\x1b]4;0;?\x07\x1b]10;?\x07\x1b]11;?\x07\x1b]12;?\x07\x1b]52;c;?\x07",
    );
    expect(replies).toEqual([]);
    expect(unhandled).toEqual([]);
    await write("\x1b]4;0;#ffffff\x07visible");
    expect(unhandled).toEqual(["OSC 4"]);
    expect(terminal.buffer.active.getLine(0)?.translateToString(true)).toBe(
      "visible",
    );
  } finally {
    terminal.dispose();
  }
});

it("leaves the question for mode 2026 to the core, in either state", async () => {
  const terminal = new Terminal();
  const replies: string[] = [];
  try {
    terminal.onData((data) => replies.push(data));
    suppressTerminalReplies(terminal.parser);
    await new Promise<void>((done) =>
      terminal.write(
        "\x1b[?2026$p\x1b[?2026h\x1b[?2026$p\x1b[?2026l\x1b[?2026$p",
        done,
      ),
    );
    expect(replies).toEqual([]);
  } finally {
    terminal.dispose();
  }
});
