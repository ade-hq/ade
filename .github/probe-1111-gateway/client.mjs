import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { mkdtemp, mkdir, writeFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";

const [fixture, kind, version, executable] = process.argv.slice(2);
const helper = fileURLToPath(new URL("./helper.mjs", import.meta.url));
const root = await mkdtemp("/tmp/ade-gw-");
const binaries = "/usr/bin:/bin";
const core = spawn(fixture, [root], {
  env: { PATH: binaries, ADE_GATEWAY_PROBE_RESPONSE: "1" },
  stdio: ["ignore", "pipe", "pipe"],
});
let accepted = 0;
let rejected = 0;
createInterface({ input: core.stderr }).on("line", (line) => {
  if (line === "arrival accepted=true") accepted++;
  if (line === "arrival accepted=false") rejected++;
});
const lines = createInterface({ input: core.stdout });
const [origin] = await once(lines, "line");
assert.match(origin, /^http:\/\/127\.0\.0\.1:\d+$/);
let helperCalls = 0;
lines.on("line", (line) => { if (line === "helper") helperCalls++; });

let proxyMessages = 0;
let proxyCredentials = 0;
const proxy = createServer((request, response) => {
  // Count only the model call. Startup telemetry and setting lookups are separate.
  if (/\/(messages|responses)(?:\?|$)/.test(request.url)) {
    proxyMessages++;
    if (request.headers.authorization || request.headers["x-api-key"]) proxyCredentials++;
  }
  request.resume();
  response.writeHead(418, { "content-type": "application/json", connection: "close" });
  response.end('{"error":{"message":"loopback proxy control"}}');
});
proxy.listen(0, "127.0.0.1");
await once(proxy, "listening");
const proxyAddress = `http://127.0.0.1:${proxy.address().port}`;

async function turn(arm, target, bypass) {
  proxyMessages = 0;
  proxyCredentials = 0;
  const initialHelperCalls = helperCalls;
  const initialAccepted = accepted;
  const initialRejected = rejected;
  const home = join(root, arm);
  await mkdir(home);
  const oldExceptions = "previous.invalid,.internal.invalid";
  const exceptions = bypass ? `${oldExceptions},127.0.0.1` : oldExceptions;
  const env = {
    PATH: binaries, HOME: home, LANG: "C.UTF-8",
    HTTP_PROXY: proxyAddress, HTTPS_PROXY: proxyAddress, ALL_PROXY: proxyAddress,
    NO_PROXY: exceptions, no_proxy: exceptions,
  };
  let args;
  if (kind === "claude") {
    const settings = join(home, "probe-settings.json");
    const helperCommand = [process.execPath, helper, join(root, "helper.sock")]
      .map((arg) => `'${arg.replaceAll("'", "'\\''")}'`).join(" ");
    await writeFile(settings, JSON.stringify({ apiKeyHelper: helperCommand }));
    Object.assign(env, {
      ANTHROPIC_BASE_URL: target,
      CLAUDE_CODE_API_KEY_HELPER_TTL_MS: "60000",
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      CLAUDE_CODE_DISABLE_AUTO_MEMORY: "1",
    });
    args = ["-p", "--settings", settings, "--output-format", "json", "--model",
      "claude-opus-5-6", "Reply OK. Do not use tools."];
  } else {
    env.CODEX_HOME = home;
    const value = JSON.stringify;
    await writeFile(join(home, "config.toml"), `model_provider = "gateway"
[features]
apps = false
[model_providers.gateway]
name = "Loopback fixture"
base_url = ${value(target + "/v1")}
wire_api = "responses"
supports_websockets = false
request_max_retries = 0
stream_max_retries = 0
[model_providers.gateway.auth]
command = ${value(process.execPath)}
args = ${value([helper, join(root, "helper.sock")])}
refresh_interval_ms = 60000
`);
    args = ["exec", "--json", "--skip-git-repo-check", "-m", "gpt-5.4", "Reply OK. Do not use tools."];
  }
  const child = spawn(executable, args, {
    cwd: home, env, timeout: 45_000, killSignal: "SIGKILL", stdio: "ignore",
  });
  const [exit, signal] = await once(child, "close");
  const gatewayAccepted = accepted - initialAccepted;
  const gatewayRejected = rejected - initialRejected;
  const helpers = helperCalls - initialHelperCalls;
  console.log(`RESULT kind=${kind} version=${version} arm=${arm} gatewayAccepted=${gatewayAccepted} gatewayRejected=${gatewayRejected} helper=${helpers} proxy=${proxyMessages} proxyWithPass=${proxyCredentials} exit=${exit} signal=${signal ?? "none"}`);
  return { gatewayAccepted, gatewayRejected, helpers, proxied: proxyMessages, signal };
}

try {
  const bypass = await turn("bypass", origin, true);
  const control = await turn("without-exception", origin, false);
  assert(bypass.gatewayAccepted > 0 && bypass.gatewayRejected === 0 && bypass.helpers > 0
    && bypass.proxied === 0 && !bypass.signal,
    "expected an authenticated loopback request, no proxy delivery, and a terminal response");
  if (control.proxied === 0) {
    assert(control.gatewayAccepted > 0 && control.gatewayRejected === 0 && control.helpers > 0
      && !control.signal, "proxy control reached neither listener or did not end");
    const proxyCheck = await turn("proxy-positive", "http://192.0.2.1", false);
    assert(proxyCheck.proxied > 0 && !proxyCheck.signal,
      "proxy did not finish the synthetic non-loopback request");
    console.log(`RESULT kind=${kind} version=${version} loopback=built-in-bypass`);
  } else {
    assert(control.gatewayAccepted === 0 && control.gatewayRejected === 0 && !control.signal,
      "control also reached the gateway or did not end");
  }
} finally {
  proxy.close();
  if (core.exitCode === null && core.signalCode === null) {
    const closed = once(core, "close");
    core.kill();
    await closed;
  }
  await rm(root, { recursive: true, force: true });
}
