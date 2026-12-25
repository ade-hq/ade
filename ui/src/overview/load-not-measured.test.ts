// ADE-748: the first reading of the load has no share of the processor yet, and the line says that
// it is being measured. A window whose connection another one took keeps that reading, and nothing
// is measured for it any more.
import { expect, test } from "vitest";
import { strings } from "../strings";
import { processSummary } from "./LoadCard";

test("without a connection a share that was never read is no data, not a measurement", () => {
  const { noData, load } = strings.overview;
  const first = { cpu_hundredths: null, rss_bytes: 412 * 1024 * 1024 };
  expect(processSummary(first, true)).toContain(`${load.cpu} ${noData} · `);
  expect(processSummary(first, false)).toContain(
    `${load.cpu} ${load.pendingCpu} · `,
  );
  // What was read stands, as everything else that was read last.
  const read = { ...first, cpu_hundredths: 300 };
  expect(processSummary(read, true)).toBe(processSummary(read, false));
});
