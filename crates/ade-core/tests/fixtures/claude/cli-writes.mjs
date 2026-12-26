import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import { join, dirname } from "node:path";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
if (process.env.ADE_CT5_VENDOR === "codex") {
  const scenario = join(process.env.ADE_CT5_FIXTURE, "dispatch-codex-session");
  if (args[0] === "--version") {
    console.log("codex-cli 0.175.0");
    process.exit(0);
  }
  if (args[0] === "app-server") {
    for await (const line of createInterface({ input: process.stdin })) {
      const { id, method } = JSON.parse(line);
      if (id === undefined) continue;
      const result = method === "account/read"
        ? { requiresOpenaiAuth: true, account: { type: "chatgpt", planType: "pro" } }
        : method === "account/rateLimits/read"
          ? { rateLimits: { limitId: "codex" } }
          : method === "config/read" && fs.existsSync(scenario)
            ? { config: { approval_policy: "on-request", approvals_reviewer: "user" } }
            : {};
      console.log(JSON.stringify({ id, result }));
    }
  } else {
    if (fs.existsSync(scenario)) runDispatchCodex(scenario);
    console.log("Codex fixture");
    setInterval(() => {}, 30_000);
  }
} else {
  runClaude();
}

function runDispatchCodex(scenario) {
  const session = fs.readFileSync(scenario, "utf8");
  const resumed = args.includes("resume");
  const launchId = resumed ? args[args.indexOf("resume") + 1] : session;
  if (launchId !== session) process.exit(2);
  const at = new Date().toISOString();
  const date = at.slice(0, 10);
  const folder = join(process.env.CODEX_HOME, "sessions", ...date.split("-"));
  const rollout = join(folder, `rollout-${date}T00-00-00-${session}.jsonl`);
  const row = (event) => JSON.stringify({ type: "event_msg", timestamp: new Date().toISOString(),
    payload: { type: event, turn_id: resumed ? "assignment" : "previous" },
  }) + "\n";
  fs.mkdirSync(folder, { recursive: true });
  if (!resumed) {
    fs.writeFileSync(rollout, JSON.stringify({ type: "session_meta",
      payload: { id: session, model_provider: "openai" },
    }) + "\n" + row("task_started") + row("task_complete"));
  }
  if (resumed && args.includes("--")) {
    fs.appendFileSync(rollout, row("task_started"));
    fs.writeFileSync(join(dirname(scenario), "dispatch-codex.brief"), args[args.indexOf("--") + 1]);
  }
}

function runClaude() {
  const home = process.env.CLAUDE_CONFIG_DIR;
  const option = (flag) => args[args.indexOf(flag) + 1];

  if (args[0] === "--version") {
    console.log("2.1.341 (Claude Code)");
    process.exit(0);
  }
  if (args[0] === "auth") {
    console.log(JSON.stringify({ authMethod: "claude.ai", configDirectory: home }));
    process.exit(0);
  }
  if (!args.includes("--name") || !args.includes("--settings")) process.exit(1);

  const name = option("--name");
  const dir = process.env.ADE_CT5_FIXTURE;
  const diagnostic = (event) => {
    if (["dispatch-claude", "dispatch-queued"].includes(name)) {
      fs.appendFileSync(join(dir, name + ".diagnostic"),
        JSON.stringify({ at: new Date().toISOString(), ...event }) + "\n");
    }
  };
  diagnostic({ phase: "started", pid: process.pid, resumed: args.includes("--resume") });
  const settings = JSON.parse(fs.readFileSync(option("--settings"), "utf8"));
  const sessionId = option(args.includes("--resume") ? "--resume" : "--session-id");
  const report = (event, fields) => {
    const command = settings.hooks[event][0].hooks[0].command;
    const run = spawnSync(command, {
      shell: true,
      input: JSON.stringify({
        hook_event_name: event,
        session_id: sessionId,
        transcript_path: transcript,
        cwd: process.cwd(),
        ...fields,
      }),
      encoding: "utf8",
    });
    diagnostic({ phase: "hook", event, code: run.status, signal: run.signal, error: run.error?.code });
    if (run.error || run.status) process.exit(2);
  };
  const transcript = join(home, "projects", "fixture", sessionId + ".jsonl");
  fs.mkdirSync(dirname(transcript), { recursive: true });
  fs.closeSync(fs.openSync(transcript, "a"));
  if (name !== "silent") {
    report("SessionStart", { source: args.includes("--resume") ? "resume" : "startup" });
    if (name === "dispatch-in-turn" || (!args.includes("--resume") && fs.existsSync(join(dir, name + ".active")))) {
      report("UserPromptSubmit", { prompt: "Read the brief", permission_mode: "default" });
    }
    if (["dispatch-claude", "dispatch-queued"].includes(name) && !args.includes("--resume")) {
      report("UserPromptSubmit", { prompt: "The previous turn", permission_mode: "default" });
      fs.appendFileSync(transcript, JSON.stringify({
        type: "assistant", sessionId, timestamp: new Date().toISOString(),
        message: { id: "previous", model: "claude-sonnet-4-6", role: "assistant",
          content: [{ type: "text", text: "The previous turn ended." }],
          usage: { input_tokens: 1, output_tokens: 1 } },
      }) + "\n");
      report("Stop", { stop_hook_active: false });
      if (name === "dispatch-queued") report("Notification", { notification_type: "idle_prompt" });
    }
    if (args.includes("--")) {
      fs.writeFileSync(join(dir, name + ".brief"), option("--"));
      report("UserPromptSubmit", { prompt: option("--"), permission_mode: "default" });
      report("Stop", { stop_hook_active: false });
      report("Notification", { notification_type: "idle_prompt" });
    }
  }
  diagnostic({ phase: "reading requests", transcriptBytes: fs.statSync(transcript).size });
  console.log("Fixture " + name);
  const request = join(dir, name + ".request");
  const answer = join(dir, name + ".answer");
  setInterval(() => {
    if (!fs.existsSync(request)) return;
    const command = JSON.parse(fs.readFileSync(request, "utf8"));
    fs.unlinkSync(request);
    const run = spawnSync(process.env.ADE_CLI, command, { encoding: "utf8", timeout: 45_000 });
    fs.writeFileSync(answer + ".tmp", JSON.stringify({
      status: run.status, stdout: run.stdout, stderr: run.stderr,
    }));
    fs.renameSync(answer + ".tmp", answer);
  }, 20);
}
