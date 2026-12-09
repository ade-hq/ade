import type { IFunctionIdentifier, IParser } from "@xterm/xterm";

const csiQueries: IFunctionIdentifier[] = [
  { final: "n" },
  { prefix: "?", final: "n" },
  { final: "c" },
  { prefix: ">", final: "c" },
  { prefix: ">", final: "q" },
  { intermediates: "$", final: "p" },
  { prefix: "?", intermediates: "$", final: "p" },
  { final: "t" },
];

/** The core emulator owns query replies, including during snapshots and replay. */
export function suppressTerminalReplies(parser: IParser): void {
  for (const id of csiQueries) {
    // CSI t also carries window operations. xterm disables them by default,
    // but leave non-queries available if a view enables any later.
    parser.registerCsiHandler(
      id,
      (params) =>
        id.final !== "t" ||
        [11, 13, 14, 15, 16, 18, 19, 20, 21].some((code) => code === params[0]),
    );
  }
  parser.registerDcsHandler({ intermediates: "$", final: "q" }, () => true);
  for (const id of [4, 10, 11, 12, 52]) {
    // Leave color changes intact. The optional clipboard protocol is not
    // enabled in views and must never answer a read request.
    parser.registerOscHandler(id, (data) => data.split(";").includes("?"));
  }
}
