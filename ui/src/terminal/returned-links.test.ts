import { readFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";
import { linkAt } from "./links";

// The core's own case holds this snapshot to its bytes
// (crates/ade-core/src/pty/screen.rs).
const returned = JSON.parse(
  readFileSync(
    new URL(
      "../../../crates/ade-core/tests/fixtures/terminal/returned-history.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as { size: { cols: number; rows: number }; snapshot: string };

const site = "https://example.com/";

it("finds every link whole in a terminal somebody came back to", async () => {
  const terminal = new Terminal({ ...returned.size, scrollback: 1_000 });
  await new Promise<void>((resolve) =>
    terminal.write(returned.snapshot, resolve),
  );
  const buffer = terminal.buffer.active;
  const rows = Array.from({ length: buffer.length }, (_, row) =>
    (buffer.getLine(row)?.translateToString() ?? "").trimEnd(),
  );
  /** How far down the words are and the link under their last cell. */
  const press = (words: string) => {
    const row = rows.findIndex((text) => text.includes(words));
    const column = (rows[row]?.indexOf(words) ?? 0) + words.length - 1;
    const link = linkAt(terminal, column, row);
    return [row - buffer.baseY, link?.value, link?.label];
  };

  // Addresses that go on in the next row, pressed on their first one: in the
  // history, over the border to the screen and on the screen.
  expect(press("500 kB, see h")).toEqual([
    -7,
    `${site}builds/2041/sizes.html?sort=size`,
    undefined,
  ]);
  expect(press(`${site}release`)).toEqual([
    -1,
    `${site}releases/2041/index.html?channel=preview#notes`,
    undefined,
  ]);
  expect(press(`${site}pr`)).toEqual([
    3,
    `${site}previews/2041/index.html?lang=en`,
    undefined,
  ]);

  // Labels, in the history and on the screen.
  expect(press("128 modules")).toEqual([
    -8,
    `${site}builds/2041/log.html`,
    "128 modules",
  ]);
  expect(press("ok notes")).toEqual([
    1,
    `${site}builds/2041/notes.html`,
    "notes",
  ]);
  terminal.dispose();
});
