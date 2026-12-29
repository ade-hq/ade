import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import { join, dirname } from "node:path";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
if (process.env.ADE_CT5_VENDOR === "codex") {
  let commandIndex = 0;
  while (args[commandIndex] === "-c") commandIndex += 2;
  const command = args[commandIndex];
  if (command === "--version") {
    console.log("codex-cli 0.175.0");
    process.exit(0);
  }
  if (command === "app-server") {
    for await (const line of createInterface({ input: process.stdin })) {
      const { id, method } = JSON.parse(line);
      if (id === undefined) continue;
      let result;
      switch (method) {
        case "initialize":
          result = { userAgent: "codex-fixture" };
          break;
        case "account/read":
          result = { requiresOpenaiAuth: true, account: { type: "chatgpt", planType: "pro" } };
          break;
        case "account/rateLimits/read":
          result = { rateLimits: { limitId: "codex" } };
          break;
        case "config/read":
          result = { config: {
            approval_policy: "on-request",
            approvals_reviewer: "user",
            sandbox_workspace_write: { writable_roots: [] },
          }};
          break;
        default:
          throw new Error(`Unexpected Codex request: ${method}`);
      }
      console.log(JSON.stringify({ id, result }));
    }
  } else {
    const scenario = join(process.env.ADE_CT5_FIXTURE, "dispatch-codex-session");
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
    fs.writeFileSync(join(dirname(scenario), "dispatch-codex.brief.tmp"), args[args.indexOf("--") + 1]);
    fs.renameSync(join(dirname(scenario), "dispatch-codex.brief.tmp"), join(dirname(scenario), "dispatch-codex.brief"));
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

  const title = option("--name");
  let name = title;
  const dir = process.env.ADE_CT5_FIXTURE;
  const settings = JSON.parse(fs.readFileSync(option("--settings"), "utf8"));
  const sessionId = option(args.includes("--resume") ? "--resume" : "--session-id");
  const dispatchFixture = () => ["dispatch-claude", "dispatch-queued"].includes(name);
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
    if (run.error || run.status) process.exit(2);
    return run.stdout.trim();
  };
  const finishTurn = () => {
    const first = report("Stop", { stop_hook_active: false });
    if (dispatchFixture() && first && JSON.parse(first).hookSpecificOutput?.additionalContext) {
      // Claude continues the same turn when ADE asks it to keep an open wait.
      report("Stop", { stop_hook_active: true });
    }
  };
  const transcript = join(home, "projects", "fixture", sessionId + ".jsonl");
  fs.mkdirSync(dirname(transcript), { recursive: true });
  if (title !== "dispatch-fresh") fs.closeSync(fs.openSync(transcript, "a"));
  if (title !== "silent") {
    report("SessionStart", { source: args.includes("--resume") ? "resume" : "startup" });
    const context = spawnSync(process.env.ADE_CLI, ["context", "--json"], { encoding: "utf8" });
    if (context.error || context.status !== 0) throw new Error("Could not read the fixture role key");
    name = JSON.parse(context.stdout).role.key;
    if (typeof name !== "string" || !name) throw new Error("Fixture role key missing");
    if (name === "dispatch-in-turn" || (!args.includes("--resume") && fs.existsSync(join(dir, name + ".active")))) {
      report("UserPromptSubmit", { prompt: "Read the brief", permission_mode: "default" });
    }
    if (dispatchFixture() && !args.includes("--resume")) {
      report("UserPromptSubmit", { prompt: "The previous turn", permission_mode: "default" });
      fs.appendFileSync(transcript, JSON.stringify({
        type: "assistant", sessionId, timestamp: new Date().toISOString(),
        message: { id: "previous", model: "claude-sonnet-4-6", role: "assistant",
          content: [{ type: "text", text: "The previous turn ended." }],
          usage: { input_tokens: 1, output_tokens: 1 } },
      }) + "\n");
      finishTurn();
      if (name === "dispatch-queued") report("Notification", { notification_type: "idle_prompt" });
    }
    if (args.includes("--")) {
      fs.writeFileSync(join(dir, name + ".brief.tmp"), option("--"));
      fs.renameSync(join(dir, name + ".brief.tmp"), join(dir, name + ".brief"));
      report("UserPromptSubmit", { prompt: option("--"), permission_mode: "default" });
      finishTurn();
      report("Notification", { notification_type: "idle_prompt" });
    }
  }
  console.log("Fixture " + title);
  const request = join(dir, name + ".request");
  const answer = join(dir, name + ".answer");
  const finish = join(dir, name + ".finish");
  setInterval(() => {
    if (fs.existsSync(finish)) {
      fs.unlinkSync(finish);
      process.exit(0);
    }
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
