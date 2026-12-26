import { spawnSync } from "node:child_process";
import * as fs from "node:fs";
import { join, dirname } from "node:path";
import { createInterface } from "node:readline";

const args = process.argv.slice(2);
if (process.env.ADE_CT5_VENDOR === "codex") {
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
          : {};
      console.log(JSON.stringify({ id, result }));
    }
  } else {
    console.log("Codex fixture");
    setInterval(() => {}, 30_000);
  }
} else {
  runClaude();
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
  };
  const transcript = join(home, "projects", "fixture", sessionId + ".jsonl");
  fs.mkdirSync(dirname(transcript), { recursive: true });
  fs.closeSync(fs.openSync(transcript, "a"));
  if (title !== "silent") {
    report("SessionStart", { source: args.includes("--resume") ? "resume" : "startup" });
    const context = spawnSync(process.env.ADE_CLI, ["context", "--json"], { encoding: "utf8" });
    if (context.error || context.status !== 0) throw new Error("Could not read the fixture role key");
    name = JSON.parse(context.stdout).role.key;
    if (typeof name !== "string" || !name) throw new Error("Fixture role key missing");
    if (args.includes("--")) {
      fs.writeFileSync(join(dir, name + ".brief"), option("--"));
      report("UserPromptSubmit", { prompt: option("--"), permission_mode: "default" });
      report("Stop", { stop_hook_active: false });
      report("Notification", { notification_type: "idle_prompt" });
    }
  }
  console.log("Fixture " + title);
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
