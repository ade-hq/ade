import { tmpdir } from "node:os";
import { join } from "node:path";
// Made up here. It belongs to nobody and opens nothing.
export const KEY = "made-up-word-for-ade-924";
export const OTHER = "another-made-up-word-for-ade-924";
export const NOTES = join(process.env.RUNNER_TEMP ?? tmpdir(), `ade-924-notes-${process.env.ADE_PROBE_LAUNCH}.jsonl`);
