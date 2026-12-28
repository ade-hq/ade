import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createServer as helperServer } from "node:net";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const [client, version, executable] = process.argv.slice(2);
assert(["claude", "codex"].includes(client) && /^\d+\.\d+\.\d+$/.test(version));
const claude = client === "claude";
const home = await mkdtemp("/tmp/ade-1111-census-");
const socket = join(home, "fixture.sock");
const helper = fileURLToPath(new URL("./helper.mjs", import.meta.url));
const fixturePass = "synthetic-" + crypto.randomUUID();
let helperCalls = 0;
const daemon = helperServer((peer) => {
  helperCalls++;
  peer.end(fixturePass);
});
daemon.listen(socket);
await once(daemon, "listening");

const fields = new Set();
const tools = new Set();
const headers = new Set();
const betas = new Set();
let counted = 0;
let modelRequests = 0;
let invalid = false;
const safeName = /^[a-zA-Z0-9_-]{1,80}$/;
function add(set, name) {
  if (safeName.test(name)) set.add(name);
  else invalid = true;
}

const vendor = createServer(async (request, response) => {
  try {
    const path = request.url.split("?")[0];
    if (!["/v1/messages", "/v1/messages/count_tokens", "/v1/responses"].includes(path)) {
      response.writeHead(404).end();
      request.resume();
      return;
    }
    const authenticated = (claude && request.headers["x-api-key"] === fixturePass)
      || request.headers.authorization === "Bearer " + fixturePass;
    if (!authenticated) {
      invalid = true;
      response.writeHead(401).end();
      request.resume();
      return;
    }
    const chunks = [];
    let length = 0;
    for await (const chunk of request) {
      length += chunk.length;
      if (length > 1024 * 1024) throw new Error("request limit");
      chunks.push(chunk);
    }
    const body = JSON.parse(Buffer.concat(chunks).toString("utf8"));
    for (const name of Object.keys(body)) add(fields, name);
    for (const tool of Array.isArray(body.tools) ? body.tools : []) {
      add(tools, typeof tool.type === "string" ? tool.type : "implicit");
    }
    for (const name of Object.keys(request.headers)) add(headers, name);
    // These are public protocol feature names. No arbitrary header value is printed.
    for (const beta of (request.headers["anthropic-beta"] ?? "").split(",").map((x) => x.trim())) {
      if (beta) {
        if (/^[a-z0-9-]+-\d{4}-?\d{2}-?\d{2}$/.test(beta)) add(betas, beta);
        else invalid = true;
      }
    }
    if (path.endsWith("/count_tokens")) {
      counted++;
      response.writeHead(200, { "content-type": "application/json" }).end('{"input_tokens":1}');
      return;
    }
    modelRequests++;
    // A 400 ends the sample. The evidence is the authenticated incoming request.
    const error = claude
      ? { type: "error", error: { type: "invalid_request_error", message: "fixture complete" } }
      : { error: { type: "invalid_request_error", code: "invalid_request", message: "fixture complete" } };
    response.writeHead(400, { "content-type": "application/json" }).end(JSON.stringify(error));
  } catch {
    invalid = true;
    response.destroy();
  }
});
vendor.listen(0, "127.0.0.1");
await once(vendor, "listening");
const origin = `http://127.0.0.1:${vendor.address().port}`;
try {
  const env = { PATH: "/usr/bin:/bin", HOME: home, LANG: "C.UTF-8" };
  let args;
  if (claude) {
    const settings = join(home, "settings.json");
    const command = [process.execPath, helper, socket]
      .map((arg) => "'" + arg.replaceAll("'", "'\\''") + "'")
      .join(" ");
    await writeFile(settings, JSON.stringify({ apiKeyHelper: command }));
    Object.assign(env, {
      ANTHROPIC_BASE_URL: origin,
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      CLAUDE_CODE_DISABLE_AUTO_MEMORY: "1",
    });
    args = ["-p", "--settings", settings, "--output-format", "json", "--model", "claude-opus-5-6",
      "Reply OK. Do not use tools."];
  } else {
    env.CODEX_HOME = home;
    const quote = JSON.stringify;
    await writeFile(join(home, "config.toml"), `model_provider = "fixture"
[features]
apps = false
[model_providers.fixture]
name = "Loopback fixture"
base_url = ${quote(origin + "/v1")}
wire_api = "responses"
supports_websockets = false
request_max_retries = 0
stream_max_retries = 0
[model_providers.fixture.auth]
command = ${quote(process.execPath)}
args = ${quote([helper, socket])}
`);
    args = ["exec", "--json", "--skip-git-repo-check", "-m", "gpt-5.4", "Reply OK. Do not use tools."];
  }
  const processResult = spawn(executable, args, {
    cwd: home, env, stdio: "ignore", timeout: 45_000, killSignal: "SIGKILL",
  });
  const [exit, signal] = await once(processResult, "close");
  const names = (set) => [...set].sort().join(",") || "none";
  console.log(`CENSUS client=${client} version=${version} exit=${exit} signal=${signal ?? "none"} helper=${helperCalls} inference=${modelRequests} count=${counted}`);
  console.log(`FIELDS ${names(fields)}\nTOOLS ${names(tools)}\nHEADERS ${names(headers)}\nBETAS ${names(betas)}`);
  assert(modelRequests > 0 && helperCalls > 0 && !invalid && !signal,
    "expected an authenticated model request and terminal fixture response");
} finally {
  vendor.close();
  daemon.close();
  await rm(home, { recursive: true, force: true });
}
