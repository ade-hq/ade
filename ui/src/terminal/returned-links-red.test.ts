// ADE-465, a probe that does not merge: what the presses of
// returned-links.test.ts give on a snapshot that has lost something. Each value
// that differs from that case is one it would be red on.
import { readFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { expect, it } from "vitest";
import { linkAt } from "./links";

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

async function presses(snapshot: string) {
  const terminal = new Terminal({ ...returned.size, scrollback: 1_000 });
  await new Promise<void>((resolve) => terminal.write(snapshot, resolve));
  const buffer = terminal.buffer.active;
  const rows = Array.from({ length: buffer.length }, (_, row) =>
    (buffer.getLine(row)?.translateToString() ?? "").trimEnd(),
  );
  const found = [
    "500 kB, see h",
    `${site}release`,
    `${site}pr`,
    "128 modules",
    "ok notes",
  ].map((words) => {
    const row = rows.findIndex((text) => text.includes(words));
    const column = (rows[row]?.indexOf(words) ?? 0) + words.length - 1;
    return linkAt(terminal, column, row)?.value;
  });
  terminal.dispose();
  return found;
}

const whole = [
  `${site}builds/2041/sizes.html?sort=size`,
  `${site}releases/2041/index.html?channel=preview#notes`,
  `${site}previews/2041/index.html?lang=en`,
  `${site}builds/2041/log.html`,
  `${site}builds/2041/notes.html`,
];

it("gives every address on the snapshot as it is", async () => {
  expect(await presses(returned.snapshot)).toEqual(whole);
});

it("gives no address behind a label without its link", async () => {
  const bare = returned.snapshot
    .split("\x1b]8;;")
    .map((part, index) =>
      index ? part.slice(part.indexOf("\x1b\\") + 2) : part,
    )
    .join("");
  expect(await presses(bare)).toEqual([
    ...whole.slice(0, 3),
    undefined,
    undefined,
  ]);
});

it("gives half an address without the wrap over the border", async () => {
  const cut = returned.snapshot.replace(" \b\x1b[X", "\r\n");
  expect(await presses(cut)).toEqual([
    whole[0],
    `${site}release`,
    ...whole.slice(2),
  ]);
});
