// ADE-65: a stand-in for Claude Code launched as a role (adapters.md 4.1 and
// 6.2), with no account and no network. The suites' fake `claude` hands over
// to it when ADE passes `--settings`. It runs the hook commands from ADE's
// settings file, so its reports go through ADE's own forwarder, as Claude
// Code's would. SessionStart confirms the session ADE chose (waiting for
// you). Then each line typed into the tab alternates: the first of a turn
// writes the transcript with one response's usage and reports
// UserPromptSubmit (working), the next reports Stop (waiting for you).
//
// ADE-707: a Stop that the hook answers with a request (tasks.md 3.3) does not
// end the turn. The client goes on and stops again.
//
// ADE-171: when the core that started the role has ADE_E2E_TASKS (the task
// path run of scripts/desktop-e2e.sh), a line `ade ["task","show",...]` typed
// into the tab runs the role's own `ade` (ADE_CLI, with the role's control)
// with those words, shows what it printed, and leaves {status, stdout, stderr}
// in `$ADE_E2E_TASKS/<role id>.answer` for the harness. Such a line is not a
// turn: it reports nothing. Every other line goes on as above.
import { execSync, spawn } from "node:child_process";
import {
  appendFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  unlinkSync,
} from "node:fs";
import { spawnSync } from "node:child_process";
import { renameSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { basename, join } from "node:path";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
const option = (name) => {
  const at = args.indexOf(name);
  return at < 0 ? undefined : args[at + 1];
};
const { hooks, statusLine } = JSON.parse(
  readFileSync(option("--settings"), "utf8"),
);
const resume = option("--resume");
const session = resume ?? option("--session-id");
const home = process.env.CLAUDE_CONFIG_DIR || join(homedir(), ".claude");
const folder = join(
  home,
  "projects",
  process.cwd().replace(/[^A-Za-z0-9]/g, "-"),
);
const transcript = join(folder, `${session}.jsonl`);

/** What the hook printed for the client. */
function report(event, payload) {
  const command = hooks[event]?.[0]?.hooks?.[0]?.command;
  if (!command) throw new Error(`No ${event} hook in the settings`);
  return execSync(command, {
    input: JSON.stringify({
      session_id: session,
      transcript_path: transcript,
      cwd: process.cwd(),
      hook_event_name: event,
      ...payload,
    }),
    encoding: "utf8",
    stdio: ["pipe", "pipe", "inherit"],
  });
}

/**
 * Ends a turn as Claude Code 2.1.357 does (recorded): after a request in the
 * hook's answer the same turn goes on, and its next Stop has stop_hook_active.
 * This agent never does what is asked, so a hook that asks for ever keeps it
 * here and its turn never ends.
 */
function stop() {
  let active = false;
  for (;;) {
    const printed = report("Stop", { stop_hook_active: active }).trim();
    const answer = printed && JSON.parse(printed).hookSpecificOutput;
    if (answer?.hookEventName !== "Stop" || !answer.additionalContext) return;
    active = true;
  }
}

report("SessionStart", { source: resume ? "resume" : "startup" });
const overviewTrust =
  process.env.ADE_E2E_TASKS && basename(process.cwd()) === "overview-team";
process.stdout.write(
  overviewTrust ? "Trust this folder? [y/N]\r\n" : "ADE65 ready\r\n",
);
// ADE-171: a role started for a task gets its brief as the launch prompt
// (after `--`). On the task path run that prompt is one finished turn, the
// evidence `ade role start` waits for (control.md 6.4).
const launchPrompt = args.indexOf("--");
if (process.env.ADE_E2E_TASKS && launchPrompt >= 0 && args[launchPrompt + 1]) {
  report("UserPromptSubmit", { prompt: args[launchPrompt + 1] });
  stop();
}
let turn = 0;
let working = false;
const lines = createInterface({ input: process.stdin });
const adeAnswers = process.env.ADE_E2E_TASKS;
function runAde(line) {
  if (!adeAnswers || !line.startsWith("ade [")) return false;
  let words = null;
  try {
    words = JSON.parse(line.slice("ade ".length));
  } catch {
    words = null;
  }
  const run =
    Array.isArray(words) && words.every((word) => typeof word === "string")
      ? spawnSync(process.env.ADE_CLI, words, {
          encoding: "utf8",
          timeout: 45_000,
        })
      : { status: 2, stdout: "", stderr: "ADE171 not a JSON list of words\n" };
  process.stdout.write(`${run.stdout ?? ""}${run.stderr ?? ""}`);
  const answer = join(adeAnswers, `${process.env.ADE_ROLE_ID}.answer`);
  writeFileSync(
    `${answer}.tmp`,
    JSON.stringify({
      status: run.status,
      stdout: run.stdout ?? "",
      stderr: run.stderr ?? "",
      error: run.error?.message ?? null,
    }),
  );
  renameSync(`${answer}.tmp`, answer);
  return true;
}
lines.on("line", (line) => {
  if (runAde(line)) return;
  if (overviewTrust && line === "ade1145-report-overview-model") {
    const model = option("--model");
    const forward = statusLine?.command;
    if (
      model !== "claude-opus-4-8" ||
      typeof forward !== "string" ||
      !forward.endsWith("--ade-hook claude_statusline")
    )
      throw new Error(
        "The Overview PM needs its model and status-line command",
      );
    execSync(forward, {
      input: JSON.stringify({
        session_id: session,
        transcript_path: transcript,
        cwd: process.cwd(),
        model: { id: model },
      }),
      stdio: ["pipe", "pipe", "inherit"],
    });
    process.stdout.write("ADE1145 status line sent\r\n");
    return;
  }
  if (line === "ade279-full-screen") {
    process.stdout.write(
      "ADE279 scrollback\r\n" +
        "Past terminal output\r\n".repeat(100) +
        "\x1b[?1049h\x1b[H\x1b[2JADE279 full-screen fixture\x1b[?25h",
    );
    return;
  }
  if (line === "ade279-exit") {
    process.stdout.write("ADE279 final output\r\n", () => process.exit(37));
    return;
  }
  if (working) {
    stop();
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

// ADE-309: when the hosted phone fixture supplies a command, execute the CLI
// as this role. The command file is consumed before starting a mailbox wait.
const ownerPages = join(process.cwd(), ".owner-pages-fixture");
if (process.env.ADE_CLI && existsSync(ownerPages)) {
  const input = join(ownerPages, "command.json");
  const answer = join(ownerPages, "answer.json");
  let active = false;
  setInterval(() => {
    if (active || !existsSync(input)) return;
    const words = JSON.parse(readFileSync(input, "utf8"));
    unlinkSync(input);
    active = true;
    const child = spawn(process.env.ADE_CLI, words, {
      stdio: ["ignore", "pipe", "ignore"],
    });
    let stdout = "";
    child.stdout.setEncoding("utf8");
    child.stdout.on("data", (part) => {
      stdout += part;
    });
    child.on("close", (status) => {
      writeFileSync(answer + ".tmp", JSON.stringify({ status, stdout }));
      renameSync(answer + ".tmp", answer);
      active = false;
    });
  }, 50).unref();
}
