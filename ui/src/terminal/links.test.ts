import { readFileSync } from "node:fs";
import { Terminal } from "@xterm/xterm";
import { describe, expect, it } from "vitest";
import { splitPlace } from "../output/detect";
import { linkAt, linkPress, linksAt, wholeLinksAt, type Press } from "./links";

// Claude Code 2.1.358 in plain tabs of the real core, with a stand-in for the
// model (ADE-697). At 100 columns the folder it ran in and two lines of its own
// notice are replaced by words of the same length; the answer is as recorded.
const recordings = JSON.parse(
  readFileSync(
    new URL(
      "../../../crates/ade-core/tests/fixtures/terminal/claude-rows.json",
      import.meta.url,
    ),
    "utf8",
  ),
) as { size: { cols: number; rows: number }; output: string }[];

async function recorded(cols: number): Promise<Terminal> {
  const recording = recordings.find(({ size }) => size.cols === cols);
  const terminal = new Terminal(recording?.size);
  await new Promise<void>((resolve) =>
    terminal.write(recording?.output ?? "", resolve),
  );
  return terminal;
}

type Row = {
  text: string;
  wrapped?: boolean;
  /** OSC 8 links: the first and the last cell, and the address by its number. */
  own?: [from: number, to: number, address: number][];
};

/** A terminal's cells, as far as the links read them. */
function screen(cols: number, rows: Row[], addresses: string[] = []): Terminal {
  const lines = rows.map(({ text, wrapped = false, own = [] }) => {
    const cells: object[] = [];
    const put = (chars: string, width: number) => {
      const x = cells.length;
      const urlId = own.find(([from, to]) => from <= x && x <= to)?.[2];
      cells.push({
        getChars: () => chars,
        getWidth: () => width,
        hasExtendedAttrs: () => urlId !== undefined,
        extended: { urlId },
      });
    };
    for (const char of text) {
      const wide = /\p{Script=Han}/u.test(char);
      put(char, wide ? 2 : 1);
      if (wide) put("", 0);
    }
    while (cells.length < cols) put("", 1);
    return {
      isWrapped: wrapped,
      length: cells.length,
      getCell: (x: number, into: object = {}) => Object.assign(into, cells[x]),
    };
  });
  return {
    cols,
    rows: rows.length,
    buffer: {
      active: {
        length: lines.length,
        getLine: (y: number) => lines[y],
        getNullCell: () => ({}),
      },
    },
    _core: {
      _oscLinkService: {
        getLinkData: (id: number) => ({ uri: addresses[id - 1] }),
      },
    },
  } as unknown as Terminal;
}

const values = (terminal: Terminal, row = 0) =>
  linksAt(terminal, row).map(({ kind, value }) => [kind, value]);

describe("links in the terminal's rows", () => {
  it("finds an address and a path in the cells they stand in", () => {
    const text = "See https://example.org/a. and src/app.ts:42:7: error";
    expect(linksAt(screen(80, [{ text }]), 0)).toEqual([
      {
        kind: "link",
        value: "https://example.org/a",
        range: { start: { x: 5, y: 1 }, end: { x: 25, y: 1 } },
        own: false,
      },
      {
        kind: "path",
        value: "src/app.ts:42:7",
        range: { start: { x: 32, y: 1 }, end: { x: 46, y: 1 } },
        own: false,
      },
    ]);
  });

  it("finds a wrapped address whole from each of its rows", () => {
    const terminal = screen(20, [
      { text: "go https://example.o" },
      { text: "rg/long/path", wrapped: true },
    ]);
    const whole = {
      value: "https://example.org/long/path",
      range: { start: { x: 4, y: 1 }, end: { x: 12, y: 2 } },
    };
    for (const row of [0, 1])
      expect(linksAt(terminal, row)).toEqual([expect.objectContaining(whole)]);
    expect(linkAt(terminal, 3, 0)).toMatchObject(whole);
    expect(linkAt(terminal, 11, 1)).toMatchObject(whole);
    expect(linkAt(terminal, 2, 0)).toBeUndefined();
    expect(linkAt(terminal, 12, 1)).toBeUndefined();
  });

  it("counts a wide sign as two cells", () => {
    const [link] = linksAt(screen(40, [{ text: "漢字 src/app.ts:4" }]), 0);
    expect(link?.range).toEqual({
      start: { x: 6, y: 1 },
      end: { x: 17, y: 1 },
    });
  });

  it("names the words of a link that hide its address", () => {
    const terminal = screen(
      60,
      [
        {
          text: "Guide https://example.org/",
          own: [
            [0, 4, 1],
            [6, 25, 2],
          ],
        },
      ],
      ["https://example.org/guide", "https://example.org"],
    );
    const links = linksAt(terminal, 0);
    expect(links.map(({ value, label, own }) => [value, label, own])).toEqual([
      ["https://example.org/guide", "Guide", true],
      ["https://example.org", undefined, true],
    ]);
  });

  it("has the whole address on each row that Claude Code broke it over", async () => {
    const value =
      "https://example.org/reports/2041/the-second-quarter/" +
      "everything-that-changed-since-the-first-release/" +
      "notes-for-the-people-who-use-it.html?lang=en";
    for (const [cols, rows] of [
      [41, [8, 9, 10, 11]],
      [100, [19, 20]],
    ] as const) {
      const terminal = await recorded(cols);
      for (const row of rows)
        expect(linkAt(terminal, 10, row)).toMatchObject({ value, own: true });
      terminal.dispose();
    }
  });

  it("reads a file address as a path, with the place its words name", () => {
    const file = (text: string, address: string) =>
      values(screen(40, [{ text, own: [[0, text.length - 1, 1]] }], [address]));
    expect(file("app.ts:42", "file:///work/%D0%9C%D0%BE%D0%B8/app.ts")).toEqual(
      [["path", "/work/Мои/app.ts:42"]],
    );
    expect(file("app.ts", "file:///C:/work/app.ts")).toEqual([
      ["path", "C:/work/app.ts"],
    ]);
    const broken = "file:///work/a%0Ab";
    expect(file("a", broken)).toEqual([["link", broken]]);
  });

  it("finds a path in a command after a prompt", () => {
    expect(values(screen(40, [{ text: "$ vim src/app.ts:4" }]))).toEqual([
      ["path", "src/app.ts:4"],
    ]);
  });

  it.each([
    ["src/app.ts:42:7", "src/app.ts:42:7"],
    ["src/app.ts:42: error", "src/app.ts:42"],
    ["src/app.ts:42:const x", "src/app.ts:42"],
    ["src/app.ts:42:7:const x", "src/app.ts:42:7"],
    ["src/app.ts:42-50: note", "src/app.ts:42-50"],
    ["see src/app.ts:42.", "src/app.ts:42"],
    ["'Мои заметки/план.md':3", "Мои заметки/план.md:3"],
  ])("cuts what goes on after the place in %s", (text, value) => {
    expect(values(screen(60, [{ text }]))).toEqual([["path", value]]);
  });
});

describe("a path that the program broke into lines itself", () => {
  /** The links of a row, and the paths that were asked for on the way. */
  async function whole(terminal: Terminal, row: number, files: string[]) {
    const asked: string[] = [];
    const links = await wholeLinksAt(terminal, row, ({ value }) => {
      asked.push(value);
      return Promise.resolve(files.includes(splitPlace(value).path));
    });
    return { links, asked };
  }
  const found = async (terminal: Terminal, row: number, files: string[]) =>
    (await whole(terminal, row, files)).links.map(({ value }) => value);

  const path = "/work/demo/docs/reports/2041/notes.md";
  const broken = () =>
    screen(20, [
      { text: "Saved in /work/demo/" },
      { text: "  docs/reports/2041/" },
      { text: "  notes.md:42. More" },
      { text: "  src/app.ts" },
    ]);

  it("is one link from each of its rows when its file is there", async () => {
    for (const row of [0, 1, 2]) {
      const { links, asked } = await whole(broken(), row, [path]);
      expect(links).toEqual([
        {
          kind: "path",
          value: `${path}:42`,
          range: { start: { x: 10, y: 1 }, end: { x: 13, y: 3 } },
          own: false,
        },
      ]);
      expect(asked).toEqual([`${path}:42`]);
    }
    expect(await found(broken(), 3, [path])).toEqual(["src/app.ts"]);
  });

  it("stays in pieces when there is no file", async () => {
    for (const row of [0, 1, 2, 3])
      expect((await whole(broken(), row, [])).links).toEqual(
        linksAt(broken(), row),
      );
  });

  it("does not make one of two paths in two rows", async () => {
    const terminal = screen(14, [
      { text: "- src/first.ts" },
      { text: "  src/other.ts" },
    ]);
    const files = ["src/first.ts", "src/other.ts"];
    expect(await found(terminal, 0, files)).toEqual(["src/first.ts"]);
    expect(await found(terminal, 1, files)).toEqual(["src/other.ts"]);
  });

  it("ends where its file does, though the line goes to the edge", async () => {
    const terminal = screen(15, [
      { text: "In src/reports/" },
      { text: "  annual2041.md" },
      { text: "  and more" },
    ]);
    const files = ["src/reports/annual2041.md"];
    for (const row of [0, 1])
      expect(await found(terminal, row, files)).toEqual(files);
  });

  it("asks only for a line up to the edge and an indented one", async () => {
    const short = [{ text: "In src/reports/a" }, { text: "  nnual.md" }];
    const flush = [{ text: "In src/reports/a" }, { text: "nnual.md" }];
    const files = ["src/reports/annual.md"];
    expect((await whole(screen(17, short), 0, files)).asked).toEqual([]);
    expect((await whole(screen(16, flush), 0, files)).asked).toEqual([]);
    expect((await whole(screen(16, short), 0, files)).asked).toEqual(files);
  });

  it.each([
    {
      cols: 41,
      ranges: [
        { start: { x: 3, y: 4 }, end: { x: 28, y: 7 } },
        { start: { x: 3, y: 24 }, end: { x: 28, y: 27 } },
      ],
    },
    {
      cols: 100,
      ranges: [
        // In a list, where the next row is indented by four spaces.
        { start: { x: 9, y: 14 }, end: { x: 55, y: 15 } },
        { start: { x: 3, y: 17 }, end: { x: 47, y: 18 } },
        { start: { x: 3, y: 28 }, end: { x: 47, y: 29 } },
      ],
    },
  ])("is whole as Claude Code broke it at $cols columns", async (at) => {
    const terminal = await recorded(at.cols);
    const value =
      "/home/user/project/demo/docs/reports/2041/the-second-quarter/" +
      "everything-that-changed-since-the-first-release/" +
      "notes-for-the-people-who-use-it.md";
    for (const range of at.ranges)
      for (let { y } = range.start; y <= range.end.y; y++)
        expect((await whole(terminal, y - 1, [value])).links).toEqual([
          { kind: "path", value, range, own: false },
        ]);
    terminal.dispose();
  });

  it("leaves an address in its lines", async () => {
    const terminal = screen(20, [
      { text: "https://example.org/" },
      { text: "  docs/notes.md" },
    ]);
    const { links, asked } = await whole(terminal, 0, []);
    expect(links).toEqual(linksAt(terminal, 0));
    expect(asked).toEqual([]);
  });
});

it.each([
  ["src/app.ts", { path: "src/app.ts" }],
  ["src/app.ts:42", { path: "src/app.ts", place: { line: 42 } }],
  ["src/app.ts:42:7", { path: "src/app.ts", place: { line: 42, column: 7 } }],
  ["src/app.ts:42-50", { path: "src/app.ts", place: { line: 42 } }],
  ["C:\\src\\app.ts:3", { path: "C:\\src\\app.ts", place: { line: 3 } }],
  ["src/app.ts:0", { path: "src/app.ts" }],
  ["src/app.ts:99999999999", { path: "src/app.ts" }],
])("splits the place from %s", (value, expected) => {
  expect(splitPlace(value)).toEqual(expected);
});

describe("whose press on a link it is", () => {
  const press = (keys: Partial<Press> = {}): Press => ({
    button: 0,
    detail: 1,
    ctrlKey: false,
    metaKey: false,
    shiftKey: false,
    altKey: false,
    ...keys,
  });
  const other = false;
  const mac = true;

  it("is ADE's while the program does not take the mouse", () => {
    expect(linkPress(press(), other, false)).toBe("menu");
    expect(linkPress(press({ ctrlKey: true }), other, false)).toBe("open");
    expect(linkPress(press(), mac, false)).toBe("menu");
    expect(linkPress(press({ metaKey: true }), mac, false)).toBe("open");
    // Ctrl with a click is a Mac's right click.
    expect(linkPress(press({ ctrlKey: true }), mac, false)).toBeUndefined();
  });

  it("is the program's while it takes the mouse, but for the selection key", () => {
    for (const system of [other, mac])
      for (const keys of [{}, { ctrlKey: true }, { metaKey: true }])
        expect(linkPress(press(keys), system, true)).toBeUndefined();
    expect(linkPress(press({ shiftKey: true }), other, true)).toBe("menu");
    expect(linkPress(press({ altKey: true }), mac, true)).toBe("menu");
    expect(linkPress(press({ shiftKey: true }), mac, true)).toBeUndefined();
    expect(linkPress(press({ altKey: true }), other, true)).toBeUndefined();
  });

  it("selects with Shift, a second click and another button", () => {
    for (const keys of [{ shiftKey: true }, { detail: 2 }, { button: 2 }])
      expect(linkPress(press(keys), other, false)).toBeUndefined();
    const second = press({ shiftKey: true, detail: 2 });
    expect(linkPress(second, other, true)).toBeUndefined();
  });

  it.each([false, true])(
    "routes web presses with mouse capture %s",
    (taken) => {
      for (const system of [other, mac]) {
        const open = system === mac ? { metaKey: true } : { ctrlKey: true };
        const selection =
          system === mac ? { altKey: true } : { shiftKey: true };
        expect(linkPress(press(), system, taken, "web")).toBe("open");
        expect(linkPress(press(open), system, taken, "web")).toBe("open");
        expect(linkPress(press(selection), system, taken, "web")).toBe(
          taken ? "menu" : undefined,
        );
        expect(
          linkPress(press({ ...open, shiftKey: true }), system, taken, "web"),
        ).toBe(taken ? undefined : "menu");
        expect(
          linkPress(press({ button: 2 }), system, taken, "web"),
        ).toBeUndefined();
        expect(
          linkPress(press({ detail: 2 }), system, taken, "web"),
        ).toBeUndefined();
      }
      expect(
        linkPress(press({ ctrlKey: true }), mac, taken, "web"),
      ).toBeUndefined();
    },
  );
});
