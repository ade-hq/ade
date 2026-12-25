// How Claude Code answers the core's question about an account's limits (accounts.md 1.5 and 4.1),
// for the made-up clients of the desktop and the phone runs: `good` gives numbers with room, and
// `nobody` says that nobody is signed in. The answers are the recording that the core's own cases
// use. Only the times are set anew, since the core goes by the time at which the numbers were given.
import { readFile, rename, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { createInterface } from "node:readline";

const said = process.argv[2];
const { kept, [said]: answer } = JSON.parse(
  await readFile(
    new URL(
      "../../crates/ade-core/tests/fixtures/claude/question.json",
      import.meta.url,
    ),
    "utf8",
  ),
);

/** The numbers of `limits` as if the service had given them `passed` later. */
function later(limits, passed) {
  const { five_hour, seven_day, limits: rows } = limits;
  for (const window of [five_hour, seven_day, ...rows])
    window.resets_at = new Date(
      Date.parse(window.resets_at) + passed,
    ).toISOString();
}

/** Saves what the client keeps of its last limits, beside what else its file has. */
async function keep() {
  const file = join(
    process.env.CLAUDE_CONFIG_DIR ?? process.env.HOME,
    ".claude.json",
  );
  const text = await readFile(file, "utf8").catch(() => "");
  const state = text ? JSON.parse(text) : {};
  state.cachedUsageUtilization = kept;
  const saved = `${file}.${process.pid}`;
  await writeFile(saved, JSON.stringify(state));
  await rename(saved, file);
}

// The input ends when the core closes it, and the client ends with it.
for await (const line of createInterface({ input: process.stdin })) {
  const { request_id, request } = JSON.parse(line);
  if (request?.subtype !== "get_usage")
    throw new Error(`Not the question about the limits: ${line}`);
  answer.response.request_id = request_id;
  if (said === "good") {
    const passed = Date.now() - kept.fetchedAtMs;
    kept.fetchedAtMs += passed;
    later(kept.utilization, passed);
    later(answer.response.response.rate_limits, passed);
  }
  console.log(JSON.stringify(answer));
  // The real client saves its copy after the answer.
  if (said === "good") await keep();
}
