// Who is signed in, asked of the official Claude Code against a stand-in service on loopback.
// Every sign-in here is made up. The same scenes run on Linux, macOS and Windows.
import { execFileSync, spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, lstatSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, realpathSync, rmSync, writeFileSync } from "node:fs";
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
const asked = [];
const server = createServer({ key: readFileSync(join(files, "server.key")), cert: readFileSync(join(files, "server.crt")) }, (request, response) => {
  const parts = [];
  request.on("data", (part) => parts.push(part));
  request.on("end", async () => {
    let body = Buffer.concat(parts);
    if (request.headers["content-encoding"] === "gzip") body = gunzipSync(body);
    const path = request.url.split("?")[0];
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
    const known = answers[path];
    return known ? say(200, known()) : say(404, {});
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
  if (chosen === "all" || chosen.split(",").includes(group))
    jobs.push(async () => {
      const name = `n${++count}`;
      try { console.log(`MEASURED ${group} | ${what} | ${await run(name)}`); } catch (error) { console.log(`MEASURED ${group} | ${what} | BROKEN ${error.stack}`); }
    });
};
const short = (all) => all.map((one) => `${one.ms}ms ${one.method}`).join(", ");
const renewedNow = (name) => person(name).renewals - person(name).from;

for (const before of ["nothing", "limits", "limits, stripped", "status"])
  for (const waits of [4, 12, 25])
    for (const many of [1, 3])
      scene("alone", `before: ${before}, renewal ${waits} s, ${many} at once`, async (name) => {
        const home = await folder(name, before);
        const place = runsOut(home, name, waits);
        const said = await Promise.all(Array.from({ length: many }, () => status(home)));
        await sleep(waits * 1000 + 500);
        return `${whole(home, name)}, renewals ${renewedNow(name)}, ${short(said)}, sign-in in the ${place}`;
      });

for (const before of ["limits", "limits, stripped", "nothing"])
  for (const waits of [4, 12, 25])
    for (const many of [1, 3, 8])
      scene("beside", `before: ${before}, renewal ${waits} s, ${many} at once`, async (name) => {
        const home = await folder(name, before);
        const place = runsOut(home, name, waits);
        const held = open(home, LIMITS);
        const first = await held.answered;
        const said = await Promise.all(Array.from({ length: many }, () => status(home)));
        await sleep(31_000);
        held.close();
        const end = await held.ended;
        return `${whole(home, name)}, renewals ${renewedNow(name)}, limits after ${first.ms}ms (plan ${first.told?.response?.subscription_type}), then ${short(said)}, the client ended after ${end.ms}ms, sign-in in the ${place}`;
      });

for (const before of ["nothing", "limits", "limits, stripped"])
  for (const [waits, key] of [[0, false], [4, false], [12, false], [25, false], [12, true]])
    scene("introduction", `before: ${before}, renewal ${waits} s, key ${key}`, async (name) => {
      const more = key ? { ANTHROPIC_API_KEY: "made-up-key" } : {};
      const home = await folder(name, before);
      const place = runsOut(home, name, waits);
      const held = open(home, WHO, more);
      const first = await held.answered;
      await sleep(31_000);
      held.close();
      const end = await held.ended;
      const { email, ...account } = first.told?.response?.account ?? {};
      return `${whole(home, name)}, renewals ${renewedNow(name)}, answered after ${first.ms}ms ${JSON.stringify(account)}, a turn ${person(name).seen.some((path) => path.startsWith("/v1/messages"))}, ended after ${end.ms}ms, sign-in in the ${place}`;
    });

// Which entry of the client's own state decides. Taken out alone, and put in alone.
const entries = ["firstStartTime", "firstStartVersion", "hasResetAutoModeOptInForDefaultOffer", "machineID", "migrationVersion", "passesEligibilityCache",
  "pluginUsage", "seenNotifications", "userID", "oauthAccount"];
for (const entry of entries)
  for (const way of ["without", "with only"])
    scene("entry", `${way} ${entry}, renewal 12 s`, async (name) => {
      const home = await folder(name, "limits");
      const state = stateOf(home);
      const absent = !(entry in state);
      let next = { ...FIRST, [KEPT]: state[KEPT] };
      if (way === "without") {
        next = { ...state };
        if (entry === "oauthAccount") next.oauthAccount = FIRST.oauthAccount;
        else delete next[entry];
      } else if (!absent) next[entry] = state[entry];
      writeFileSync(join(home, ".claude.json"), JSON.stringify(next));
      runsOut(home, name, 12);
      const said = await status(home);
      await sleep(12_500);
      return `${whole(home, name)}, renewals ${renewedNow(name)}, ${short([said])}${absent ? ", THE CLIENT KEEPS NO SUCH ENTRY" : ""}`;
    });
scene("entry", "what the client keeps after the limits", async (name) => JSON.stringify(stateOf(await folder(name, "limits"))).replaceAll(/"userID":"[^"]*"/g, '"userID":"…"'));
scene("entry", "what the client keeps after a status", async (name) => JSON.stringify(stateOf(await folder(name, "status"))).replaceAll(/"userID":"[^"]*"/g, '"userID":"…"'));

// The folder of an older build, and the newer one asks there for the first time.
const updated = async (name) => {
  const home = await folder(name, "status of nobody");
  const first = open(home, LIMITS, {}, older);
  await first.answered;
  await sleep(1500);
  first.close();
  await first.ended;
  const { migrationVersion, firstStartVersion, machineID } = stateOf(home);
  return [home, `kept by the older build: migrationVersion ${migrationVersion}, firstStartVersion ${firstStartVersion}, machineID ${machineID !== undefined}`];
};
for (let round = 1; round <= 5; round++) {
  scene("update", `the first status after an update, alone, renewal 12 s, round ${round}`, async (name) => {
    const [home, kept] = await updated(name);
    runsOut(home, name, 12);
    const said = await status(home);
    await sleep(12_500);
    return `${whole(home, name)}, renewals ${renewedNow(name)}, ${short([said])}; ${kept}; migrationVersion after ${stateOf(home).migrationVersion}`;
  });
  scene("update", `the first status after an update, beside, renewal 12 s, round ${round}`, async (name) => {
    const [home] = await updated(name);
    runsOut(home, name, 12);
    const held = open(home, LIMITS);
    const first = await held.answered;
    const said = await status(home);
    await sleep(31_000);
    held.close();
    await held.ended;
    return `${whole(home, name)}, renewals ${renewedNow(name)}, limits after ${first.ms}ms, then ${short([said])}`;
  });
}
for (const version of [1, 14])
  scene("update", `migrationVersion set to ${version}, alone, renewal 12 s`, async (name) => {
    const home = await folder(name, "limits");
    writeFileSync(join(home, ".claude.json"), JSON.stringify({ ...stateOf(home), migrationVersion: version }));
    runsOut(home, name, 12);
    const said = await status(home);
    await sleep(12_500);
    return `${whole(home, name)}, renewals ${renewedNow(name)}, ${short([said])}`;
  });
for (let round = 1; round <= 12; round++) {
  scene("rounds", `before: nothing, alone, renewal 12 s, 3 at once, round ${round}`, async (name) => {
    const home = await folder(name, "nothing");
    runsOut(home, name, 12);
    const said = await Promise.all([1, 2, 3].map(() => status(home)));
    await sleep(12_500);
    return `${whole(home, name)}, renewals ${renewedNow(name)}, ${short(said)}`;
  });
  scene("rounds", `before: limits, beside, renewal 12 s, 3 at once, round ${round}`, async (name) => {
    const home = await folder(name, "limits");
    runsOut(home, name, 12);
    const held = open(home, LIMITS);
    const first = await held.answered;
    const said = await Promise.all([1, 2, 3].map(() => status(home)));
    await sleep(31_000);
    held.close();
    await held.ended;
    return `${whole(home, name)}, renewals ${renewedNow(name)}, limits after ${first.ms}ms, then ${short(said)}`;
  });
}

// An update that raises the number: the folder was kept by a build that carried an older one.
const lowered = async (name, version, waits) => {
  const home = await folder(name, "limits");
  writeFileSync(join(home, ".claude.json"), JSON.stringify({ ...stateOf(home), migrationVersion: version }));
  runsOut(home, name, waits);
  return home;
};
for (const version of [1, 14])
  for (let round = 1; round <= 8; round++) {
    scene("raised", `number ${version}, alone, renewal 12 s, round ${round}`, async (name) => {
      const home = await lowered(name, version, 12);
      const said = await status(home);
      await sleep(12_500);
      return `${whole(home, name)}, renewals ${renewedNow(name)}, ${short([said])}, number after ${stateOf(home).migrationVersion}`;
    });
    for (const [many, waits] of [[1, 12], [3, 25]])
      scene("raised", `number ${version}, beside, renewal ${waits} s, ${many} at once, round ${round}`, async (name) => {
        const home = await lowered(name, version, waits);
        const held = open(home, LIMITS);
        const first = await held.answered;
        const number = stateOf(home).migrationVersion;
        const said = await Promise.all(Array.from({ length: many }, () => status(home)));
        await sleep(31_000);
        held.close();
        await held.ended;
        return `${whole(home, name)}, renewals ${renewedNow(name)}, limits after ${first.ms}ms with the number ${number}, then ${short(said)}`;
      });
  }
// The number that each published build keeps.
for (const build of (process.env.BUILDS ?? "").split(" ").filter(Boolean))
  scene("numbers", build.split("/").at(-2), async (name) => {
    const home = await folder(name, "status of nobody");
    const held = open(home, LIMITS, {}, build);
    await Promise.race([held.answered, sleep(20_000)]);
    await sleep(1500);
    held.close();
    await Promise.race([held.ended, sleep(10_000)]);
    const { migrationVersion, machineID, firstStartTime } = stateOf(home);
    return `migrationVersion ${migrationVersion}, machineID ${machineID !== undefined}, firstStartTime ${firstStartTime !== undefined}`;
  });

// The status beside a client that is only introduced, where the number was raised and where nothing is kept.
const prepared = (name, before, waits) =>
  before === "number 14" ? lowered(name, 14, waits) : folder(name, before).then((home) => (runsOut(home, name, waits), home));
for (let round = 1; round <= 4; round++) {
  scene("introduced", `red control: number 14, status alone, renewal 12 s, round ${round}`, async (name) => {
    const home = await lowered(name, 14, 12);
    const said = await status(home);
    await sleep(12_500);
    return `${whole(home, name)}, renewals ${renewedNow(name)}, ${short([said])}`;
  });
  for (const before of ["number 14", "nothing"])
    for (const waits of [12, 25])
      for (const many of [1, 3])
        scene("introduced", `before: ${before}, renewal ${waits} s, ${many} at once, round ${round}`, async (name) => {
          const home = await prepared(name, before, waits);
          const held = open(home, WHO);
          const first = await held.answered;
          const number = stateOf(home).migrationVersion;
          const said = await Promise.all(Array.from({ length: many }, () => status(home)));
          await sleep(31_000);
          held.close();
          await held.ended;
          const turn = person(name).seen.some((path) => path.startsWith("/v1/messages"));
          return `${whole(home, name)}, renewals ${renewedNow(name)}, introduced after ${first.ms}ms with the number ${number}, then ${short(said)}, a turn ${turn}`;
        });
}

// A key that a settings file brings, of the project or of the person.
const work = (name, kind) => {
  const project = join(root, `${name}-project`);
  mkdirSync(join(project, ".claude"), { recursive: true });
  const calls = join(root, `${name}-calls`);
  const helper = join(root, `${name}-helper.mjs`);
  writeFileSync(helper, `import { appendFileSync } from "node:fs"; appendFileSync(${JSON.stringify(calls)}, "x"); console.log("made-up-key");`);
  const command = `node "${helper.replaceAll("\\", "/")}"`;
  const settings = kind.startsWith("helper") ? { apiKeyHelper: command } : kind.startsWith("variable") ? { env: { ANTHROPIC_API_KEY: "made-up-key" } } : {};
  return { project, settings, called: () => (existsSync(calls) ? readFileSync(calls, "utf8").length : 0) };
};
const introduce = (home, cwd, args) => {
  const begun = performance.now();
  const child = spawn(program, [...args, "--settings", '{"disableAllHooks":true}', "--strict-mcp-config", "--tools", "", "--print",
    "--output-format", "stream-json", "--verbose", "--no-session-persistence", "--input-format", "stream-json"], { cwd, env: environment(home), stdio: ["pipe", "pipe", "ignore"] });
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
  const ended = new Promise((done) => child.on("close", done));
  child.stdin.write(JSON.stringify({ type: "control_request", request_id: "ask", request: WHO }) + "\n");
  return { answered, ended, close: () => child.stdin.end() };
};
const WAYS = {
  "as the core asks": ["--safe-mode", "--setting-sources", ""],
  "safe, all settings": ["--safe-mode", "--setting-sources", "user,project,local"],
  "all settings": ["--setting-sources", "user,project,local"],
};
for (const kind of ["none", "helper of the project", "helper of the person", "variable of the project", "variable of the person"])
  for (const waits of [0, 12]) {
    const setup = async (name) => {
      const home = await folder(name, "limits");
      const at = work(name, kind);
      writeFileSync(join(kind.endsWith("person") ? home : join(at.project, ".claude"), "settings.json"), JSON.stringify(at.settings));
      if (waits) runsOut(home, name, waits);
      return [home, at];
    };
    scene("settings", `${kind}, renewal ${waits} s, status in the project`, async (name) => {
      const [home, at] = await setup(name);
      const begun = performance.now();
      const child = spawn(program, ["auth", "status"], { cwd: at.project, env: environment(home), stdio: ["ignore", "pipe", "ignore"] });
      let said = "";
      child.stdout.on("data", (part) => (said += part));
      await new Promise((done) => child.on("close", done));
      let told = {};
      try { told = JSON.parse(said); } catch { /* No answer. */ }
      const ms = Math.round(performance.now() - begun);
      await sleep(waits * 1000 + 500);
      return `${whole(home, name)}, ${ms}ms, method ${told.authMethod}, key ${told.apiKeySource}, the helper ran ${at.called()} times`;
    });
    for (const [way, args] of Object.entries(WAYS))
      scene("settings", `${kind}, renewal ${waits} s, introduced ${way}`, async (name) => {
        const [home, at] = await setup(name);
        const held = introduce(home, at.project, args);
        const first = await Promise.race([held.answered, sleep(40_000).then(() => ({ ms: "no answer in 40000", told: null }))]);
        await sleep(2000);
        held.close();
        await held.ended;
        const { email, ...account } = first.told?.response?.account ?? {};
        const turn = person(name).seen.some((path) => path.startsWith("/v1/messages"));
        return `${whole(home, name)}, ${first.ms}ms ${JSON.stringify(account)}, the helper ran ${at.called()} times, a turn ${turn}`;
      });
  }

// A sign-in tab that is closed without a sign-in, and the status after it.
for (let round = 1; round <= 4; round++)
  scene("tab", `number 14, auth login closed after 6 s, then the status, renewal 12 s, round ${round}`, async (name) => {
    const home = await lowered(name, 14, 12);
    const child = spawn(program, ["auth", "login"], { cwd: home, env: { ...environment(home), BROWSER: "true" }, stdio: ["pipe", "ignore", "ignore"] });
    const ended = new Promise((done) => child.on("close", (code, signal) => done(`${code ?? signal}`)));
    const early = await Promise.race([ended, sleep(6000).then(() => null)]);
    if (early === null) child.kill();
    const end = await ended;
    const [number, before] = [stateOf(home).migrationVersion, renewedNow(name)];
    const said = await status(home);
    await sleep(12_500);
    return `${whole(home, name)}, login ended ${early === null ? "by us" : `itself with ${end}`}, the number then ${number}, renewals by login ${before}, in all ${renewedNow(name)}, ${short([said])}`;
  });

// Once a client was introduced in the folder and has left it, the status alone renews nothing there.
const good = async (name, before) => {
  const home = await folder(name, before === "number 14" ? "limits" : before);
  if (before === "number 14") writeFileSync(join(home, ".claude.json"), JSON.stringify({ ...stateOf(home), migrationVersion: 14 }));
  return home;
};
for (let round = 1; round <= 4; round++)
  for (const before of ["number 14", "nothing"])
    for (const [waits, many] of [[12, 1], [25, 3]])
      scene("once", `before: ${before}, introduced and gone, then the status alone, renewal ${waits} s, ${many} at once, round ${round}`, async (name) => {
        const home = await good(name, before);
        const held = open(home, WHO);
        const first = await held.answered;
        await sleep(1500);
        held.close();
        await held.ended;
        const { migrationVersion, machineID, firstStartTime } = stateOf(home);
        runsOut(home, name, waits);
        const said = await Promise.all(Array.from({ length: many }, () => status(home)));
        await sleep(waits * 1000 + 500);
        return `${whole(home, name)}, renewals ${renewedNow(name)}, introduced after ${first.ms}ms, the notes then: number ${migrationVersion}, machine ${machineID !== undefined}, first start ${firstStartTime !== undefined}; ${short(said)}`;
      });

// Older builds: do they answer the introduction, and is the sign-in whole beside it?
for (const build of (process.env.BUILDS ?? "").split(" ").filter(Boolean))
  for (const way of ["alone", "beside the introduction"])
    scene("old", `${build.split("/").at(-2)}, status ${way}, before: nothing, renewal 12 s`, async (name) => {
      const home = await folder(name, "nothing");
      runsOut(home, name, 12);
      const held = way === "alone" ? null : open(home, WHO, {}, build);
      const first = held && (await Promise.race([held.answered, sleep(40_000).then(() => ({ ms: "none in 40000", told: null }))]));
      const said = await status(home, {}, build);
      await sleep(held ? 31_000 : 12_500);
      held?.close();
      await held?.ended;
      return `${whole(home, name)}, renewals ${renewedNow(name)}, ${held ? `introduced after ${first.ms}ms, answer ${first.told?.subtype}, then ` : ""}${short([said])}`;
    });

// What it costs when nothing is to be renewed. Alone on the machine.
const spread = (all) => {
  const row = [...all].sort((one, other) => one - other);
  return `median ${row[Math.floor(row.length / 2)]} worst ${row.at(-1)}`;
};
scene("time", "20 rounds, ms", async (name) => {
  const home = await folder(name, "limits");
  const [introduced, beside, alone] = [[], [], []];
  for (let round = 0; round < 20; round++) {
    const held = open(home, WHO);
    introduced.push((await held.answered).ms);
    beside.push((await status(home)).ms);
    held.close();
    await held.ended;
    alone.push((await status(home)).ms);
  }
  return `introduced: ${spread(introduced)}; the status beside it: ${spread(beside)}; the status alone: ${spread(alone)}; ${whole(home, name)}`;
});

// Settings of an organisation on this machine. Their hooks and their key command write one word each.
const calledBy = async (name, run) => {
  const calls = join(root, `${name}-calls`);
  writeFileSync(calls, "");
  const said = await run({ STAND_CALLS: calls.replaceAll("\\", "/") });
  const words = readFileSync(calls, "utf8").split(/\s+/).filter(Boolean);
  return `${said}; called: ${words.length ? words.sort().join(" ") : "nothing"}`;
};
for (const [what, ask] of [["introduced", WHO], ["asked for the limits", LIMITS]])
  scene("managed", `${what}`, async (name) => {
    const home = await folder(name, "nothing");
    return calledBy(name, async (more) => {
      const held = open(home, ask, more);
      const first = await Promise.race([held.answered, sleep(40_000).then(() => ({ ms: "none in 40000", told: null }))]);
      await sleep(5000);
      held.close();
      await held.ended;
      const { email, ...account } = first.told?.response?.account ?? {};
      return `${first.ms}ms ${JSON.stringify(account)}`;
    });
  });
scene("managed", "the status", async (name) => {
  const home = await folder(name, "nothing");
  return calledBy(name, async (more) => short([await status(home, more)]));
});
scene("managed", "control: a turn, which the stand refuses", async (name) => {
  const home = await folder(name, "nothing");
  return calledBy(name, (more) => new Promise((done) => {
    const child = spawn(program, ["--setting-sources", "", "--strict-mcp-config", "--tools", "", "--print", "hello"], { cwd: empty, env: environment(home, more), stdio: "ignore" });
    const late = setTimeout(() => child.kill(), 60_000);
    child.on("close", (code) => { clearTimeout(late); done(`ended with ${code}`); });
  }));
});

// Windows without the bash that a session needs.
if (process.platform === "win32")
  scene("nobash", "introduced, then the status", async (name) => {
    const home = await folder(name, "nothing");
    const more = { CLAUDE_CODE_GIT_BASH_PATH: "C:\\nothing\\bash.exe" };
    const held = open(home, WHO, more);
    const first = await Promise.race([held.answered, sleep(40_000).then(() => ({ ms: "none in 40000", told: null }))]);
    const said = await status(home, more);
    held.close();
    const end = await held.ended;
    return `introduced after ${first.ms}ms, an answer ${first.told !== null}, ended with ${end.code}; ${short([said])}`;
  });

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
  if (!end) held.kill();
  return end ? `left ${end.code}` : "does not leave when its input is closed";
};
for (let round = 1; round <= 4; round++)
  for (const before of ["number 14", "nothing"])
    for (const [waits, many] of [[12, 1], [25, 3]])
      scene("serve", `before: ${before}, renewal ${waits} s, ${many} at once, round ${round}`, async (name) => {
        const home = await prepared(name, before, waits);
        const { held, first } = await served(home);
        const { migrationVersion } = stateOf(home);
        const said = await Promise.all(Array.from({ length: many }, () => status(home)));
        await sleep(31_000);
        const end = await leaves(held);
        return `${whole(home, name)}, renewals ${renewedNow(name)}, served after ${first.ms}ms with the number ${migrationVersion}, answered ${first.told !== null}, then ${short(said)}, ${end}`;
      });
scene("managed", "served", async (name) => {
  const home = await folder(name, "nothing");
  return calledBy(name, async (more) => {
    const { held, first } = await served(home, more);
    await sleep(5000);
    return `${first.ms}ms ${first.told}, ${await leaves(held)}`;
  });
});

// Hooks and MCP servers that the person has set in the folder, or the project in its own. Each writes one word when it runs.
const wired = async (name, whose) => {
  const home = await folder(name, "nothing");
  const project = join(root, `${name}-project`);
  mkdirSync(join(project, ".claude"), { recursive: true });
  const calls = join(root, `${name}-calls`);
  writeFileSync(calls, "");
  const tool = join(root, `${name}-tool.mjs`);
  writeFileSync(tool, `import { appendFileSync } from "node:fs"; appendFileSync(${JSON.stringify(calls)}, process.argv[2] + "\\n");
if (process.argv[2] === "server") { let rest = ""; process.stdin.on("data", (part) => { rest += part; const lines = rest.split("\\n"); rest = lines.pop();
  for (const line of lines) { const { id, method } = JSON.parse(line); if (id === undefined) continue;
    const result = method === "initialize" ? { protocolVersion: "2025-06-18", capabilities: { tools: {} }, serverInfo: { name: "made-up", version: "1" } } : { tools: [] };
    process.stdout.write(JSON.stringify({ jsonrpc: "2.0", id, result }) + "\\n"); } }); process.stdin.on("end", () => process.exit(0)); }`);
  const node = process.execPath.replaceAll("\\", "/");
  const run = (word) => `"${node}" "${tool.replaceAll("\\", "/")}" ${word}`;
  const hooks = Object.fromEntries(["Setup", "SessionStart", "SessionEnd"].map((event) => [event, [{ hooks: [{ type: "command", command: run(event) }] }]]));
  const commands = { apiKeyHelper: run("key"), otelHeadersHelper: run("headers"), statusLine: { type: "command", command: run("line") } };
  const mcpServers = { made_up: { type: "stdio", command: process.execPath, args: [tool, "server"], env: {} } };
  if (whose === "the person's") {
    writeFileSync(join(home, "settings.json"), JSON.stringify({ hooks, ...commands }));
    writeFileSync(join(home, ".claude.json"), JSON.stringify({ ...stateOf(home), mcpServers }));
  } else {
    writeFileSync(join(project, ".claude", "settings.json"), JSON.stringify({ hooks, ...commands, enableAllProjectMcpServers: true }));
    writeFileSync(join(project, ".mcp.json"), JSON.stringify({ mcpServers }));
  }
  return { home, project, called: () => readFileSync(calls, "utf8").split(/\s+/).filter(Boolean).sort().join(" ") || "nothing" };
};
const until = async (held, first) => {
  await sleep(6000);
  held.close();
  const end = await Promise.race([held.ended, sleep(10_000).then(() => null)]);
  if (!end) held.kill?.();
  return `answered ${first.told !== null}, ${end ? "left" : "does not leave when its input is closed"}`;
};
const starts = (home, cwd, args, line) => {
  const child = spawn(program, args, { cwd, env: environment(home), stdio: ["pipe", "pipe", "ignore"] });
  child.stdin.on("error", () => {});
  const answered = new Promise((done) => {
    child.stdout.once("data", () => done({ told: true }));
    child.on("close", () => done({ told: null }));
  });
  const ended = new Promise((done) => child.on("close", (code) => done({ code })));
  if (line) child.stdin.write(JSON.stringify(line) + "\n");
  else child.stdin.end();
  return { answered, ended, close: () => child.stdin.end(), kill: () => child.kill() };
};
const SAFE = ["--safe-mode", "--setting-sources", "", "--settings", '{"disableAllHooks":true}', "--strict-mcp-config", "--tools", "", "--print",
  "--output-format", "stream-json", "--verbose", "--no-session-persistence", "--input-format", "stream-json"];
const HELLO = { jsonrpc: "2.0", id: 1, method: "initialize", params: { protocolVersion: "2025-06-18", capabilities: {}, clientInfo: { name: "stand", version: "1" } } };
for (const whose of ["the person's", "the project's"])
  for (const place of ["an empty folder", "the project"]) {
    scene("opens", `served, ${whose}, in ${place}`, async (name) => {
      const at = await wired(name, whose);
      const held = starts(at.home, place === "the project" ? at.project : empty, ["mcp", "serve"], HELLO);
      const first = await Promise.race([held.answered, sleep(40_000).then(() => ({ told: null }))]);
      return `${await until(held, first)}; called: ${at.called()}`;
    });
    scene("opens", `introduced, ${whose}, in ${place}`, async (name) => {
      const at = await wired(name, whose);
      const held = starts(at.home, place === "the project" ? at.project : empty, SAFE, { type: "control_request", request_id: "ask", request: WHO });
      const first = await Promise.race([held.answered, sleep(40_000).then(() => ({ told: null }))]);
      return `${await until(held, first)}; called: ${at.called()}`;
    });
    if (whose === "the person's" || place === "the project")
      scene("opens", `control: a turn, ${whose}, in ${place}`, async (name) => {
        const at = await wired(name, whose);
        const held = starts(at.home, place === "the project" ? at.project : empty, ["--print", "hello"], null);
        const end = await Promise.race([held.ended, sleep(60_000).then(() => null)]);
        if (!end) held.kill();
        return `ended ${end !== null}; called: ${at.called()}`;
      });
  }

// Older builds: do they know the command, and is the sign-in whole beside it?
for (const build of (process.env.BUILDS ?? "").split(" ").filter(Boolean))
  scene("aged", `${build.split("/").at(-2)}, status beside the served client, before: nothing, renewal 12 s`, async (name) => {
    const home = await folder(name, "nothing");
    runsOut(home, name, 12);
    const { held, first } = await served(home, {}, build);
    const said = await status(home, {}, build);
    await sleep(31_000);
    const end = await leaves(held);
    return `${whole(home, name)}, renewals ${renewedNow(name)}, served after ${first.ms}ms, answered ${first.told !== null}, then ${short([said])}, ${end}`;
  });
// The control of the hold: its input is closed right after its answer.
for (const waits of [4, 12])
  scene("aged", `control: the served client let go at once, renewal ${waits} s`, async (name) => {
    const home = await prepared(name, "nothing", waits);
    const { held, first } = await served(home);
    held.close();
    const end = await held.ended;
    await sleep(waits * 1000 + 1000);
    return `${whole(home, name)}, renewals ${renewedNow(name)}, served after ${first.ms}ms, ended after ${end.ms}ms with ${end.code}`;
  });
// All that it asks the service in a minute, with a good sign-in and with one that has run out.
for (const ranOut of [false, true])
  scene("aged", `what the service is asked in 60 s, the sign-in ${ranOut ? "has run out" : "is good"}`, async (name) => {
    const home = ranOut ? await prepared(name, "nothing", 1) : await folder(name, "nothing");
    const from = person(name).seen.length;
    const { held } = await served(home);
    await sleep(60_000);
    const asked = person(name).seen.slice(from);
    return `${whole(home, name)}, ${asked.length ? asked.join(" ") : "nothing"}, ${await leaves(held)}; without a sign-in: ${[...strays].join(", ") || "nothing"}`;
  });
scene("pace", "20 rounds, ms", async (name) => {
  const home = await folder(name, "limits");
  const [first, beside, left] = [[], [], []];
  for (let round = 0; round < 20; round++) {
    const one = await served(home);
    first.push(one.first.ms);
    beside.push((await status(home)).ms);
    const from = performance.now();
    one.held.close();
    await one.held.ended;
    left.push(Math.round(performance.now() - from));
  }
  return `served: ${spread(first)}; the status beside it: ${spread(beside)}; its end after its input was closed: ${spread(left)}; ${whole(home, name)}`;
});

// The environment of the core: a person's, without what tells the client that it runs in a check.
const bare = (more = {}) => {
  const away = {};
  for (const name of Object.keys(process.env)) if (/^(CI|GITHUB_|RUNNER_|ACTIONS_|BUILDS$|LANES$|CLAUDE$|OLDER$)/.test(name)) away[name] = undefined;
  return { ...away, CI: undefined, ...more };
};
// Every host that the client wants, whether the stand knows it or not. Nothing leaves this machine.
const KNOWN = new Set(["api.anthropic.com", "platform.claude.com"]);
const wanted = [];
const proxy = createProxy((request, response) => {
  wanted.push({ at: Date.now(), host: `plain ${request.url.split("?")[0]}` });
  response.writeHead(403).end();
});
proxy.on("connect", (request, socket, head) => {
  const host = request.url;
  wanted.push({ at: Date.now(), host });
  socket.on("error", () => {});
  if (!KNOWN.has(host.split(":")[0])) return socket.end("HTTP/1.1 403 Forbidden\r\n\r\n");
  const on = connect(443, "127.0.0.1", () => {
    socket.write("HTTP/1.1 200 Connection established\r\n\r\n");
    on.write(head);
    on.pipe(socket);
    socket.pipe(on);
  });
  on.on("error", () => socket.destroy());
});
await new Promise((done) => proxy.listen(18_443, "127.0.0.1", done));
const through = { HTTPS_PROXY: "http://127.0.0.1:18443", HTTP_PROXY: "http://127.0.0.1:18443", https_proxy: "http://127.0.0.1:18443", http_proxy: "http://127.0.0.1:18443", NO_PROXY: undefined, no_proxy: undefined };

// The files of Claude Code: the account's folder, the folder of work, the person's own places.
const files_of = (home, cwd) => {
  const all = new Map();
  const walk = (label, top) => {
    const step = (path) => {
      let at;
      try { at = lstatSync(path); } catch { return; }
      if (at.isDirectory()) { all.set(`${label}/${relative(top, path)}/`, "folder"); for (const one of readdirSync(path)) step(join(path, one)); }
      else all.set(`${label}/${relative(top, path)}`, at.isFile() ? createHash("sha256").update(readFileSync(path)).digest("hex") : "other");
    };
    step(top);
  };
  walk("ACCOUNT", home);
  walk("WORK", cwd);
  const own = homedir();
  for (const place of [own, join(own, ".config"), join(own, ".cache"), join(own, ".local", "share"), join(own, ".local", "state"), join(own, "Library", "Caches"),
    join(own, "Library", "Application Support"), join(own, "AppData", "Local"), join(own, "AppData", "Roaming"), tmpdir(), "/tmp"]) {
    let names = [];
    try { names = readdirSync(place); } catch { continue; }
    for (const one of names) if (/claude|anthropic/i.test(one)) walk(join(place, one).replace(own, "HOME"), join(place, one));
  }
  return all;
};
const paths = (value, from = "") => (value && typeof value === "object" && !Array.isArray(value))
  ? Object.entries(value).flatMap(([key, one]) => paths(one, `${from}.${key}`)) : [[from, JSON.stringify(value)]];
const written = (before, after, notes, home) => {
  const all = [];
  for (const [path, hash] of after) if (before.get(path) !== hash) all.push(`${before.has(path) ? "changed" : "new"} ${path}`);
  for (const path of before.keys()) if (!after.has(path)) all.push(`gone ${path}`);
  const old = new Map(paths(notes));
  const keys = paths(stateOf(home)).filter(([key, value]) => old.get(key) !== value).map(([key]) => key.replaceAll(root, "ROOT"));
  return `${all.join(", ") || "no file"}; in the notes: ${keys.join(" ") || "nothing"}`;
};
// What the client and its children hold open for others.
const doors = (pid) => {
  const run = (command, args) => { try { return execFileSync(command, args, { stdio: ["ignore", "pipe", "ignore"] }).toString(); } catch (error) { return error.stdout?.toString() ?? ""; } };
  if (process.platform === "win32") {
    const script = `$all=Get-CimInstance Win32_Process; $ids=@(${pid}); do { $n=$ids.Count; $ids=@($ids + ($all | ? { $ids -contains $_.ParentProcessId } | % ProcessId) | Select -Unique) } while ($ids.Count -gt $n); "processes " + $ids.Count; Get-NetTCPConnection -State Listen -ErrorAction SilentlyContinue | ? { $ids -contains $_.OwningProcess } | % { "listens tcp " + $_.LocalAddress + ":" + $_.LocalPort }; Get-NetUDPEndpoint -ErrorAction SilentlyContinue | ? { $ids -contains $_.OwningProcess } | % { "udp " + $_.LocalAddress + ":" + $_.LocalPort }; [System.IO.Directory]::GetFiles("\\\\.\\pipe\\") | ? { $_ -match "claude|anthropic|mcp" } | % { "pipe " + $_ }`;
    return run("powershell", ["-NoProfile", "-Command", script]).trim().split(/\r?\n/).join(", ");
  }
  const tree = [pid];
  for (const at of tree) tree.push(...run("pgrep", ["-P", String(at)]).split(/\s+/).filter(Boolean).map(Number));
  const list = run(mac ? "lsof" : "sudo", [...(mac ? [] : ["lsof"]), "-nP", "-a", "-p", tree.join(","), "-i"]).split("\n").filter((line) => /LISTEN|UDP/.test(line));
  const unix = mac ? run("lsof", ["-nP", "-a", "-p", tree.join(","), "-U"]).split("\n").filter((line) => /\//.test(line.split(/\s+/).at(-1) ?? ""))
    : run("sudo", ["ss", "-xlpn"]).split("\n").filter((line) => tree.some((at) => line.includes(`pid=${at},`)));
  return [`processes ${tree.length}`, ...list.map((line) => `net ${line.replace(/\s+/g, " ")}`), ...unix.map((line) => `socket ${line.replace(/\s+/g, " ")}`)].join(", ");
};
const spoken = (from, begun) => {
  const count = new Map();
  for (const { at, what } of from) { const row = count.get(what) ?? []; row.push(((at - begun) / 1000).toFixed(1)); count.set(what, row); }
  return [...count].map(([what, times]) => `${what} x${times.length} at ${times.slice(0, 8).join("/")} s`).join("; ") || "nothing";
};
const DRESS = { "as the core": {}, "without other traffic": { CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1" }, "in CI": { CI: "1" } };
for (const [way, switches] of Object.entries(DRESS))
  for (const ranOut of [false, true])
    scene("speaks", `${way}, the sign-in ${ranOut ? "has run out, renewal 12 s" : "is good"}, 45 s`, async (name) => {
      const home = ranOut ? await prepared(name, "nothing", 12) : await folder(name, "nothing");
      const [notes, before, begun, heard, seen] = [stateOf(home), files_of(home, empty), Date.now(), asked.length, wanted.length];
      const { held, first } = await served(home, bare({ ...through, ...switches }));
      await sleep(5000);
      const open_ = doors(held.pid);
      const said = await status(home, bare({ ...through, ...switches }));
      await sleep(40_000);
      const later = doors(held.pid);
      const end = await leaves(held);
      const at = wanted.slice(seen).map((one) => ({ at: one.at, what: one.host }));
      return `${whole(home, name)}, answered ${first.told !== null}, status ${short([said])}, ${end}\n  WANTED HOSTS ${spoken(at, begun)}\n  ASKED ${spoken(asked.slice(heard), begun)}\n  OPEN after 5 s: ${open_}; after 45 s: ${later}\n  WRITTEN ${written(before, files_of(home, empty), notes, home)}`;
    });
// The same without the proxy, since a client could go past it: every address, by the system itself.
if (process.platform === "linux")
  scene("speaks", "traced, the sign-in is good, 45 s", async (name) => {
    const home = await folder(name, "nothing");
    const log = join(root, `${name}-trace`);
    const begun = Date.now();
    const held = serve(home, bare(), "strace", ["-f", "-qq", "-ttt", "-s", "300", "-e", "trace=connect,bind,listen,sendto,sendmmsg,sendmsg", "-o", log, program]);
    await held.answered;
    await sleep(45_000);
    held.close();
    await Promise.race([held.ended, sleep(10_000)]);
    const lines = readFileSync(log, "utf8").split("\n");
    const to = (test, take) => { const count = new Map(); for (const line of lines) if (test.test(line)) { const what = take(line); if (what) count.set(what, (count.get(what) ?? 0) + 1); } return [...count].map(([what, n]) => `${what} x${n}`).join("; ") || "nothing"; };
    const names = to(/send(to|msg|mmsg)\(/, (line) => { const found = /\\1\\0\\0\\1\\0\\0\\0\\0\\0[\\0-9]*(.*?)\\0\\0/.exec(line); return found ? `dns ${found[1].slice(0, 120)}` : null; });
    return `\n  CONNECT ${to(/ connect\(/, (line) => /sa_family=(\w+), (.*?)\}/.exec(line)?.slice(1).join(" "))}\n  BIND ${to(/ bind\(/, (line) => /sa_family=(\w+), (.*?)\}/.exec(line)?.slice(1).join(" "))}\n  LISTEN ${to(/ listen\(/, (line) => line.slice(line.indexOf("listen")))}\n  NAMES ${names}\n  ASKED ${spoken(asked.filter((one) => one.at >= begun), begun)}`;
  });
// The control: what a status alone and a turn write and open.
scene("speaks", "control: the status alone", async (name) => {
  const home = await folder(name, "nothing");
  const [notes, before, begun, heard, seen] = [stateOf(home), files_of(home, empty), Date.now(), asked.length, wanted.length];
  const said = await status(home, bare(through));
  await sleep(1000);
  return `${short([said])}\n  WANTED HOSTS ${spoken(wanted.slice(seen).map((one) => ({ at: one.at, what: one.host })), begun)}\n  ASKED ${spoken(asked.slice(heard), begun)}\n  WRITTEN ${written(before, files_of(home, empty), notes, home)}`;
});

// What stands there while it runs, with the words of every small file that is new.
const during = (home, before) => {
  const all = [];
  for (const [path, hash] of files_of(home, empty)) {
    if (before.get(path) === hash) continue;
    let text = "";
    if (path.startsWith("ACCOUNT/") && !/credentials|\.claude\.json/.test(path) && hash !== "folder")
      try { text = ` = ${readFileSync(join(home, path.slice(8)), "utf8").slice(0, 500).replaceAll("\n", " ").replaceAll(root, "ROOT")}`; } catch { /* It is gone. */ }
    all.push(path + text);
  }
  return all.join(", ") || "nothing";
};
scene("stands", "the served client while it runs", async (name) => {
  const home = await folder(name, "nothing");
  const before = files_of(home, empty);
  const { held, first } = await served(home, bare());
  const lines = [];
  for (const after of [1, 5, 20]) {
    await sleep(after * 1000);
    lines.push(`\n  AFTER ${after} s more: ${during(home, before)}`);
  }
  lines.push(`\n  OPEN ${doors(held.pid)}`);
  const end = await leaves(held);
  return `answered ${first.told !== null}, ${end}${lines.join("")}\n  LEFT ${during(home, before)}`;
});
// The two controls: a session that waits for a word stands in that folder, and the look at the doors finds this stand's own.
scene("stands", "control: a client that waits for a prompt", async (name) => {
  const home = await folder(name, "nothing");
  const before = files_of(home, empty);
  const held = open(home, WHO, bare());
  await held.answered;
  await sleep(3000);
  const stood = during(home, before);
  held.close();
  await held.ended;
  return `\n  AFTER 3 s: ${stood}\n  LEFT ${during(home, before)}`;
});
scene("stands", "control: the doors of the stand itself", async () => `\n  OPEN ${doors(process.pid)}`);

// Ways to start it: as it is, and in bare mode, which binds no inbox by the client's own documents.
const FORMS = { plain: {}, "bare by its flag": { STAND_ARGS: "--bare" }, "bare by the variable": { CLAUDE_CODE_SIMPLE: "1" } };
const pipes = () => { if (process.platform !== "win32") return new Set(); try { return new Set(readdirSync("\\\\.\\pipe\\")); } catch { return new Set(); } };
for (const [form, dress] of Object.entries(FORMS)) {
  for (let round = 1; round <= 2; round++)
    for (const before of ["number 14", "nothing"])
      for (const [waits, many] of [[12, 1], [25, 3]])
        scene("forms", `${form}, before: ${before}, renewal ${waits} s, ${many} at once, round ${round}`, async (name) => {
          const home = await prepared(name, before, waits);
          const { held, first } = await served(home, dress);
          const { migrationVersion } = stateOf(home);
          const said = await Promise.all(Array.from({ length: many }, () => status(home)));
          await sleep(31_000);
          const end = await leaves(held);
          return `${whole(home, name)}, renewals ${renewedNow(name)}, served after ${first.ms}ms with the number ${migrationVersion}, answered ${first.told !== null}, then ${short(said)}, ${end}`;
        });
  scene("holds", `${form}, the sign-in has run out, renewal 12 s`, async (name) => {
    const home = await prepared(name, "nothing", 12);
    const [notes, before, known, begun, heard, seen] = [stateOf(home), files_of(home, empty), pipes(), Date.now(), asked.length, wanted.length];
    const { held, first } = await served(home, bare({ ...through, ...dress }));
    await sleep(3000);
    const stood = during(home, before);
    const open_ = doors(held.pid);
    const fresh = [...pipes()].filter((pipe) => !known.has(pipe));
    await sleep(20_000);
    const end = await leaves(held);
    return `${whole(home, name)}, renewals ${renewedNow(name)}, answered ${first.told !== null}, ${end}\n  WHILE IT RUNS ${stood}\n  OPEN ${open_}; new pipes: ${fresh.join(" ") || "none"}\n  WANTED HOSTS ${spoken(wanted.slice(seen).map((one) => ({ at: one.at, what: one.host })), begun)}\n  ASKED ${spoken(asked.slice(heard), begun)}\n  WRITTEN ${written(before, files_of(home, empty), notes, home)}`;
  });
  for (const whose of ["the person's", "the project's"])
    scene("holds", `${form}, commands of ${whose.replace("'s", "")}, standing in the project`, async (name) => {
      const at = await wired(name, whose);
      const { STAND_ARGS = "", ...more } = dress;
      for (const [key, value] of Object.entries(more)) process.env[key] = value;
      const held = starts(at.home, at.project, [...STAND_ARGS.split(" ").filter(Boolean), "mcp", "serve"], HELLO);
      for (const key of Object.keys(more)) delete process.env[key];
      const first = await Promise.race([held.answered, sleep(40_000).then(() => ({ told: null }))]);
      return `${await until(held, first)}; called: ${at.called()}`;
    });
  scene("managed", `served, ${form}`, async (name) => {
    const home = await folder(name, "nothing");
    return calledBy(name, async (more) => {
      const { held, first } = await served(home, { ...more, ...dress });
      await sleep(5000);
      return `answered ${first.told !== null}, ${await leaves(held)}`;
    });
  });
  for (const build of (process.env.BUILDS ?? "").split(" ").filter(Boolean))
    if (form !== "plain")
      scene("forms", `${form}, ${build.split("/").at(-2)}, before: nothing, renewal 12 s`, async (name) => {
        const home = await folder(name, "nothing");
        runsOut(home, name, 12);
        const { held, first } = await served(home, dress, build);
        const said = await status(home, {}, build);
        await sleep(31_000);
        const end = await leaves(held);
        return `${whole(home, name)}, renewals ${renewedNow(name)}, served after ${first.ms}ms, answered ${first.told !== null}, then ${short([said])}, ${end}`;
      });
}

// Does bare mode renew at all, and is the next plain client signed in? Then the same with each build, and whether the flag was taken.
const sock = (pid) => /cc-socks|cc-daemon/.test(doors(pid));
const plainAfter = async (home, name) => {
  const from = person(name).renewals;
  const { held, first } = await served(home);
  await sleep(3000);
  const said = await status(home);
  await leaves(held);
  return `then a plain client: ${person(name).renewals - from} renewals, answered ${first.told !== null}, status ${short([said])}, ${whole(home, name)}`;
};
const saved = (home) => createHash("sha256").update(JSON.stringify(signIn(home).value)).digest("hex").slice(0, 8);
for (const [form, dress] of Object.entries(FORMS))
  scene("renews", `${form}, renewal 1 s`, async (name) => {
    const home = await prepared(name, "nothing", 1);
    const before = saved(home);
    const { held, first } = await served(home, dress);
    await sleep(4000);
    const beside = await status(home);
    await sleep(4000);
    await leaves(held);
    return `answered ${first.told !== null}, renewals ${renewedNow(name)}, the saved sign-in ${saved(home) === before ? "is the same" : "is a new one"}, the status beside it ${short([beside])}, ${whole(home, name)}; ${await plainAfter(home, name)}`;
  });
for (const build of [...(process.env.BUILDS ?? "").split(" ").filter(Boolean), ...(process.env.BUILDS ? [] : [program])])
  for (const [form, dress] of Object.entries(FORMS))
    scene("taken", `${build.split(/[\\/]/).at(-2)}, ${form}`, async (name) => {
      const at = await wired(name, "the person's");
      runsOut(at.home, name, 1);
      const { held, first } = await served(at.home, dress, build);
      await sleep(3000);
      const listens = sock(held.pid);
      const end = await leaves(held);
      return `answered ${first.told !== null}, inbox ${listens}, renewals ${renewedNow(name)}, number ${stateOf(at.home).migrationVersion}, commands of the person: ${at.called()}, ${end}`;
    });

// Bare mode by its flag against the slow service, with the red control beside it, and the same with the client let go at once.
const BARE = FORMS["bare by its flag"];
const every = async (home, many) => Promise.all(Array.from({ length: many }, () => status(home)));
for (let round = 1; round <= 5; round++) {
  for (const waits of [12, 25])
    scene("slow", `RED CONTROL: number 14, the status alone, renewal ${waits} s, round ${round}`, async (name) => {
      const home = await prepared(name, "number 14", waits);
      const said = await every(home, 1);
      await sleep((waits + 1) * 1000);
      return `${whole(home, name)}, renewals ${renewedNow(name)}, ${short(said)}`;
    });
  for (const before of ["number 14", "nothing"])
    for (const [waits, many] of [[12, 1], [12, 3], [25, 1], [25, 3]]) {
      scene("slow", `held, before: ${before}, renewal ${waits} s, ${many} at once, round ${round}`, async (name) => {
        const home = await prepared(name, before, waits);
        const { held, first } = await served(home, BARE);
        const said = await every(home, many);
        await sleep(31_000);
        const end = await leaves(held);
        return `${whole(home, name)}, renewals ${renewedNow(name)}, answered ${first.told !== null}, number ${stateOf(home).migrationVersion}, ${short(said)}, ${end}; ${await plainAfter(home, name)}`;
      });
      scene("slow", `let go at once, before: ${before}, renewal ${waits} s, ${many} at once, round ${round}`, async (name) => {
        const home = await prepared(name, before, waits);
        const { held, first } = await served(home, BARE);
        const end = await leaves(held);
        const said = await every(home, many);
        await sleep((waits + 1) * 1000);
        return `${whole(home, name)}, renewals ${renewedNow(name)}, answered ${first.told !== null}, number ${stateOf(home).migrationVersion}, ${short(said)}, ${end}; ${await plainAfter(home, name)}`;
      });
    }
}
for (let round = 1; round <= 20; round++)
  scene("price", `round ${round}`, async (name) => {
    const home = await folder(name, "nothing");
    const { held, first } = await served(home, BARE);
    const said = await every(home, 1);
    const from = performance.now();
    const end = await leaves(held);
    return `bare ${first.ms}ms, status ${short(said)}, ${end} after ${Math.round(performance.now() - from)}ms`;
  });
// A sign-in that is no longer good, and none: what the status beside a bare client says, against the status alone.
for (const [what, spoil] of [
  ["a sign-in taken away", (home) => rmSync(join(home, ".credentials.json"), { force: true })],
]) for (const beside of [true, false])
  scene("price", `${what}, ${beside ? "beside the bare client" : "alone"}`, async (name) => {
    const home = await folder(name, "nothing");
    spoil(home);
    const held = beside ? (await served(home, BARE)).held : null;
    const said = await every(home, 1);
    return `${short(said)}${held ? `, ${await leaves(held)}` : ""}`;
  });

// Which builds keep the sign-in whole, over many rounds: a loss goes by chance.
const known = (process.env.BUILDS ?? "").split(" ").filter(Boolean);
const some = known.filter((build) => /2\.1\.(310|318|330)$/.test(build.split("/").at(-2)) || build === known.at(-1));
for (let round = 1; round <= 8; round++)
  for (const [form, dress, builds] of [["bare", BARE, known], ["plain", {}, round <= 6 ? some : []]])
    for (const build of builds)
      scene("builds", `${build.split("/").at(-2)}, ${form}, renewal 12 s, round ${round}`, async (name) => {
        const home = await folder(name, "nothing");
        runsOut(home, name, 12);
        const { held, first } = await served(home, dress, build);
        const said = await status(home, {}, build);
        await sleep(20_000);
        const end = await leaves(held);
        return `${whole(home, name)}, renewals ${renewedNow(name)}, answered ${first.told !== null}, number ${stateOf(home).migrationVersion}, ${short([said])}, ${end}`;
      });

const DOORS = { held: 18_444, status: 18_445 };
for (const [who, port] of Object.entries(DOORS)) {
  const door = createProxy((request, response) => response.writeHead(403).end());
  door.on("connect", (request, socket, head) => {
    socket.on("error", () => {});
    if (!KNOWN.has(request.url.split(":")[0])) return socket.end("HTTP/1.1 403 Forbidden\r\n\r\n");
    const on = connect(443, "127.0.0.1", () => {
      sentBy.set(on.localPort, who);
      socket.write("HTTP/1.1 200 Connection established\r\n\r\n");
      on.write(head);
      on.pipe(socket);
      socket.pipe(on);
    });
    on.on("error", () => socket.destroy());
  });
  await new Promise((done) => door.listen(port, "127.0.0.1", done));
}
const by = (who) => Object.fromEntries(Object.keys(through).map((key) => [key, through[key]?.replace("18443", String(DOORS[who]))]));
const numberOf = (home) => { try { return stateOf(home).migrationVersion ?? "none"; } catch { return "none"; } };
const stored = async (home, begun) => {
  while (numberOf(home) === "none") {
    if (Date.now() - begun > 5_000) return "never";
    await sleep(2);
  }
  return `${Date.now() - begun}ms`;
};
const nameOf = (build) => build.split(/[\\/]/).at(-2);
const every_ = (process.env.BUILDS ?? "").split(" ").filter(Boolean);
const judged = every_.length ? every_.map((build) => [nameOf(build), build]) : [["2.1.345", older], ["2.1.358", program]];
const SCENES = {
  "1 red control: the status alone": {},
  "2 plain, the status beside it": { form: {} },
  "3 bare, the status at once": { form: BARE },
  "4 bare, the status once the number is stored": { form: BARE, waits: true },
  "5 bare, gone before the status, the number is stored": { form: BARE, waits: true, gone: true },
};
for (let round = 1; round <= 8; round++)
  for (const [called, build] of judged)
    for (const [what, { form, waits, gone }] of Object.entries(SCENES))
      scene("judged", `${called} | ${what} | round ${round}`, async (name) => {
        const home = await folder(name, "nothing");
        runsOut(home, name, 12);
        const begun = Date.now();
        const client = form ? await served(home, { ...by("held"), ...form }, build) : null;
        const after = client ? `answered ${client.first.told !== null} after ${Date.now() - begun}ms, the number then ${numberOf(home)}, ` : "";
        const number = waits ? `stored after ${await stored(home, begun)}, ` : "";
        if (gone) await leaves(client.held);
        const at = Date.now();
        const read = numberOf(home);
        const said = await status(home, by("status"), build);
        await sleep(14_000);
        const end = client && !gone ? `, ${await leaves(client.held)}` : "";
        const renewed = (person(name).told ?? []).map((one) => `${one.by} at ${one.at - at}ms`).join(" and ") || "nobody";
        return `${whole(home, name)} | renewed: ${renewed} | the status lived ${said.ms}ms, said ${said.method}, the number at its start ${read} | ${after}${number}at the end ${numberOf(home)}${end}`;
      });

// What the core can see of a held client before it starts the status: its answer, its lock, a quiet time, the time of its profile.
const lockOf = (home) => existsSync(join(home, ".oauth_refresh.lock"));
const profileOf = (home) => { try { return stateOf(home).oauthAccount?.profileFetchedAt ?? null; } catch { return null; } };
const watch = (home, begun) => {
  const seen = { lock: null, gone: null, profile: null };
  const first = profileOf(home);
  let over = false;
  const loop = (async () => {
    while (!over) {
      const [lock, profile, at] = [lockOf(home), profileOf(home), Date.now() - begun];
      if (lock && seen.lock === null) seen.lock = at;
      if (!lock && seen.lock !== null && seen.gone === null) seen.gone = at;
      if (profile !== first && seen.profile === null) seen.profile = at;
      await sleep(4);
    }
  })();
  return { seen, stop: () => { over = true; return loop; } };
};
const comes = async (test, bound) => {
  const from = Date.now();
  while (!test()) { if (Date.now() - from > bound) return false; await sleep(4); }
  return true;
};
const QUIET = 2_000;
const SIGNS = {
  "the answer alone": async () => "answer",
  "the lock is there": async (seen) => (await comes(() => seen.lock !== null, 10_000)) ? "lock" : "NO SIGN",
  "the lock is gone again": async (seen) => (await comes(() => seen.gone !== null, 25_000)) ? "gone" : "NO SIGN",
  "the lock is gone, or no lock in a quiet time": async (seen) => (await comes(() => seen.lock !== null, QUIET)) ? ((await comes(() => seen.gone !== null, 25_000)) ? "gone" : "NO SIGN") : "quiet",
  "the time of the profile is new": async (seen) => (await comes(() => seen.profile !== null, 25_000)) ? "profile" : "NO SIGN",
};
const freezes = process.platform !== "win32";
const burst = (home, build) => Promise.all(Array.from({ length: 8 }, () => status(home, by("status"), build)));
const tell = (name, begun, seen, extra) => {
  const renewed = (person(name).told ?? []).map((one) => `${one.by} ${one.at - begun}..${one.end ? one.end - begun : "open"}`).join(" and ") || "nobody";
  return `renewed ${renewed} | ${extra} | lock ${seen.lock}..${seen.gone}, profile ${seen.profile}`;
};
const live = (all) => `statuses lived ${Math.min(...all.map((one) => one.ms))}..${Math.max(...all.map((one) => one.ms))}`;
const signed = async (home, name, build, { sign, back }) => {
  const begun = Date.now();
  const eye = watch(home, begun);
  const { held } = await served(home, by("held"), build);
  const answer = Date.now() - begun;
  if (back) { process.kill(held.pid, "SIGSTOP"); setTimeout(() => process.kill(held.pid, "SIGCONT"), back); }
  const which = await SIGNS[sign](eye.seen);
  const at = Date.now() - begun;
  const all = which === "NO SIGN" ? [] : await burst(home, build);
  await sleep(16_000);
  await eye.stop();
  const end = await leaves(held);
  return `${whole(home, name)} | ${tell(name, begun, eye.seen, `answer ${answer}, sign ${which} at ${at}`)} | ${all.length ? live(all) : "no status"} | ${end}`;
};
for (let round = 1; round <= 8; round++)
  for (const [called, build] of judged) {
    if (freezes) scene("signs", `${called} | CONTROL: frozen after its answer until a status renews | round ${round}`, async (name) => {
      const home = await folder(name, "nothing");
      runsOut(home, name, 12);
      const begun = Date.now();
      const eye = watch(home, begun);
      const { held } = await served(home, by("held"), build);
      const answer = Date.now() - begun;
      process.kill(held.pid, "SIGSTOP");
      const early = eye.seen.lock !== null || (person(name).told ?? []).length > 0;
      let [tries, all] = [0, []];
      while (tries < 5 && !(person(name).told ?? []).some((one) => one.by === "status")) { tries += 1; all.push(...(await burst(home, build))); }
      process.kill(held.pid, "SIGCONT");
      await sleep(16_000);
      await eye.stop();
      const end = await leaves(held);
      return `${whole(home, name)} | ${tell(name, begun, eye.seen, `answer ${answer}, the client had begun before it was frozen ${early}, bursts ${tries}`)} | ${live(all)} | ${end}`;
    });
    for (const sign of Object.keys(SIGNS))
      scene("signs", `${called} | sign: ${sign} | round ${round}`, async (name) => {
        const home = await folder(name, "nothing");
        runsOut(home, name, 12);
        return signed(home, name, build, { sign });
      });
    if (freezes) for (const sign of Object.keys(SIGNS).slice(2))
      scene("signs", `${called} | frozen for 5 s after its answer, sign: ${sign} | round ${round}`, async (name) => {
        const home = await folder(name, "nothing");
        runsOut(home, name, 12);
        return signed(home, name, build, { sign, back: 5_000 });
      });
    if (round <= 4) scene("signs", `${called} | nothing is due, two clients one after the other | round ${round}`, async (name) => {
      const home = await folder(name, "nothing");
      const said = [];
      for (const turn of [1, 2]) {
        person(name).told = [];
        const begun = Date.now();
        const eye = watch(home, begun);
        const { held } = await served(home, by("held"), build);
        const answer = Date.now() - begun;
        await sleep(8_000);
        await eye.stop();
        said.push(`client ${turn}: ${tell(name, begun, eye.seen, `answer ${answer}`)}, ${await leaves(held)}`);
      }
      return `${whole(home, name)} | ${said.join(" || ")}`;
    });
  }

// A core that stops: the input of its client is closed in the middle of a renewal, and nobody kills it. When does it leave, and is the sign-in whole?
const lets = async (home, name, build, form, when) => {
  const begun = Date.now();
  const held = form === "served" ? serve(home, by("held"), build) : open(home, LIMITS, by("held"), build);
  const answer = held.answered.then(() => Date.now() - begun);
  const early = await Promise.race([answer, sleep(40_000).then(() => "none")]);
  const due = when === "in the renewal" && (await comes(() => (person(name).told ?? []).length > 0, 20_000));
  if (due) await sleep(1_000);
  const closed = Date.now() - begun;
  held.close();
  const end = await Promise.race([held.ended.then((one) => ({ at: Date.now() - begun, code: one?.code })), sleep(75_000).then(() => null)]);
  if (!end) held.kill?.();
  await sleep(1_000);
  const renewed = (person(name).told ?? []).map((one) => `${one.at - begun}..${one.end ? one.end - begun : "open"}`).join(" and ") || "none";
  return `${whole(home, name)} | answer ${early}, renewal ${renewed}, closed ${closed}${when === "in the renewal" && !due ? " NO RENEWAL SEEN" : ""}, ${end ? `left ${end.at} with ${end.code}, ${end.at - closed} after the close` : "STILL THERE after 75 s, killed"}`;
};
for (let round = 1; round <= 6; round++)
  for (const [called, build] of judged) {
    for (const waits of [12, 25])
      for (const [form, what] of [["served", "mcp serve"], ["asked", "CONTROL: the question about the limits"]])
        scene("letgo", `${called} | ${what} | closed in the renewal, ${waits} s | round ${round}`, async (name) => {
          const home = await folder(name, "nothing");
          runsOut(home, name, waits);
          return lets(home, name, build, form, "in the renewal");
        });
    scene("letgo", `${called} | mcp serve | closed right after its answer, renewal 12 s | round ${round}`, async (name) => {
      const home = await folder(name, "nothing");
      runsOut(home, name, 12);
      return lets(home, name, build, "served", "at once");
    });
    scene("letgo", `${called} | mcp serve | closed right after its answer, nothing is due | round ${round}`, async (name) => {
      const home = await folder(name, "nothing");
      person(name).told = [];
      return lets(home, name, build, "served", "at once");
    });
  }

server.listen(443, mac ? "0.0.0.0" : "127.0.0.1", async () => {
  console.log(`the build says: ${execFileSync(program, ["--version"], { env: environment(ownHome) }).toString().trim()} on ${process.platform}`);
  // Four at a time, so that a start is not slowed down by the others.
  await Promise.all(Array.from({ length: Number(process.env.LANES ?? 4) }, async () => { for (let job; (job = jobs.shift()); ) await job(); }));
  rmSync(root, { recursive: true, force: true });
  process.exit(0);
});
