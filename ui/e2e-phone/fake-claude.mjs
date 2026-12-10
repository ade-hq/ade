// ADE-65: a stand-in for Claude Code launched as a role (adapters.md 4.1 and
// 6.2), with no account and no network. The suites' fake `claude` hands over
// to it when ADE passes `--settings`. It runs the hook commands from ADE's
// settings file, so its reports go through ADE's own forwarder, as Claude
// Code's would. SessionStart confirms the session ADE chose (waiting for
// you). Then each line typed into the tab alternates: the first of a turn
// writes the transcript with one response's usage and reports
// UserPromptSubmit (working), the next reports Stop (waiting for you).
import { execSync } from "node:child_process";
import { appendFileSync, mkdirSync, readFileSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
const option = (name) => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args[at + 1];
};
const { hooks } = JSON.parse(readFileSync(option("--settings"), "utf8"));
const resume = option("--resume");
const session = resume ?? option("--session-id");
const home = process.env.CLAUDE_CONFIG_DIR || join(homedir(), ".claude");
const folder = join(
  home,
  "projects",
  process.cwd().replace(/[^A-Za-z0-9]/g, "-"),
);
const transcript = join(folder, `${session}.jsonl`);

function report(event, payload) {
  const command = hooks[event]?.[0]?.hooks?.[0]?.command;
  if (!command) throw new Error(`No ${event} hook in the settings`);
  execSync(command, {
    input: JSON.stringify({
      session_id: session,
      transcript_path: transcript,
      cwd: process.cwd(),
      hook_event_name: event,
      ...payload,
    }),
    stdio: ["pipe", "ignore", "inherit"],
  });
}

report("SessionStart", { source: resume ? "resume" : "startup" });
process.stdout.write("ADE65 ready\r\n");
let turn = 0;
let working = false;
const lines = createInterface({ input: process.stdin });
lines.on("line", (line) => {
  if (working) {
    report("Stop", { stop_hook_active: false });
    working = false;
    process.stdout.write(`ADE65 waiting ${turn}\r\n`);
    return;
  }
  turn += 1;
  const at = new Date().toISOString();
  mkdirSync(folder, { recursive: true });
  appendFileSync(
    transcript,
    [
      { type: "user", timestamp: at, message: { role: "user", content: line } },
      {
        type: "assistant",
        timestamp: at,
        message: {
          id: `msg_ade65_${session}_${turn}`,
          model: "claude-fake",
          usage: {
            input_tokens: 1200,
            cache_read_input_tokens: 0,
            cache_creation_input_tokens: 0,
            output_tokens: 34,
          },
        },
      },
    ]
      .map((record) => `${JSON.stringify(record)}\n`)
      .join(""),
  );
  report("UserPromptSubmit", { prompt: line });
  working = true;
  process.stdout.write(`ADE65 working ${turn}\r\n`);
});
lines.on("close", () => process.exit(0));
