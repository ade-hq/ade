import { describe, expect, it } from "vitest";
import { base64, utf8 } from "../ipc/wire";
import { COPY_LIMIT, programCopy } from "./clipboard";

const encoded = (text: string) => base64(utf8.encode(text));

describe("a program's copy, OSC 52", () => {
  it.each([
    ["the clipboard", "c"],
    ["the terminal's choice", ""],
    ["the clipboard and the selection", "pc"],
    ["the select buffer", "s0"],
  ])("takes text for %s", (_, selection) => {
    expect(programCopy(`${selection};${encoded("Привет, мир\n")}`)).toEqual({
      text: "Привет, мир\n",
    });
  });

  it.each([
    ["a request to read", "c;?"],
    ["an empty text", "c;"],
    ["no selection field", encoded("text")],
    ["broken base64", "c;%%%"],
    ["the middle-click selection alone", `p;${encoded("text")}`],
    ["another field", `c;${encoded("text")};x`],
  ])("does nothing for %s", (_, data) => {
    expect(programCopy(data)).toBeUndefined();
  });

  it("refuses more than the limit and takes the limit itself", () => {
    const most = "a".repeat(COPY_LIMIT);
    expect(programCopy(`c;${encoded(most)}`)).toEqual({ text: most });
    expect(programCopy(`c;${encoded(`${most}aaaa`)}`)).toBe("too-large");
  });
});
