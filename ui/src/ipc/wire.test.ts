import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import {
  decodeDataFrame,
  decodeServerFrame,
  encodeDataFrame,
  PREFACE_LIMIT,
} from "./wire";

describe("wire framing", () => {
  it("keeps the generated declarations in sync with the schemas", () => {
    execFileSync(process.execPath, [
      fileURLToPath(new URL("./generate-wire.mjs", import.meta.url)),
      "--check",
    ]);
  });
  for (const family of [
    "session",
    "events",
    "projects",
    "worktrees",
    "terminals",
  ]) {
    it(`accepts ${family}'s official server examples`, () => {
      const path = new URL(
        `../../../contracts/core-ipc/${family}.valid.json`,
        import.meta.url,
      );
      const { cases } = JSON.parse(readFileSync(path, "utf8")) as {
        cases: { name: string; message: { t: string } }[];
      };
      const server = cases.filter(({ message }) =>
        ["welcome", "bye", "res", "evt"].includes(message.t),
      );
      expect(server.length).toBeGreaterThan(0);
      for (const { name, message } of server)
        expect(
          decodeServerFrame(JSON.stringify(message), PREFACE_LIMIT),
          name,
        ).toEqual(message);
    });
  }

  it("counts UTF-8 bytes and rejects unsafe sequence numbers and flags", () => {
    const message = JSON.stringify({
      t: "bye",
      code: "shutting_down",
      message: "世界",
      reconnect_after_ms: 0,
    });
    expect(() => decodeServerFrame(message, message.length)).toThrow("limit");
    const bytes = encodeDataFrame({
      kind: "output",
      stream: 4,
      seq: 2 ** 40,
      last: false,
      bytes: Uint8Array.of(42),
    });
    expect(decodeDataFrame(bytes, 64)).toMatchObject({
      stream: 4,
      seq: 2 ** 40,
      bytes: Uint8Array.of(42),
    });
    bytes[1] = 1;
    expect(() => decodeDataFrame(bytes, 64)).toThrow("header");
    bytes[1] = 0;
    new DataView(bytes.buffer).setBigUint64(8, 2n ** 54n);
    expect(() => decodeDataFrame(bytes, 64)).toThrow("header");
  });
});
