import type { IBuffer } from "@xterm/xterm";

export function lastError(buffer: IBuffer): string | undefined {
  for (let index = buffer.length - 1; index >= 0; index--) {
    let row = buffer.getLine(index);
    let line = row?.translateToString(true) ?? "";
    while (row?.isWrapped && index > 0) {
      row = buffer.getLine(--index);
      line = (row?.translateToString(false) ?? "") + line;
    }
    line = line.replace(/\p{Cc}/gu, "");
    if (
      /^\s*(?:error|fatal|failed|panic(?:ked)?)\b|\b(?:error|fatal):|\bos error \d+\b/i.test(
        line,
      )
    ) {
      return Array.from(line).slice(-300).join("");
    }
  }
}
