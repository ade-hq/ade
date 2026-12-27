// Who is signed in, asked of the official Claude Code against a stand-in service on loopback.
// Every sign-in here is made up. The same scenes run on Linux, macOS and Windows.
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { chmodSync, existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, unlinkSync, writeFileSync } from "node:fs";
import { createServer as createProxy } from "node:http";
import { createServer } from "node:https";
import { connect } from "node:net";
import { homedir, tmpdir, userInfo } from "node:os";
import { join, relative } from "node:path";
import { gunzipSync } from "node:zlib";

const [program, files, chosen = "all", older] = process.argv.slice(2);
const mac = process.platform === "darwin";
const ACCOUNT = "00000000-0000-4000-8000-000000000001";
const ORGANIZATION = "00000000-0000-4000-8000-000000000002";
const KEPT = "cachedUsageUtilization";
const sleep = (ms) => new Promise((done) => setTimeout(done, ms));
const word = (name, number) => `${name}~${number}`;

// The service.
const people = new Map();
const person = (name) => {
  if (!people.has(name)) people.set(name, { renewals: 0, ranOut: false, from: 0, waits: 0, seen: [] });
  return people.get(name);
};
let used = 10;
const answers = {
  "/api/hello": () => ({}),
  "/api/oauth/usage": () => {
    used = 10 + ((used + 1) % 50);
    const at = (days) => new Date(Date.now() + 10_800_000 + days * 86_400_000).toISOString().replace(/\.\d+Z/, "Z");
    const row = (kind, group, percent, days) => ({ kind, group, percent, scope: null, resets_at: at(days), severity: "normal", is_active: days === 0 });
    return { five_hour: { utilization: used, resets_at: at(0) }, seven_day: { utilization: 5, resets_at: at(5) }, seven_day_oauth_apps: null,
      seven_day_opus: null, seven_day_sonnet: null, limits: [row("session", "session", used, 0), row("weekly_all", "weekly", 5, 5)],
      extra_usage: { is_enabled: false, monthly_limit: null, used_credits: null, utilization: null } };
  },
  "/api/oauth/profile": () => ({
    account: { uuid: ACCOUNT, full_name: "Stand-in", display_name: "Stand-in", email: "owner@example.invalid", has_claude_max: true, has_claude_pro: false,
      created_at: "2026-01-01T00:00:00Z" },
    organization: { uuid: ORGANIZATION, name: "Stand-in", organization_type: "claude_max", billing_type: "stripe_subscription",
      rate_limit_tier: "default_claude_max_5x", has_extra_usage_enabled: false, subscription_status: "active" } }),
};
// What was asked without a sign-in of the stand.
const strays = new Set();
// Which client a connection comes from: each has a door of its own.
const sentBy = new Map();
// A made-up key, and what the turns of each sign-in arrived with. The credential itself is never printed.
const keyOf = (name) => `made-up-key-${name}`;
const turns = [];
const turn = (request, body, response) => {
  const token = (request.headers.authorization ?? "").replace(/^Bearer /, "");
  const key = String(request.headers["x-api-key"] ?? "");
  const name = token.includes("~") ? token.split("~")[0] : (key || token).replace("made-up-key-", "");
  let asks = {};
  try { asks = JSON.parse(body.toString()); } catch { /* Told as it is. */ }
  turns.push({ name, by: key ? "THE KEY" : token.includes("~") ? "the plan" : token ? "THE KEY AS A TOKEN" : "nothing" });
  const said = { id: "msg_stand", type: "message", role: "assistant", model: asks.model ?? "stand", content: [], stop_reason: null, stop_sequence: null,
    usage: { input_tokens: 1, output_tokens: 1 } };
  if (!asks.stream) {
    const whole = JSON.stringify({ ...said, content: [{ type: "text", text: "hello" }], stop_reason: "end_turn" });
    response.writeHead(200, { "content-type": "application/json", "content-length": Buffer.byteLength(whole), connection: "close" });
    return response.end(whole);
  }
  response.writeHead(200, { "content-type": "text/event-stream", connection: "close" });
  const send = (type, more) => response.write(`event: ${type}\ndata: ${JSON.stringify({ type, ...more })}\n\n`);
  send("message_start", { message: said });
  send("content_block_start", { index: 0, content_block: { type: "text", text: "" } });
  send("content_block_delta", { index: 0, delta: { type: "text_delta", text: "hello" } });
  send("content_block_stop", { index: 0 });
  send("message_delta", { delta: { stop_reason: "end_turn", stop_sequence: null }, usage: { output_tokens: 1 } });
  send("message_stop", {});
  response.end();
};
// A sign-in through the browser: its code is the name, and for which of the two ways.
const signsIn = (text, say) => {
  let code;
  try { code = JSON.parse(text).code; } catch { code = new URLSearchParams(text).get("code"); }
  const [way, name] = String(code).split(".");
  asked.push({ at: Date.now(), what: `a sign-in by ${way}` });
  if (!people.has(name)) return say(400, { error: "invalid_grant" });
  const token = word(name, person(name).renewals);
  return say(200, { token_type: "Bearer", access_token: token, refresh_token: token, expires_in: 28_800,
    scope: way === "console" ? "org:create_api_key user:profile" : "user:inference user:profile user:sessions:claude_code",
    account: { uuid: ACCOUNT, email_address: "owner@example.invalid" }, organization: { uuid: ORGANIZATION, name: "Stand-in" } });
};
const asked = [];
const server = createServer({ key: readFileSync(join(files, "server.key")), cert: readFileSync(join(files, "server.crt")) }, (request, response) => {
  const parts = [];
  request.on("data", (part) => parts.push(part));
  request.on("end", async () => {
    let body = Buffer.concat(parts);
    if (request.headers["content-encoding"] === "gzip") body = gunzipSync(body);
    const path = request.url.split("?")[0];
    if (path === "/v1/messages") return turn(request, body, response);
    const renews = path.endsWith("/oauth/token");
    const text = body.toString();
    let shown = (request.headers.authorization ?? "").replace(/^Bearer /, "");
    if (renews) {
      try { shown = JSON.parse(text).refresh_token; } catch { shown = new URLSearchParams(text).get("refresh_token"); }
    }
    const say = (status, value) => {
      const whole = JSON.stringify(value);
      response.writeHead(status, { "content-type": "application/json", "content-length": Buffer.byteLength(whole), connection: "close" });
      response.end(whole);
    };
    if (renews && text.includes("authorization_code")) return signsIn(text, say);
    const name = String(shown ?? "").split("~")[0];
    asked.push({ at: Date.now(), what: `${request.method} ${request.headers.host}${path}${people.has(name) ? "" : " (no sign-in)"}` });
    if (!people.has(name)) strays.add(`${request.method} ${request.headers.host}${path}`);
    if (!people.has(name)) return say(path === "/api/hello" ? 200 : 401, {});
    const who = person(name);
    who.seen.push(path);
    if (renews) {
      if (shown !== word(name, who.renewals)) {
        who.refused = (who.refused ?? 0) + 1;
        return say(400, { error: "invalid_grant", error_description: "Refresh token is used up" });
      }
      const next = word(name, ++who.renewals);
      const told = { by: sentBy.get(request.socket.remotePort) ?? "unknown", at: Date.now(), end: null };
      (who.told ??= []).push(told);
      await sleep(who.waits * 1000);
      told.end = Date.now();
      return say(200, { token_type: "Bearer", access_token: next, refresh_token: next, expires_in: 28_800,
        scope: "user:inference user:profile user:sessions:claude_code",
        account: { uuid: ACCOUNT, email_address: "owner@example.invalid" }, organization: { uuid: ORGANIZATION, name: "Stand-in" } });
    }
    // The last sign-in, until it runs out.
    if (shown !== word(name, who.renewals) || (who.ranOut && who.renewals === who.from))
      return say(401, { type: "error", error: { type: "authentication_error", message: "stand-in" } });
    if (path === "/api/oauth/claude_cli/create_api_key") return say(200, { raw_key: keyOf(name) });
    if (path === "/api/oauth/claude_cli/roles") return say(200, { organization_role: "admin", workspace_role: null, organization_name: "Stand-in" });
    if (path === "/api/claude_code/settings") return who.remote ? say(200, { uuid: ORGANIZATION, checksum: "sha256:stand", settings: who.remote }) : say(404, {});
    const known = answers[path];
    if (!known) return say(404, {});
    const told = known();
    if (who.remote && told.organization) told.organization.organization_type = "claude_team";
    return say(200, told);
  });
});

// The sign-in, in the file or in the keychain of macOS.
const service = (home) => `Claude Code-credentials-${createHash("sha256").update(home).digest("hex").slice(0, 8)}`;
const keychain = (home) => {
  if (!mac) return null;
  try {
    return execFileSync("security", ["find-generic-password", "-s", service(home), "-w"], { stdio: ["ignore", "pipe", "ignore"] }).toString().trim();
  } catch { return null; }
};
const readable = (text) => (text.startsWith("{") ? text : Buffer.from(text, "hex").toString());
const signIn = (home) => {
  const kept = keychain(home);
  if (kept) return { place: "keychain", value: JSON.parse(readable(kept)) };
  const file = join(home, ".credentials.json");
  return existsSync(file) ? { place: "file", value: JSON.parse(readFileSync(file, "utf8")) } : { place: "nowhere", value: null };
};
const saveSignIn = (home, name, number, lasts, place) => {
  const value = JSON.stringify({ organizationUuid: ORGANIZATION, claudeAiOauth: { accessToken: word(name, number), refreshToken: word(name, number),
    expiresAt: Date.now() + lasts, scopes: ["user:inference", "user:profile", "user:sessions:claude_code"], subscriptionType: "max",
    rateLimitTier: "default_claude_max_5x" } });
  if (place === "keychain")
    execFileSync("security", ["add-generic-password", "-U", "-a", userInfo().username, "-s", service(home), "-w", value], { stdio: "ignore" });
  else writeFileSync(join(home, ".credentials.json"), value);
};
const whole = (home, name) => {
  const { value } = signIn(home);
  return value?.claudeAiOauth?.refreshToken === word(name, person(name).renewals) ? "WHOLE" : "LOST";
};

// The client.
const root = realpathSync(mkdtempSync(join(tmpdir(), "stand-")));
const empty = join(root, "empty");
const ownHome = join(root, "own-home");
mkdirSync(empty);
mkdirSync(ownHome);
const environment = (home, more = {}) => {
  const env = { ...process.env, CLAUDE_CONFIG_DIR: home, CI: "1", DISABLE_AUTOUPDATER: "1", DISABLE_TELEMETRY: "1", DISABLE_ERROR_REPORTING: "1",
    CLAUDE_CODE_DISABLE_TERMINAL_TITLE: "1", ENABLE_CLAUDEAI_MCP_SERVERS: "false", ...more };
  for (const name of Object.keys(env)) if (/^(ANTHROPIC|CLAUDE_CODE_OAUTH)/.test(name) && !(name in more)) delete env[name];
  return env;
};
const status = (home, more, build = program) =>
  new Promise((done, fail) => {
    const begun = performance.now();
    const child = spawn(build, ["auth", "status"], { cwd: home, env: environment(home, more), stdio: ["ignore", "pipe", "ignore"] });
    let said = "";
    child.stdout.on("data", (part) => (said += part));
    child.on("error", fail);
    child.on("close", (code) => {
      let told = {};
      try { told = JSON.parse(said); } catch { /* No answer. */ }
      done({ ms: Math.round(performance.now() - begun), code, method: told.loggedIn ? told.authMethod : "nobody" });
    });
  });
// A client whose input stays open: `ask` is one control request.
const open = (home, ask, more, build = program) => {
  const begun = performance.now();
  const child = spawn(build, ["--safe-mode", "--setting-sources", "", "--settings", '{"disableAllHooks":true}', "--strict-mcp-config", "--tools", "",
    "--print", "--output-format", "stream-json", "--verbose", "--no-session-persistence", "--input-format", "stream-json"],
  { cwd: empty, env: environment(home, more), stdio: ["pipe", "pipe", "ignore"] });
  let rest = "";
  const answered = new Promise((done) => {
    child.stdout.on("data", (part) => {
      rest += part;
      const lines = rest.split("\n");
      rest = lines.pop();
      for (const line of lines) {
        let told;
        try { told = JSON.parse(line); } catch { continue; }
        if (told.type === "control_response") done({ ms: Math.round(performance.now() - begun), told: told.response });
      }
    });
    child.on("close", () => done({ ms: Math.round(performance.now() - begun), told: null }));
  });
  const ended = new Promise((done) => child.on("close", (code) => done({ ms: Math.round(performance.now() - begun), code })));
  child.stdin.write(JSON.stringify({ type: "control_request", request_id: "ask", request: ask }) + "\n");
  return { answered, ended, close: () => child.stdin.end() };
};
const LIMITS = { subtype: "get_usage", skip_behaviors: true };
const WHO = { subtype: "initialize" };

const stateOf = (home) => JSON.parse(readFileSync(join(home, ".claude.json"), "utf8"));
const FIRST = { hasCompletedOnboarding: true, theme: "dark", oauthAccount: { accountUuid: ACCOUNT, emailAddress: "owner@example.invalid",
  displayName: "Stand-in", organizationUuid: ORGANIZATION, organizationName: "Stand-in", organizationRole: "admin", workspaceRole: null,
  organizationType: "claude_max", billingType: "stripe_subscription", hasExtraUsageEnabled: false } };

/** A folder with a sign-in. `before`: what was asked there while the sign-in was good. */
async function folder(name, before) {
  const home = join(root, name);
  mkdirSync(home);
  writeFileSync(join(home, ".claude.json"), JSON.stringify(FIRST));
  const who = person(name);
  // On macOS the client moves the sign-in into the keychain when it renews it. As in life, it is there first.
  if (mac) {
    saveSignIn(home, name, 0, -86_400_000, "file");
    who.ranOut = true;
    who.from = 0;
    const first = open(home, LIMITS);
    await first.answered;
    await sleep(3000);
    first.close();
    await first.ended;
    who.ranOut = false;
    if (signIn(home).place !== "keychain") console.log(`MEASURED place | ${name} | the sign-in is in the ${signIn(home).place}`);
    if (before === "nothing" || before === "status of nobody") writeFileSync(join(home, ".claude.json"), JSON.stringify(FIRST));
  } else saveSignIn(home, name, 0, 86_400_000, "file");
  if (before === "limits" || before === "limits, stripped") {
    const first = open(home, LIMITS);
    await first.answered;
    await sleep(1500);
    first.close();
    await first.ended;
  }
  if (before === "status") await status(home);
  if (before === "limits, stripped") writeFileSync(join(home, ".claude.json"), JSON.stringify({ ...FIRST, [KEPT]: stateOf(home)[KEPT] }));
  return home;
}
/** Its sign-in runs out, and the next renewal takes so long. */
function runsOut(home, name, waits) {
  const who = person(name);
  const { place } = signIn(home);
  Object.assign(who, { ranOut: true, from: who.renewals, waits, seen: [], told: [] });
  saveSignIn(home, name, who.renewals, -86_400_000, place);
  return place;
}

let count = 0;
const jobs = [];
const scene = (group, what, run) => {
  if ((chosen === "all" || chosen.split(",").includes(group)) && (!process.env.ONLY || new RegExp(process.env.ONLY).test(what)))
    jobs.push(async () => {
      const name = `n${++count}`;
      try { console.log(`MEASURED ${group} | ${what} | ${await run(name)}`); } catch (error) { console.log(`MEASURED ${group} | ${what} | BROKEN ${error.stack}`); }
    });
};
const short = (all) => all.map((one) => `${one.ms}ms ${one.method}`).join(", ");
const renewedNow = (name) => person(name).renewals - person(name).from;
// Settings of an organisation on this machine. Their hooks and their key command write one word each.
const calledBy = async (name, run) => {
  const calls = join(root, `${name}-calls`);
  writeFileSync(calls, "");
  const said = await run({ STAND_CALLS: calls.replaceAll("\\", "/") });
  const words = readFileSync(calls, "utf8").split(/\s+/).filter(Boolean);
  return `${said}; called: ${words.length ? words.sort().join(" ") : "nothing"}`;
};
// A client that stays open and is no session: the tools of Claude Code, served to another program.
const serve = (home, { STAND_ARGS = "", ...more } = {}, build = program, before = []) => {
  const begun = performance.now();
  const child = spawn(build, [...before, ...STAND_ARGS.split(" ").filter(Boolean), "mcp", "serve"], { cwd: empty, env: environment(home, more), stdio: ["pipe", "pipe", "ignore"] });
  let rest = "";
  const answered = new Promise((done) => {
    child.stdout.on("data", (part) => {
      rest += part;
      if (rest.includes("\n")) done({ ms: Math.round(performance.now() - begun), told: rest.slice(0, 160).trim() });
    });
    child.on("close", () => done({ ms: Math.round(performance.now() - begun), told: null }));
  });
  const ended = new Promise((done) => child.on("close", (code) => done({ ms: Math.round(performance.now() - begun), code })));
  child.stdin.on("error", () => {});
  child.stdin.write(JSON.stringify({ jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "stand", version: "1" } } }) + "\n");
  return { pid: child.pid, answered, ended, close: () => child.stdin.end(), kill: () => child.kill() };
};
const served = async (home, more = {}, build = program) => {
  const held = serve(home, more, build);
  const first = await Promise.race([held.answered, sleep(40_000).then(() => ({ ms: "none in 40000", told: null }))]);
  return { held, first };
};
const leaves = async (held) => {
  held.close();
  const end = await Promise.race([held.ended, sleep(10_000).then(() => null)]);
  if (!end) {
    held.kill();
    await Promise.race([held.ended, sleep(5_000)]);
  }
  return end ? `left ${end.code}` : "does not leave when its input is closed";
};

// Every hook that an organisation can set is called here by its name, and the control shows which of them the client knows.
const ordinary = (home, more, args) => new Promise((done) => {
  const child = spawn(program, args, { cwd: empty, env: environment(home, more), stdio: "ignore" });
  const late = setTimeout(() => child.kill(), 60_000);
  child.on("close", (code) => { clearTimeout(late); done(`ended with ${code}`); });
});
const HOOKS = JSON.parse(process.env.STAND_HOOKS ?? "{}");
// `remote`: the service sends the same settings to the account of a team, as an organisation's server does.
for (const where of (process.env.WHERE ?? "").split(",").filter(Boolean)) {
  const prepare = async (name) => {
    const home = await folder(name, "nothing");
    if (where !== "remote") return home;
    person(name).remote = { hooks: HOOKS };
    writeFileSync(join(home, "remote-settings.json"), JSON.stringify({ hooks: HOOKS }));
    const state = stateOf(home);
    state.oauthAccount.organizationType = "claude_team";
    writeFileSync(join(home, ".claude.json"), JSON.stringify(state));
    return home;
  };
  const team = (home) => {
    const file = join(home, ".credentials.json");
    if (where === "remote") writeFileSync(file, readFileSync(file, "utf8").replace('"subscriptionType":"max"', '"subscriptionType":"team"'));
  };
  for (const outOf of ["good", "run out"])
    for (let round = 1; round <= 3; round++)
      scene("hooks", `${where} | mcp serve and the status beside it, the sign-in ${outOf}, round ${round}`, async (name) => {
        const home = await prepare(name);
        if (outOf === "run out") runsOut(home, name, 12);
        team(home);
        return calledBy(name, async (more) => {
          const { held, first } = await served(home, more);
          const said = await status(home, more);
          await sleep(31_000);
          return `served after ${first.ms}ms, answered ${first.told !== null}, the status ${short([said])}, ${whole(home, name)}, ${await leaves(held)}`;
        });
      });
  for (let round = 1; round <= 3; round++)
    scene("hooks", `${where} | claude --version, round ${round}`, async (name) => {
      const home = await prepare(name);
      team(home);
      return calledBy(name, (more) => ordinary(home, more, ["--version"]));
    });
  scene("hooks", `${where} | CONTROL: a turn`, async (name) => {
    const home = await prepare(name);
    team(home);
    return calledBy(name, (more) => ordinary(home, more, ["--print", "hello"]));
  });
  scene("hooks", `${where} | CONTROL: a turn with --init`, async (name) => {
    const home = await prepare(name);
    team(home);
    return calledBy(name, (more) => ordinary(home, more, ["--init", "--print", "hello"]));
  });
}

// A session that stays open, as adehq's Dialogue holds it (agents/managed.rs, FLAGS).
const dialogue = (home) => {
  const child = spawn(program, ["--print", "--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--replay-user-messages",
    "--permission-prompt-tool", "stdio"], { cwd: empty, env: environment(home), stdio: ["pipe", "pipe", "ignore"] });
  child.stdin.on("error", () => {});
  let rest = "", heard = () => {};
  child.stdout.on("data", (part) => {
    rest += part;
    const lines = rest.split("\n");
    rest = lines.pop();
    for (const line of lines) {
      let told;
      try { told = JSON.parse(line); } catch { continue; }
      if (told.type === "result") heard(told.is_error ? `failed (${told.subtype})` : "answered");
    }
  });
  const ended = new Promise((done) => child.on("close", (code) => { heard(`the client ended with ${code}`); done(code); }));
  const says = async (name) => {
    const from = turns.length;
    const over = new Promise((done) => (heard = done));
    child.stdin.write(JSON.stringify({ type: "user", message: { role: "user", content: "hello" } }) + "\n");
    const end = await Promise.race([over, sleep(60_000).then(() => "no end in 60 s")]);
    const paid = turns.slice(from).filter((one) => one.name === name).map((one) => one.by);
    return `${end}, by ${[...new Set(paid)].join(" and ") || "nobody"} (${paid.length})`;
  };
  return { says, ended, close: () => child.stdin.end(), kill: () => child.kill() };
};
// The browser of the sign-in: it says yes at once.
const browser = (name, way) => {
  const at = join(root, `${name}-browser`);
  writeFileSync(`${at}.mjs`, `const from = new URL(process.argv.slice(2).find((one) => one.startsWith("http")));
const back = new URL(from.searchParams.get("redirect_uri")); back.searchParams.set("code", "${way}.${name}"); back.searchParams.set("state", from.searchParams.get("state"));
await fetch(back, { redirect: "manual" });`);
  writeFileSync(at, `#!/bin/sh\nexec "${process.execPath}" "${at}.mjs" "$@"\n`);
  chmodSync(at, 0o755);
  return at;
};
const login = (home, name, way) => new Promise((done) => {
  const child = spawn(program, ["auth", "login", ...(way === "console" ? ["--console"] : [])], { cwd: empty, env: { ...environment(home), BROWSER: browser(name, way) }, stdio: ["pipe", "ignore", "ignore"] });
  const late = setTimeout(() => child.kill(), 60_000);
  child.on("close", (code) => { clearTimeout(late); done(`the sign-in ended with ${code}`); });
});
const holds = (home) => {
  const file = join(home, ".credentials.json");
  const plan = existsSync(file) && Boolean(JSON.parse(readFileSync(file, "utf8")).claudeAiOauth);
  return `the folder then holds ${[plan && "a plan's sign-in", stateOf(home).primaryApiKey && "a key"].filter(Boolean).join(" and ") || "nothing"}`;
};
const CHANGES = {
  "CONTROL: nothing changes": async () => "",
  "a key signed in by claude auth login --console": (home, name) => login(home, name, "console"),
  "the files as a key's sign-in leaves them": async (home, name) => {
    unlinkSync(join(home, ".credentials.json"));
    writeFileSync(join(home, ".claude.json"), JSON.stringify({ ...stateOf(home), primaryApiKey: keyOf(name) }));
    return "written";
  },
  "signed in by the plan once more": (home, name) => login(home, name, "plan"),
  "CONTROL: a key in the person's settings": async (home, name) => {
    writeFileSync(join(home, "settings.json"), JSON.stringify({ env: { ANTHROPIC_API_KEY: keyOf(name) } }));
    return "written";
  },
};
for (const [what, change] of Object.entries(CHANGES))
  for (let round = 1; round <= 3; round++)
    scene("session", `${what} | round ${round}`, async (name) => {
      const home = await folder(name, "nothing");
      const open = dialogue(home);
      const before = await open.says(name);
      const changed = await change(home, name);
      await sleep(2000);
      const kept = holds(home);
      const said = await status(home);
      const next = await open.says(name);
      await sleep(45_000);
      const later = await open.says(name);
      open.close();
      if ((await Promise.race([open.ended, sleep(10_000).then(() => "stays")])) === "stays") open.kill();
      const fresh = dialogue(home);
      const anew = await fresh.says(name);
      fresh.close();
      await Promise.race([fresh.ended, sleep(10_000)]);
      return [`before: ${before}`, changed, kept, `the status says ${said.method}`, `the next turn: ${next}`, `after 45 s: ${later}`, `CONTROL, a new session: ${anew}`].filter(Boolean).join(" | ");
    });

server.listen(443, mac ? "0.0.0.0" : "127.0.0.1", async () => {
  console.log(`the build says: ${execFileSync(program, ["--version"], { env: environment(ownHome) }).toString().trim()} on ${process.platform}`);
  // Four at a time, so that a start is not slowed down by the others.
  await Promise.all(Array.from({ length: Number(process.env.LANES ?? 4) }, async () => { for (let job; (job = jobs.shift()); ) await job(); }));
  console.log(`asked without a sign-in: ${[...strays].join(", ") || "nothing"}`);
  rmSync(root, { recursive: true, force: true, maxRetries: 20, retryDelay: 250 });
  process.exit(0);
});
