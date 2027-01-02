// ADE-1206. The account probe and the tab use the same executable.
// Only the tab records input, before any shell or line editor can change it.
import { spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { appendFileSync, mkdirSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";

const [, , capture, ...args] = process.argv;
const speech = args[0] === "--speech-fixture";
if (speech) args.shift();
if (args.includes("--version")) {
  console.log("codex-cli 0.180.0");
} else if (args.includes("app-server")) {
  const answers = {
    initialize: { userAgent: "fixture" },
    "account/read": {
      requiresOpenaiAuth: true,
      account: { type: "chatgpt", planType: "plus" },
    },
    "account/rateLimits/read": {
      rateLimits: {
        limitId: "codex",
        primary: {
          usedPercent: 20,
          windowDurationMins: 300,
          resetsAt: Math.floor(Date.now() / 1000) + 3600,
        },
      },
    },
    "config/read": { config: {} },
  };
  for await (const line of createInterface({ input: process.stdin })) {
    const { id, method } = JSON.parse(line);
    if (id !== undefined && Object.hasOwn(answers, method))
      console.log(JSON.stringify({ id, result: answers[method] }));
  }
} else {
  if (speech) writeFinalReply(args);
  process.stdin.setRawMode(true);
  process.stdin.on("data", (bytes) => appendFileSync(capture, bytes));
  process.stdout.write("ADE-1206 ready\r\n");
}

/** Report a finalized synthetic reply through the launched role's own hook. */
function writeFinalReply(args) {
  const session = randomUUID();
  const home = process.env.CODEX_HOME ?? join(process.env.HOME, ".codex");
  const date = new Date().toISOString();
  const transcript = join(
    home,
    "sessions",
    ...date.slice(0, 10).split("-"),
    "rollout-" +
      date.slice(0, 19).replaceAll(":", "-") +
      "-" +
      session +
      ".jsonl",
  );
  mkdirSync(dirname(transcript), { recursive: true });
  const text =
    "The hosted build has passed all of its checks. The report is ready for review. The next step is to read the report together.";
  const turn = randomUUID();
  const rows = [
    {
      type: "session_meta",
      payload: { id: session, timestamp: date, cwd: process.cwd() },
    },
    {
      type: "event_msg",
      payload: { type: "task_started", turn_id: turn, root_turn_id: turn },
    },
    {
      type: "response_item",
      payload: {
        type: "message",
        role: "assistant",
        phase: "final_answer",
        content: [{ type: "output_text", text }],
      },
    },
    {
      type: "event_msg",
      payload: {
        type: "task_complete",
        turn_id: turn,
        root_turn_id: turn,
        last_agent_message: text,
      },
    },
  ];
  writeFileSync(
    transcript,
    rows.map((row) => JSON.stringify({ timestamp: date, ...row })).join("\n") +
      "\n",
  );
  const declaration = args.find((arg) => arg.startsWith("hooks.SessionStart="));
  const quoted = declaration?.match(/\bcommand\s*=\s*("(?:[^"\\]|\\.)*")/)?.[1];
  if (!quoted)
    throw new Error(
      "The speech fixture needs the launch-bound SessionStart hook",
    );
  const hook = spawnSync(JSON.parse(quoted), {
    shell: true,
    input: JSON.stringify({
      hook_event_name: "SessionStart",
      session_id: session,
      transcript_path: transcript,
      cwd: process.cwd(),
      source: "startup",
    }),
    stdio: ["pipe", "ignore", "ignore"],
    timeout: 10_000,
  });
  if (hook.status !== 0)
    throw new Error("The fixture SessionStart hook failed");
}
