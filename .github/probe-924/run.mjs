// ADE-924: do both clients take a key from a helper command, with tools, resume and helper agents?
// Everything runs against the stand-in on loopback with a made-up key. usage: ADE_PROBE_LAUNCH=<claude|codex> node run.mjs <out>
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import * as pty from "node-pty";
import { plan, seen, server } from "./server.mjs";
import { KEY, NOTES, OTHER } from "./shared.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const slash = (path) => path.replaceAll("\\", "/");
const client = process.env.ADE_PROBE_LAUNCH;
if (!["claude", "codex"].includes(client)) throw new Error("ADE_PROBE_LAUNCH names the client: claude or codex");
const out = resolve(process.argv[2]);
mkdirSync(out, { recursive: true });
const base = mkdtempSync(join(process.env.RUNNER_TEMP, "ade-924-"));
const work = join(base, "work");
mkdirSync(work);
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const address = `http://127.0.0.1:${server.address().port}`;
const node = slash(process.execPath);
const script = (name) => `"${node}" "${slash(join(here, name))}"`;
const windows = process.platform === "win32";
const require = createRequire(import.meta.url);
const claudePackage = dirname(require.resolve("@anthropic-ai/claude-code/package.json"));
const claude = join(claudePackage, "bin", "claude.exe");
const codexScript = join(dirname(require.resolve("@openai/codex/package.json")), "bin", "codex.js");

const clean = Object.fromEntries(Object.entries(process.env).filter(([name]) => !/^(ANTHROPIC|CLAUDE|CODEX|OPENAI|GITHUB_TOKEN|ACTIONS_)/i.test(name)));
const wait = (ms) => new Promise((done) => setTimeout(done, ms));
const plain = (text) => text.replace(/\x1b\[[0-9;?<>=]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[()][A-Z0-9]|\x1b[=>78MDEHNOZc]/g, " ").replace(/[ \t]+/g, " ");
const asks = () => (existsSync(NOTES) ? readFileSync(NOTES, "utf8").trim().split("\n").filter(Boolean).map((line) => JSON.parse(line)) : []);

function run(command, args, env, seconds = 90) {
  return new Promise((done) => {
    const child = spawn(command, args, { cwd: work, env, stdio: ["ignore", "pipe", "pipe"], windowsHide: true });
    let text = "", errors = "";
    child.stdout.on("data", (part) => (text += part));
    child.stderr.on("data", (part) => (errors += part));
    const timer = setTimeout(() => child.kill("SIGKILL"), seconds * 1000);
    child.on("error", (error) => done({ code: String(error), text, errors }));
    child.on("close", (code, signal) => {
      clearTimeout(timer);
      done({ code: signal ?? code, text, errors });
    });
  });
}

/** The client in a terminal: waits, types the words, waits for the stand-in's answer on the screen. */
async function terminal(command, args, env, words, name) {
  let text = "";
  const tab = pty.spawn(command, args, { name: "xterm-256color", cols: 120, rows: 40, cwd: work, env });
  tab.onData((part) => (text += part));
  let ended = null;
  tab.onExit((exit) => (ended = exit));
  const until = async (test, seconds) => {
    for (const end = Date.now() + seconds * 1000; Date.now() < end && !ended; await wait(250)) if (test()) return true;
    return test();
  };
  const start = Date.now();
  await until(() => /[❯›]/.test(plain(text)), 25);
  await wait(3000);
  const ready = Date.now() - start;
  const first = plain(text).slice(-2500);
  const from = seen.length;
  if (!ended) {
    tab.write(words);
    await wait(1200);
    tab.write("\r");
  }
  const reached = await until(() => seen.slice(from).some((one) => one.asked && !one.asked.length && one.results?.length), 20);
  await wait(1000);
  writeFileSync(join(out, `${name}.screen.txt`), `${first}\n\n===== after the words =====\n${plain(text).slice(-6000)}`);
  if (!ended) tab.kill();
  await wait(500);
  return { reached, ready, ended, first: first.replace(/\s+/g, " ").slice(-300) };
}

function files(root, found = []) {
  for (const entry of existsSync(root) ? readdirSync(root, { withFileTypes: true }) : []) {
    const path = join(root, entry.name);
    if (entry.isDirectory()) files(path, found);
    else if (entry.isFile() && statSync(path).size < 5e7) found.push(path);
  }
  return found;
}
const holding = (root) => files(root).filter((path) => readFileSync(path, "latin1").includes(KEY)).map((path) => slash(path.slice(root.length + 1)));

const cases = [];
async function one(name, change, action) {
  Object.assign(plan, { refuse: 0, tool: null, turns: 1, usage: null, look: false }, change);
  const [from, asked] = [seen.length, asks().length];
  let result;
  try {
    result = await action();
  } catch (error) {
    result = { failed: String(error.stack ?? error).slice(0, 800) };
  }
  await wait(500);
  const requests = seen.slice(from);
  const model = requests.filter((request) => /POST .*(messages|responses)$/.test(request.request));
  const entry = { name, result, helperAsked: asks().slice(asked), requests, model: model.length, keys: [...new Set(model.map((request) => request.key))], called: model.flatMap((request) => request.asked ?? []), looked: [...new Set(model.flatMap((request) => request.results ?? []))], keyInside: model.some((request) => request.keyInside) };
  cases.push(entry);
  console.log(`\n## ${name}\nmodel requests ${entry.model}, key: ${entry.keys}, helper asked ${entry.helperAsked.length}, tool called: ${entry.called}, its result: ${entry.looked}, key in the talk: ${entry.keyInside}\n${JSON.stringify(result).slice(0, 700)}`);
  return entry;
}

// ---- Claude Code
let claudeFiles, claudeVersion, codexFiles, codexVersion;
if (client === "claude") {
const claudeHome = join(base, "claude");
mkdirSync(claudeHome);
const trust = { hasTrustDialogAccepted: true, hasCompletedProjectOnboarding: true };
writeFileSync(join(claudeHome, ".claude.json"), JSON.stringify({ hasCompletedOnboarding: true, theme: "dark", projects: { [work]: trust, [slash(work)]: trust } }));
const settings = join(base, "launch-settings.json");
const allow = ["Bash(*)", "PowerShell(*)", "Agent", "Task"];
const hold = (extra = {}) => writeFileSync(settings, JSON.stringify({ apiKeyHelper: script("key.mjs"), permissions: { allow, deny: ["Bash(*key.mjs*)", "PowerShell(*key.mjs*)"] }, ...extra }));
hold();
const claudeEnv = { ...clean, CLAUDE_CONFIG_DIR: claudeHome, ANTHROPIC_BASE_URL: address, CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1", DISABLE_AUTOUPDATER: "1", CLAUDE_CODE_DISABLE_1M_CONTEXT: "1", CLAUDE_CODE_MAX_OUTPUT_TOKENS: "32000", FORCE_PROMPT_CACHING_5M: "1", CLAUDE_CODE_DISABLE_FAST_MODE: "1" };
const claudeRun = (args, env = {}) => run(claude, ["-p", "--output-format", "json", "--permission-mode", "dontAsk", "--model", "claude-opus-5-6", "--settings", settings, ...args], { ...claudeEnv, ...env });
const shell = (command) => (names) => [names.includes("Bash") ? { name: "Bash", input: { command, description: "look" } } : { name: "PowerShell", input: { command: `& ${command}`, description: "look" } }];
const told = (result) => {
  try {
    const answer = JSON.parse(result.text);
    const { subtype, is_error, session_id, total_cost_usd, num_turns, result: words } = Array.isArray(answer) ? answer.at(-1) : answer;
    return { code: result.code, subtype, is_error, session_id, total_cost_usd, num_turns, words: String(words).slice(0, 200) };
  } catch {
    return { code: result.code, text: result.text.slice(-500), errors: result.errors.slice(-500) };
  }
};
claudeVersion = (await run(claude, ["--version"], claudeEnv)).text.trim();
const c1 = await one("claude print, tool", { tool: shell(script("look.mjs")), look: true }, async () => told(await claudeRun(["PARENT run the look command"])));
await one("claude print, resume with tool", { tool: shell(script("look.mjs")) }, async () => told(await claudeRun(["--resume", c1.result.session_id, "PARENT run the look command again"])));
await one("claude print, first answer 401", { refuse: 1 }, async () => told(await claudeRun(["PARENT say something"])));
await one("claude print, another key in the environment", {}, async () => told(await claudeRun(["PARENT say something"], { ANTHROPIC_API_KEY: OTHER })));
await one("claude print, the agent runs the helper itself", { tool: shell(script("key.mjs")) }, async () => told(await claudeRun(["PARENT run the helper"])));
await one("claude print, budget 1 dollar, each answer 0.64", { tool: shell(script("look.mjs")), turns: 8, usage: { input_tokens: 1000, output_tokens: 32000, cache_creation_input_tokens: 0, cache_read_input_tokens: 0 } }, async () => told(await claudeRun(["--max-budget-usd", "1", "PARENT run the look command"])));
const agents = (names) => {
  const name = names.find((one) => one === "Agent" || one === "Task");
  return name ? [1, 2].map((number) => ({ name, input: { description: `helper ${number}`, prompt: `HELPER-TASK ${number}: answer with one word`, subagent_type: "general-purpose" } })) : [];
};
await one("claude print, two helper agents", { tool: agents }, async () => told(await claudeRun(["PARENT start two helpers"])));
hold({ hooks: { PreToolUse: [{ matcher: "Agent|Task", hooks: [{ type: "command", command: script("deny.mjs") }] }] } });
await one("claude print, a hook refuses the helper agents", { tool: agents }, async () => told(await claudeRun(["PARENT start two helpers"])));
hold();
await one("claude terminal, tool", { tool: shell(script("look.mjs")), look: true }, () => terminal(claude, ["--permission-mode", "dontAsk", "--model", "claude-opus-5-6", "--settings", settings], claudeEnv, "PARENT run the look command", "claude-new"));
await one("claude terminal, resume with tool", { tool: shell(script("look.mjs")) }, () => terminal(claude, ["--permission-mode", "dontAsk", "--model", "claude-opus-5-6", "--settings", settings, "--resume", c1.result.session_id], claudeEnv, "PARENT run the look command once more", "claude-resume"));
claudeFiles = { withKey: holding(claudeHome), sessions: files(join(claudeHome, "projects")).map((path) => slash(path.slice(claudeHome.length + 1)).replace(/projects\/[^/]+\//, "projects/_/")) };

}
// ---- Codex
if (client === "codex") {
const codexHome = join(base, "codex");
mkdirSync(codexHome);
const quoted = JSON.stringify;
const config = (extra = "") => writeFileSync(join(codexHome, "config.toml"), `model = "gpt-6.2-sol"
model_provider = "adehq_key"
model_context_window = 272000
check_for_update_on_startup = false
approval_policy = "never"
sandbox_mode = "danger-full-access"
${extra}
[analytics]
enabled = false
[model_providers.adehq_key]
name = "OpenAI, own key"
base_url = ${quoted(`${address}/v1`)}
wire_api = "responses"
request_max_retries = 1
[model_providers.adehq_key.auth]
command = ${quoted(node)}
args = [${quoted(slash(join(here, "key.mjs")))}]
[projects.${quoted(work)}]
trust_level = "trusted"
`);
config();
const codexEnv = { ...clean, CODEX_HOME: codexHome };
const lines = (text) => text.split("\n").flatMap((line) => { try { return [JSON.parse(line)]; } catch { return []; } });
const codexTold = (result) => {
  const events = lines(result.text);
  return { code: result.code, thread: events.find((event) => event.type === "thread.started")?.thread_id, kinds: events.map((event) => event.item?.type ?? event.type), errors: result.errors.slice(-600), failure: JSON.stringify(events.filter((event) => /error|failed/.test(event.type))).slice(0, 400) };
};
const codexRun = (args, env = {}) => run(process.execPath, [codexScript, "exec", ...args], { ...codexEnv, ...env });
const runs = (command) => (tools) => {
  for (const tool of tools) {
    const properties = tool.parameters?.properties ?? {};
    if (tool.type === "function" && properties.cmd) return [{ type: "function_call", name: tool.name, arguments: JSON.stringify({ cmd: windows ? `& ${command}` : command }) }];
    if (tool.type === "function" && properties.command && /shell|exec/.test(tool.name)) return [{ type: "function_call", name: tool.name, arguments: JSON.stringify({ command: properties.command.type === "array" ? [node, command.match(/"([^"]+)"$/)[1]] : windows ? `& ${command}` : command }) }];
  }
  const code = tools.find((tool) => tool.type === "custom" && tool.name === "exec");
  return code ? [{ type: "custom_tool_call", name: "exec", input: `const cmd = ${JSON.stringify(windows ? `& ${command}` : command)}; const r = tools.exec_command ? await tools.exec_command({ cmd }) : await tools.shell_command({ command: cmd }); text(JSON.stringify(r));` }] : [];
};
codexVersion = (await run(process.execPath, [codexScript, "--version"], codexEnv)).text.trim();
const flags = ["--skip-git-repo-check", "--json"];
const x1 = await one("codex exec, tool", { tool: runs(script("look.mjs")), look: true }, async () => codexTold(await codexRun([...flags, "PARENT run the look command"])));
await one("codex exec, resume with tool", { tool: runs(script("look.mjs")) }, async () => codexTold(await codexRun(["resume", ...flags, x1.result.thread, "PARENT run the look command again"])));
await one("codex exec, first answer 401", { refuse: 1 }, async () => codexTold(await codexRun([...flags, "PARENT say something"])));
await one("codex exec, other keys in the environment", {}, async () => codexTold(await codexRun([...flags, "PARENT say something"], { OPENAI_API_KEY: OTHER, CODEX_API_KEY: OTHER })));
const withOther = { OPENAI_API_KEY: OTHER, PROBE_PLAIN_NAME: OTHER };
await one("codex exec, another key in the environment of a tool", { tool: runs(script("look.mjs")) }, async () => codexTold(await codexRun([...flags, "PARENT run the look command"], withOther)));
await one("codex exec, the same with the default excludes on", { tool: runs(script("look.mjs")) }, async () => codexTold(await codexRun(["-c", "shell_environment_policy.ignore_default_excludes=false", ...flags, "PARENT run the look command"], withOther)));
const spawnAgent = (tools, done) => {
  const flat = tools.flatMap((tool) => (tool.type === "namespace" ? (tool.tools ?? []).map((inner) => ({ ...inner, namespace: tool.name })) : [tool]));
  const tool = flat.find((one) => (done ? /wait_agent$/ : /spawn_agent$/).test(one.name ?? ""));
  if (!tool) return [];
  if (done) return [{ type: "function_call", name: tool.name, ...(tool.namespace ? { namespace: tool.namespace } : {}), arguments: JSON.stringify(tool.parameters?.properties?.timeout_ms ? { timeout_ms: 10000 } : {}) }];
  const wants = Object.keys(tool.parameters?.properties ?? {});
  const input = Object.fromEntries(wants.filter((name) => /^(message|prompt|task|task_name|name)$/.test(name)).map((name) => [name, name.includes("name") ? "helper_one" : "HELPER-TASK 1: answer with one word"]));
  return [{ type: "function_call", name: tool.name, ...(tool.namespace ? { namespace: tool.namespace } : {}), arguments: JSON.stringify(input) }];
};
await one("codex exec, a helper agent", { tool: spawnAgent, turns: 2 }, async () => codexTold(await codexRun([...flags, "PARENT start a helper"])));
await one("codex terminal, tool", { tool: runs(script("look.mjs")), look: true }, () => terminal(process.execPath, [codexScript], codexEnv, "PARENT run the look command", "codex-new"));
await one("codex terminal, resume with tool", { tool: runs(script("look.mjs")) }, () => terminal(process.execPath, [codexScript, "resume", x1.result.thread], codexEnv, "PARENT run the look command once more", "codex-resume"));
await one("codex account and models", {}, () => new Promise((done) => {
  const child = spawn(process.execPath, [codexScript, "app-server"], { cwd: work, env: codexEnv, stdio: ["pipe", "pipe", "ignore"] });
  let text = "";
  child.stdout.on("data", (part) => (text += part));
  const ask = (message) => child.stdin.write(`${JSON.stringify(message)}\n`);
  ask({ id: 0, method: "initialize", params: { clientInfo: { name: "ade", title: "ADE", version: "0" } } });
  setTimeout(() => { ask({ method: "initialized" }); ask({ id: 1, method: "account/read", params: { refreshToken: false } }); ask({ id: 2, method: "model/list", params: {} }); }, 1500);
  setTimeout(() => {
    child.kill();
    const answers = lines(text);
    done({ account: answers.find((one) => one.id === 1), models: answers.find((one) => one.id === 2)?.result?.data?.map((model) => model.id ?? model.model) });
  }, 6000);
}));
const rollouts = files(join(codexHome, "sessions")).map((path) => {
  const rows = lines(readFileSync(path, "utf8"));
  const meta = rows.find((row) => row.type === "session_meta")?.payload ?? {};
  return { file: slash(path.slice(codexHome.length + 1)), id: meta.id, provider: meta.model_provider, source: meta.source, parent: meta.parent_thread_id ?? meta.forked_from_id, usageRows: rows.filter((row) => JSON.stringify(row).includes('"token_count"')).length };
});
codexFiles = { withKey: holding(codexHome), rollouts };

}
// ---- What must hold
const of = (name) => cases.find((entry) => entry.name === name);
const key = (entry) => entry.model > 0 && entry.keys.join() === "helper";
const ran = (entry) => entry.called.length > 0 && entry.looked.some((text) => text.includes("variables with the key: []"));
const claims = [
  ...cases.filter((entry) => /tool$/.test(entry.name)).map((entry) => [`${entry.name}: key from the helper, tool ran, no variable of the tool holds the key`, key(entry) && ran(entry)]),
  ...[client].map((client) => [`${client}: a 401 makes it ask the helper again`, of(`${client} ${client === "claude" ? "print" : "exec"}, first answer 401`).helperAsked.length >= 2]),
  ["the launch's variable reaches the helper", cases.flatMap((entry) => entry.helperAsked).length > 0 && cases.flatMap((entry) => entry.helperAsked).every((ask) => ask.launch === client)],
  ["no file of the client holds the key", !(claudeFiles ?? codexFiles).withKey.length],
  ["no program holds the key in its arguments or variables", cases.flatMap((entry) => entry.requests).filter((request) => request.holders).every((request) => !request.holders.error && !request.holders.arguments.length && (typeof request.holders.variables === "string" || !request.holders.variables.length))],
  ...(client === "claude" ? [
  ["claude: the refused helper command did not print the key into the talk", of("claude print, the agent runs the helper itself").called.length > 0 && of("claude print, the agent runs the helper itself").requests.some((request) => request.done > 0) && !of("claude print, the agent runs the helper itself").keyInside],
  ["claude: the budget stops it", /budget/.test(of("claude print, budget 1 dollar, each answer 0.64").result.subtype ?? "")],
  ["claude: helper agents work on the same key", of("claude print, two helper agents").requests.filter((request) => request.helper).length >= 2 && key(of("claude print, two helper agents"))],
  ["claude: a hook keeps a helper agent from its first request", of("claude print, a hook refuses the helper agents").called.length > 0 && of("claude print, a hook refuses the helper agents").looked.some((text) => text.includes("NO-ROOM")) && !of("claude print, a hook refuses the helper agents").requests.some((request) => request.helper)],
  ] : [
  ["codex: a helper agent works on the same key", of("codex exec, a helper agent").requests.some((request) => request.helper) && key(of("codex exec, a helper agent"))],
  ]),
];
const report = { system: process.platform, claudeVersion, codexVersion, claims, claudeFiles, codexFiles, cases };
writeFileSync(join(out, `report-${client}.json`), JSON.stringify(report, null, 1));
console.log(`\n# ${process.platform}: ${claudeVersion}, ${codexVersion}`);
for (const [text, held] of claims) console.log(`${held ? "HOLDS" : "FAILS"}  ${text}`);
console.log(JSON.stringify({ claudeFiles, codexFiles }, null, 1));
rmSync(NOTES, { force: true });
server.close();
process.exit(claims.every(([, held]) => held) ? 0 : 1);
