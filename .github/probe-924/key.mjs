// Stands in for the helper that will give a client its key. It prints the made-up key and notes
// that it was asked, and whether the launch's own variable reached it.
import { appendFileSync } from "node:fs";
import { KEY, NOTES } from "./shared.mjs";
appendFileSync(NOTES, `${JSON.stringify({ at: Date.now(), launch: process.env.ADE_PROBE_LAUNCH ?? null, holdsKey: Object.keys(process.env).filter((name) => process.env[name]?.includes(KEY)) })}\n`);
process.stdout.write(KEY);
