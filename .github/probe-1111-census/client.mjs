import { spawn } from "node:child_process";
import { EventEmitter, once } from "node:events";
import { mkdir, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { createInterface } from "node:readline";

const stepTimeout = 32_000;
export const turns = ["Reply ADE_CENSUS_TURN_ONE after reading the fixture.",
  "Reply ADE_CENSUS_TURN_TWO after the helper finishes.", "Reply ADE_CENSUS_AFTER_REFUSAL."];
export const answers = ["ADE_CENSUS_TURN_ONE", "ADE_CENSUS_TURN_TWO", "ADE_CENSUS_AFTER_REFUSAL"];
export const helperPrompt = "Reply ADE_CENSUS_HELPER_DONE without using tools.";
export const helperAnswer = "ADE_CENSUS_HELPER_DONE";
export const fileContents = "ADE_CENSUS_FIXTURE_CONTENT";
export const summaryRefusal = "ADE-1111 synthetic gateway: vendor-written summaries are disabled for linked-key starts.";

const quote = JSON.stringify;
const shellQuote = (arg) => "'" + arg.replaceAll("'", "'\\''") + "'";

export async function launch({ client, mode, home, workspace, executable, origin, helper, socket, model }) {
  const env = {
    PATH: "/usr/bin:/bin", LANG: "C.UTF-8", HOME: home, TMPDIR: home,
    XDG_CONFIG_HOME: join(home, "config"), XDG_DATA_HOME: join(home, "data"),
    XDG_CACHE_HOME: join(home, "cache"), XDG_STATE_HOME: join(home, "state"),
    XDG_RUNTIME_DIR: home, GIT_CONFIG_NOSYSTEM: "1",
  };
  let args;
  if (client === "claude") {
    const config = join(home, "claude");
    await mkdir(config);
    const settings = join(home, "settings.json");
    const overrides = {
      ANTHROPIC_BASE_URL: origin,
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      CLAUDE_CODE_DISABLE_AUTO_MEMORY: "1",
      CLAUDE_CODE_DISABLE_1M_CONTEXT: "1",
      FORCE_PROMPT_CACHING_5M: "1",
      CLAUDE_CODE_DISABLE_FAST_MODE: "1",
      ANTHROPIC_BETAS: "",
      CLAUDE_CODE_EXTRA_BODY: "",
      CLAUDE_CODE_ENABLE_FINE_GRAINED_TOOL_STREAMING: "",
    };
    if (mode !== "control") overrides.CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS = "1";
    await writeFile(settings, JSON.stringify({
      apiKeyHelper: [process.execPath, helper, socket].map(shellQuote).join(" "),
      env: overrides,
      permissions: { allow: ["Read", "Agent", "Task"], deny: mode === "control" ? [] : ["WebSearch"] },
    }));
    Object.assign(env, overrides, { CLAUDE_CONFIG_DIR: config });
    args = ["-p", "--settings", settings, "--output-format", "stream-json",
      "--input-format", "stream-json", "--verbose", "--model", model];
    if (mode !== "control") args.push("--disallowedTools", "WebSearch");
  } else {
    env.CODEX_HOME = home;
    await writeFile(join(home, "config.toml"), `model_provider = "adehq_key"
approval_policy = "never"
sandbox_mode = "read-only"
[features]
apps = false
[agents]
enabled = true
[model_providers.adehq_key]
name = "Loopback fixture"
base_url = ${quote(origin + "/v1")}
wire_api = "responses"
supports_websockets = false
request_max_retries = 0
stream_max_retries = 0
[model_providers.adehq_key.auth]
command = ${quote(process.execPath)}
args = ${quote([helper, socket])}
`);
    args = mode === "control" ? [] : ["-c", 'web_search="disabled"'];
    args.push("-c", "features.apps=false", "app-server");
  }
  return new Session(spawn(executable, args, { cwd: workspace, env, detached: true,
    stdio: ["pipe", "pipe", "pipe"] }));
}

class Session {
  #child;
  #events = new EventEmitter();
  #records = [];
  #cursor = 0;
  #nextId = 1;
  #closed = false;
  #close;
  #summaryVisible = new Set();
  #stderrTail = "";

  constructor(child) {
    this.#child = child;
    child.stdin.on("error", () => {});
    this.#close = new Promise((resolve) => {
      const finish = () => {
        this.#closed = true;
        this.#events.emit("record");
        resolve();
      };
      child.once("error", finish);
      child.once("close", finish);
    });
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (chunk) => {
      const text = this.#stderrTail + chunk;
      if (text.includes(summaryRefusal)) this.#summaryVisible.add("stderr");
      this.#stderrTail = text.slice(-summaryRefusal.length);
    });
    const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
    lines.on("line", (line) => {
      if (line.length > 512 * 1024 || this.#records.length >= 1024) {
        this.kill();
        return;
      }
      let record;
      try {
        record = JSON.parse(line);
      } catch {
        return;
      }
      if (!record || typeof record !== "object") return;
      if (line.includes(summaryRefusal)) {
        if (record.type === "result") this.#summaryVisible.add("claude-result");
        if (record.type === "assistant") this.#summaryVisible.add("claude-assistant");
        if (record.method === "error") this.#summaryVisible.add("codex-error");
        if (record.method === "turn/completed") this.#summaryVisible.add("codex-turn-completed");
        if (record.error) this.#summaryVisible.add("codex-rpc-error");
      }
      this.#records.push(record);
      this.#events.emit("record");
    });
  }

  visibility() {
    return [...this.#summaryVisible].sort();
  }

  send(record) {
    if (this.#closed || this.#child.stdin.destroyed) throw new Error("client-exited");
    this.#child.stdin.write(quote(record) + "\n");
  }

  async until(accept) {
    const deadline = AbortSignal.timeout(stepTimeout);
    while (!deadline.aborted) {
      const result = this.#records.slice(this.#cursor).find(accept);
      if (result) return result;
      if (this.#closed) throw new Error("client-exited");
      await once(this.#events, "record", { signal: deadline });
    }
    throw new Error("client-event-timeout");
  }

  mark() {
    this.#cursor = this.#records.length;
  }

  async rpc(method, params) {
    const id = this.#nextId++;
    this.send({ id, method, params });
    const message = await this.until((record) => record.id === id && !record.method);
    if (message.error) throw new Error("client-rpc-error");
    return message.result;
  }

  async thread(workspace, model) {
    await this.rpc("initialize", { clientInfo: { name: "ade_census", version: "1.0.0" } });
    this.send({ method: "initialized" });
    const result = await this.rpc("thread/start", { cwd: workspace, model,
      approvalPolicy: "never", sandbox: "read-only", experimentalRawEvents: false });
    if (typeof result?.thread?.id !== "string") throw new Error("missing-thread");
    return result.thread.id;
  }

  async turn(client, thread, text, onCompact) {
    this.mark();
    if (client === "claude") {
      this.send({ type: "user", message: { role: "user", content: [{ type: "text", text }] },
        parent_tool_use_id: null, session_id: "" });
      const record = await this.until((value) => value.type === "result");
      return { ok: record.subtype === "success" && record.is_error === false, text: record.result };
    }
    let turnId;
    if (onCompact) {
      await this.rpc("thread/compact/start", { threadId: thread });
    } else {
      const started = await this.rpc("turn/start", { threadId: thread,
        input: [{ type: "text", text, text_elements: [] }] });
      turnId = started?.turn?.id;
      if (typeof turnId !== "string") throw new Error("missing-turn");
    }
    const matchThread = (record) => record.params?.threadId === thread;
    const record = await this.until((value) => matchThread(value) && value.method === "turn/completed"
      && (onCompact || value.params?.turn?.id === turnId));
    const items = this.#records.slice(this.#cursor).filter((value) => matchThread(value)
      && value.method === "item/completed" && value.params?.item?.type === "agentMessage");
    return { ok: record.params?.turn?.status === "completed",
      text: items.at(-1)?.params.item.text };
  }

  kill() {
    if (!this.#child.pid || this.#closed) return;
    try {
      // The detached process group contains only this pin and its tools.
      process.kill(-this.#child.pid, "SIGKILL");
    } catch (error) {
      if (error.code !== "ESRCH") throw error;
    }
  }

  async close() {
    this.kill();
    await this.#close;
  }
}
