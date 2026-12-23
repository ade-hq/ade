// Walks the first turn of an official OpenCode 2 build step by step and prints how far each walk
// came (ADE-537). Only .github/workflows/opencode-probe.yml runs it, without a network.
//
// Three forms, ten walks each, three walks at a time:
//   A  as ADE starts OpenCode: its private server, its tool plugin, the prompt through the terminal
//   B  as A, without ADE's tool plugin
//   C  as A, but the prompt goes to the server's own route and no terminal client runs
//
// It keeps ADE's order: server, info, session, event stream, then the client, and it looks at the
// server every four seconds as ADE does. Exit codes: 0, everything was walked, whatever was found;
// 1, the probe itself failed.
import { execFileSync, spawn, spawnSync } from "node:child_process";
import { randomBytes } from "node:crypto";
import fs from "node:fs";
import { connect } from "node:net";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";

const WALKS = 10;
const AT_ONCE = 3;
const WALK_MS = 45_000;
const CLEANUP_MS = 4_000;
const FIRST_REQUEST_MS = 20_000;
const SECOND_SESSION_MS = 10_000;
const LOOK_EVERY_MS = 4_000;

function given(name) {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is set by opencode-probe.yml`);
  return value;
}

const vendor = given("PROBE_OPENCODE");
const aimock = given("PROBE_AIMOCK");
const version = given("PROBE_VERSION");
const scratch = fs.realpathSync(given("PROBE_SCRATCH"));
const toolPlugin = fs.readFileSync(
  new URL(
    "../../crates/ade-core/src/agents/opencode/tool-environment.mjs",
    import.meta.url,
  ),
);

// The answers ADE's terminal gives; the client asks them when it starts.
const terminalAnswers = [
  ["\x1b[5n", "\x1b[0n"],
  ["\x1b[6n", "\x1b[1;1R"],
  ["\x1b[c", "\x1b[?1;2c"],
  ["\x1b[0c", "\x1b[?1;2c"],
  ["\x1b[>c", "\x1b[>0;0;0c"],
  ["\x1b[>0c", "\x1b[>0;0;0c"],
  ["\x1b[?2026$p", "\x1b[?2026;2$y"],
];

const usage = { prompt_tokens: 12, completion_tokens: 5, total_tokens: 17 };
const turn = (marker) => [
  {
    match: { userMessage: marker, hasToolResult: false },
    response: {
      toolCalls: [
        { name: "read", arguments: JSON.stringify({ path: ".env" }) },
      ],
      usage,
    },
  },
  {
    match: { userMessage: marker },
    response: { content: "read", reasoning: "thinking", usage },
  },
];
const fixtures = [
  {
    match: { systemMessage: "You name conversations" },
    response: { content: "A made-up title" },
  },
  ...turn("ALPHA"),
  ...turn("BRAVO"),
];

const seconds = (ms) => `${(ms / 1000).toFixed(1)} s`;
const quoted = (word) => `'${word.replaceAll("'", `'\\''`)}'`;
const list = (value) => (Array.isArray(value) ? value : []);

/** What `look` gives once it gives anything, or undefined when the time is up. */
async function until(walk, ms, look) {
  const end = Math.min(Date.now() + ms, walk.end);
  for (;;) {
    const found = await look();
    if (found) return found;
    if (Date.now() >= end) return undefined;
    await sleep(100);
  }
}

function start(walk, program, args, options) {
  const child = spawn(program, args, options);
  child.on("error", (error) => walk.say(`could not start: ${error.message}`));
  child.stdin?.on("error", () => {});
  walk.children.push(child);
  return child;
}

async function api(walk, method, path, { query = {}, body } = {}) {
  const url = new URL(path, walk.url);
  for (const [name, value] of Object.entries(query))
    url.searchParams.append(name, value);
  try {
    const response = await fetch(url, {
      method,
      headers: {
        authorization: walk.authorization,
        ...(body ? { "content-type": "application/json" } : {}),
      },
      body: body ? JSON.stringify(body) : undefined,
      signal: AbortSignal.timeout(4_000),
    });
    const text = await response.text();
    return {
      ok: response.ok,
      status: response.status,
      json: text ? JSON.parse(text) : null,
    };
  } catch (error) {
    return { ok: false, status: `no answer (${error.name})`, json: null };
  }
}

const here = (walk) => ({ query: { "location[directory]": walk.project } });

/** The chat requests at the stand-in, without the ones that only name the conversation. */
async function requests(walk, marker) {
  let journal;
  try {
    const response = await fetch(`${walk.provider}/v1/_requests`, {
      signal: AbortSignal.timeout(3_000),
    });
    journal = await response.json();
  } catch {
    return [];
  }
  return list(journal)
    .filter((entry) => entry.method === "POST")
    .map((entry) => {
      const messages = list((entry.requestBody ?? entry.body)?.messages);
      const newest = messages.findLast((message) => message.role === "user");
      return {
        at: entry.timestamp,
        status: entry.response?.status,
        key: Object.keys(entry.headers ?? {}).some((name) =>
          ["authorization", "x-api-key"].includes(name.toLowerCase()),
        ),
        title: JSON.stringify(messages[0] ?? "").includes(
          "You name conversations",
        ),
        text: JSON.stringify(newest?.content ?? ""),
      };
    })
    .filter((entry) => !marker || (!entry.title && entry.text.includes(marker)))
    .sort((left, right) => left.at - right.at);
}

const eventsOf = (walk, session) =>
  walk.frames.filter(({ event }) => event.data?.sessionID === session);

const ended = (walk, session) =>
  eventsOf(walk, session).find(({ event }) =>
    /^session\.execution\.(succeeded|failed|interrupted)$/.test(event.type),
  );

/** The scratch home, the project, the stand-in and the environment, as ADE makes them. */
async function prepare(walk) {
  const { root } = walk;
  const owner = join(root, "home");
  const bin = join(root, "bin");
  const generation = join(root, "state/agents/walk/1");
  walk.home = join(root, "data/accounts/open_code2/account");
  walk.project = join(root, "projects/one");
  walk.client = join(bin, "opencode");
  for (const dir of [
    join(owner, ".config/git"),
    join(root, "xdg"),
    bin,
    walk.project,
    join(generation, "opencode-tool-environment"),
    ...["config", "data", "cache", "state"].map((name) =>
      join(walk.home, name, "opencode"),
    ),
    join(walk.home, "tmp"),
    join(walk.home, "pty"),
  ])
    fs.mkdirSync(dir, { recursive: true, mode: 0o700 });
  fs.linkSync(vendor, walk.client);
  fs.writeFileSync(
    join(owner, ".config/git/config"),
    "[user]\n\tname = Owner\n\temail = owner@example.invalid\n",
  );
  fs.writeFileSync(join(walk.project, "README.md"), "A made-up project.\n");
  fs.writeFileSync(join(walk.project, ".env"), "COLOUR=green\n");

  walk.provider = `http://127.0.0.1:${walk.port}`;
  const model = {
    capabilities: { tools: true, input: ["text"], output: ["text"] },
    limit: { context: 200_000, output: 8_000 },
    variants: [{ id: "deep", settings: { reasoningEffort: "high" } }],
  };
  fs.writeFileSync(
    join(walk.home, "config/opencode/opencode.json"),
    JSON.stringify({
      model: "standin/preset",
      providers: {
        standin: {
          name: "Stand-in",
          package: "@opencode/ai/providers/openai-compatible",
          settings: { baseURL: `${walk.provider}/v1` },
          models: { preset: model, chosen: model },
        },
      },
    }),
  );
  const plugin = join(generation, "opencode-tool-environment");
  const settings = join(generation, "opencode-settings.json");
  if (walk.form !== "B")
    fs.writeFileSync(join(plugin, "index.ts"), toolPlugin, { mode: 0o600 });
  fs.writeFileSync(
    settings,
    JSON.stringify(walk.form === "B" ? {} : { plugins: [plugin] }),
    { mode: 0o600 },
  );

  const base = {
    HOME: owner,
    PATH: `${bin}:${process.env.PATH}`,
    SHELL: "/bin/bash",
    LANG: "C.UTF-8",
    XDG_CONFIG_HOME: join(owner, ".config"),
    XDG_RUNTIME_DIR: join(root, "xdg"),
  };
  for (const args of [
    ["init", "--quiet", "--initial-branch=main"],
    ["add", "README.md"],
    ["commit", "--quiet", "--message=Start"],
  ])
    execFileSync("git", args, { cwd: walk.project, env: base });

  const password = randomBytes(32).toString("base64url");
  walk.password = password;
  walk.authorization = `Basic ${Buffer.from(`opencode:${password}`).toString("base64")}`;
  walk.env = {
    ...base,
    TERM: "xterm-256color",
    COLORTERM: "truecolor",
    TERM_PROGRAM: "ADE",
    OPENCODE_DISABLE_AUTOUPDATE: "1",
    OPENCODE_PTY_SOCKET_DIR: join(walk.home, "pty"),
    OPENCODE_CONFIG: settings,
    OPENCODE_PASSWORD: password,
    OPENCODE_LOG_LEVEL: "DEBUG",
  };
  for (const [name, value] of [
    ["XDG_CONFIG_HOME", join(walk.home, "config")],
    ["XDG_DATA_HOME", join(walk.home, "data")],
    ["XDG_CACHE_HOME", join(walk.home, "cache")],
    ["XDG_STATE_HOME", join(walk.home, "state")],
    ...["TMPDIR", "TMP", "TEMP"].map((name) => [name, join(walk.home, "tmp")]),
  ]) {
    walk.env[`ADE_OPENCODE_TOOL_${name}`] = base[name] ?? "";
    walk.env[name] = value;
  }

  const answers = join(root, "answers.json");
  fs.writeFileSync(answers, JSON.stringify({ fixtures }));
  start(
    walk,
    process.execPath,
    [
      aimock,
      "--host",
      "127.0.0.1",
      "--port",
      String(walk.port),
      "--strict",
      "--log-level",
      "warn",
      "--journal-body-cap",
      "0",
      "--fixtures",
      answers,
    ],
    { stdio: ["ignore", "ignore", "ignore"], env: { PATH: process.env.PATH } },
  );
  const listens = await until(
    walk,
    8_000,
    () =>
      new Promise((resolve) => {
        const socket = connect(walk.port, "127.0.0.1");
        const done = (answer) => {
          socket.destroy();
          resolve(answer);
        };
        socket.on("connect", () => done(true));
        socket.on("error", () => done(false));
      }),
  );
  if (!listens) throw new Error("the stand-in does not listen");
}

async function startServer(walk) {
  const server = start(
    walk,
    walk.client,
    ["serve", "--stdio", "--hostname", "127.0.0.1", "--port", "0"],
    {
      cwd: walk.project,
      env: walk.env,
      stdio: ["pipe", "pipe", "ignore"],
    },
  );
  walk.server = server;
  let output = "";
  server.stdout.on("data", (data) => {
    if (output.length < 4_096) output += data;
  });
  const ready = await until(walk, 8_000, () => output.includes("\n"));
  if (!ready) return walk.step("server", false, "no ready line");
  walk.url = new URL(JSON.parse(output.split("\n")[0]).url).href;
  const info = await api(walk, "GET", "/api/info");
  return walk.step(
    "server",
    info.json?.version === version && info.json?.pid === server.pid,
    info.ok ? `version ${info.json?.version}` : String(info.status),
  );
}

async function openSession(walk) {
  const created = await api(walk, "POST", "/api/session", {
    body: { location: { directory: walk.project } },
  });
  return { id: created.json?.data?.id, status: created.status };
}

/** Keeps every frame of the event stream until the walk ends. */
async function listen(walk) {
  const read = async () => {
    const response = await fetch(new URL("/api/event", walk.url), {
      headers: {
        authorization: walk.authorization,
        accept: "text/event-stream",
      },
      signal: walk.stop.signal,
    });
    const decoder = new TextDecoder();
    let rest = "";
    for await (const chunk of response.body) {
      rest += decoder.decode(chunk, { stream: true });
      const lines = rest.split("\n");
      rest = lines.pop();
      for (const line of lines) {
        if (!line.startsWith("data:")) continue;
        const raw = line.slice(5).trim();
        walk.frames.push({ at: Date.now(), raw, event: JSON.parse(raw) });
      }
    }
  };
  read().then(
    () => walk.say("the event stream ended"),
    (error) => {
      if (!walk.stop.signal.aborted)
        walk.say(`the event stream failed: ${error.message}`);
    },
  );
  return until(walk, 8_000, () =>
    walk.frames.some(({ event }) => event.type === "server.connected"),
  );
}

/** ADE's own look at the server, at once and then every four seconds. */
async function lookAsAde(walk, session) {
  while (!walk.stop.signal.aborted) {
    await api(walk, "GET", `/api/session/${session}`);
    await Promise.all([
      api(walk, "GET", `/api/session/${session}/message`, {
        query: { limit: "50", type: "assistant", order: "desc" },
      }),
      api(walk, "GET", "/api/session/active"),
      api(walk, "GET", "/api/permission/request", here(walk)),
      api(walk, "GET", "/api/form", here(walk)),
    ]);
    await sleep(LOOK_EVERY_MS);
  }
}

function openTerminal(walk, session, prompt) {
  const command = [
    walk.client,
    "--prompt",
    prompt,
    "--server",
    walk.url,
    "--session",
    session,
  ];
  const terminal = start(
    walk,
    "script",
    [
      "--quiet",
      "--flush",
      "--return",
      "--command",
      `stty cols 100 rows 30; exec ${command.map(quoted).join(" ")}`,
      "/dev/null",
    ],
    { cwd: walk.project, env: walk.env, stdio: ["pipe", "pipe", "ignore"] },
  );
  terminal.on("exit", (code, signal) => {
    if (!walk.stop.signal.aborted)
      walk.say(`the terminal client ended by itself: ${code ?? signal}`);
  });
  let rest = "";
  terminal.stdout.on("data", (data) => {
    const text = rest + data.toString("latin1");
    for (const [query, answer] of terminalAnswers)
      for (let left = text.split(query).length - 1; left > 0; left--)
        terminal.stdin.write(answer);
    // A query can be cut in two; one that was answered is not kept.
    const last = text.lastIndexOf("\x1b");
    const open =
      last >= 0 &&
      text.length - last < 10 &&
      !terminalAnswers.some(([query]) => text.startsWith(query, last));
    rest = open ? text.slice(last) : "";
  });
}

async function models(walk) {
  const answer = await api(walk, "GET", "/api/model", here(walk));
  const ids = list(answer.json?.data)
    .filter((model) => model.providerID === "standin")
    .map((model) => model.id);
  return { ids, status: answer.status };
}

function modelStep(walk, { ids, status }) {
  return walk.step(
    "models",
    ids.includes("preset") && ids.includes("chosen"),
    ids.length ? "" : `none, ${status}`,
  );
}

const prompt = (walk, session, text) =>
  api(walk, "POST", `/api/session/${session}/prompt`, { body: { text } });

/** Until the first request of the turn is at the stand-in, or the turn has ended without one. */
async function firstRequest(walk, session, marker, ms) {
  await until(
    walk,
    ms,
    async () =>
      (await requests(walk, marker)).length > 0 || ended(walk, session),
  );
  return (await requests(walk, marker))[0];
}

function processes(walk) {
  const rows = execFileSync(
    "ps",
    ["-eo", "pid=,ppid=,etimes=,pcpu=,stat=,args="],
    { encoding: "utf8" },
  )
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean)
    .map((line) => ({ line, ids: line.split(/\s+/).slice(0, 2).map(Number) }));
  const family = new Set([walk.server.pid]);
  for (let grew = true; grew;) {
    grew = false;
    for (const { ids } of rows)
      if (family.has(ids[1]) && !family.has(ids[0])) {
        family.add(ids[0]);
        grew = true;
      }
  }
  return rows.filter(({ ids }) => family.has(ids[0])).map(({ line }) => line);
}

function logLines(walk, from, to) {
  const dir = join(walk.home, "data/opencode/log");
  if (!fs.existsSync(dir)) return [];
  return fs
    .readdirSync(dir)
    .flatMap((file) => fs.readFileSync(join(dir, file), "utf8").split("\n"))
    .filter((line) => {
      const at = Date.parse(line.match(/^timestamp=(\S+)/)?.[1] ?? "");
      return (
        at >= from && at <= to && !/watcher (subscribe|started)/.test(line)
      );
    });
}

/** The session's events in order, each with its time after the prompt was sent. */
function timeline(walk, session, since) {
  const parts = [];
  for (const { at, event } of eventsOf(walk, session)) {
    const name = event.type.replace(/^session\./, "");
    const last = parts.at(-1);
    if (last?.name === name) last.count++;
    else parts.push({ name, count: 1, at: at - since });
  }
  return parts
    .map(
      ({ name, count, at }) =>
        `${name}${count > 1 ? ` x${count}` : ""} +${seconds(at)}`,
    )
    .join(", ");
}

/** The log around the start of a turn: the part in which a stuck turn and a good one differ. */
function sayLog(walk, session, since) {
  const began = eventsOf(walk, session).find(
    ({ event }) => event.type === "session.execution.started",
  );
  const from = (began?.event.created ?? since) - 500;
  const lines = logLines(walk, from, from + 25_000);
  walk.say(`log from the start of the turn, ${lines.length} lines:`);
  for (const line of lines.slice(0, 60)) walk.say(`  ${line.slice(0, 300)}`);
  if (lines.length > 75) walk.say("  ...");
  for (const line of lines.slice(60).slice(-15))
    walk.say(`  ${line.slice(0, 300)}`);
}

/** What is known of a turn that sent no request. */
async function sayStuck(walk, session, since) {
  const [active, inbox, messages] = await Promise.all([
    api(walk, "GET", "/api/session/active"),
    api(walk, "GET", `/api/session/${session}/inbox`),
    api(walk, "GET", `/api/session/${session}/message`, {
      query: { limit: "50" },
    }),
  ]);
  const types = (answer) =>
    list(answer.json?.data)
      .map((item) => item.type)
      .join(" ") || `none (${answer.status})`;
  walk.say(`events: ${timeline(walk, session, since) || "none"}`);
  const outcome = ended(walk, session);
  if (outcome) walk.say(`ended without a request: ${outcome.raw}`);
  walk.say(
    `active: ${active.ok ? session in (active.json?.data ?? {}) : active.status}; inbox: ${types(inbox)}; messages: ${types(messages)}`,
  );
  const journal = await requests(walk);
  walk.say(
    `stand-in: ${journal.map((entry) => `${entry.title ? "title" : "chat"} ${entry.status}`).join(", ") || "no request"}`,
  );
  const sockets = execFileSync("ss", ["-Htnp"], { encoding: "utf8" })
    .split("\n")
    .filter((line) => line.includes(`pid=${walk.server.pid},`))
    .map((line) => line.split(/\s+/).slice(0, 5).join(" "));
  walk.say(`stand-in is port ${walk.port}; the server's connections:`);
  for (const line of sockets) walk.say(`  ${line}`);
  walk.say("the server and its children (pid, parent, seconds, cpu, state):");
  for (const line of processes(walk)) walk.say(`  ${line.slice(0, 200)}`);
  sayLog(walk, session, since);
}

async function steps(walk) {
  await prepare(walk);
  if (!(await startServer(walk))) {
    for (const line of logLines(walk, 0, Infinity).slice(-30)) walk.say(line);
    return;
  }
  const first = await openSession(walk);
  if (!walk.step("session", Boolean(first.id), String(first.status))) return;
  walk.step("events", Boolean(await listen(walk)));
  void lookAsAde(walk, first.id);

  let session = first.id;
  let marker = "ALPHA";
  let since = Date.now();
  if (walk.form === "C") {
    // The terminal client also waits for the model list before it sends its prompt.
    let seen = { ids: [], status: "not asked" };
    await until(walk, 8_000, async () => {
      seen = await models(walk);
      return seen.ids.includes("preset");
    });
    modelStep(walk, seen);
    since = Date.now();
    const sent = await prompt(walk, session, "ALPHA read the settings");
    if (!sent.ok) walk.say(`the prompt was not taken: ${sent.status}`);
  } else openTerminal(walk, session, "ALPHA read the settings");

  let request = await firstRequest(walk, session, marker, FIRST_REQUEST_MS);
  walk.step("request", Boolean(request));
  walk.went = request ? request.at - since : null;
  if (walk.form !== "C") modelStep(walk, await models(walk));
  if (!request) {
    await sayStuck(walk, session, since);
    // A second session on the same server tells a stuck session from a stuck server.
    const second = await openSession(walk);
    marker = "BRAVO";
    since = Date.now();
    if (second.id) {
      session = second.id;
      const sent = await prompt(walk, session, "BRAVO read the settings");
      if (!sent.ok) walk.say(`the second prompt was not taken: ${sent.status}`);
      request = await firstRequest(walk, session, marker, SECOND_SESSION_MS);
    }
    walk.step("second session", Boolean(request), String(second.status));
    if (!request) return;
  }

  const asked = await until(walk, 8_000, async () => {
    const open = await api(walk, "GET", "/api/permission/request", here(walk));
    return list(open.json?.data).find((entry) => entry.sessionID === session);
  });
  walk.step("permission asked", Boolean(asked));
  if (asked) {
    const reply = await api(
      walk,
      "POST",
      `/api/session/${session}/permission/${asked.id}/reply`,
      { body: { decision: "once" } },
    );
    walk.step("allowed", reply.ok, String(reply.status));
  }
  walk.step(
    "answer read",
    Boolean(
      await until(
        walk,
        8_000,
        async () => (await requests(walk, marker)).length >= 2,
      ),
    ),
  );
  const end = await until(walk, 8_000, () => ended(walk, session));
  walk.step(
    "turn ended",
    end?.event.type === "session.execution.succeeded",
    end ? end.event.type : "no event",
  );
  walk.say(`events: ${timeline(walk, session, since)}`);
  // One good walk of each form to compare a stuck one with.
  if (walk.went !== null && !goodShown.has(walk.form)) {
    goodShown.add(walk.form);
    sayLog(walk, session, since);
  }
}

const goodShown = new Set();

async function cleanUp(walk) {
  walk.stop.abort();
  walk.keys = (await requests(walk)).filter((entry) => entry.key).length;
  // The end of its input ends the server, as when ADE lets it go.
  walk.server?.stdin.end();
  for (const child of walk.children)
    if (child !== walk.server) child.kill("SIGTERM");
  await sleep(700);
  for (const pid of fs
    .readdirSync("/proc")
    .filter((name) => /^\d+$/.test(name)))
    try {
      if (fs.readlinkSync(`/proc/${pid}/exe`) === walk.client)
        process.kill(Number(pid), "SIGKILL");
    } catch {
      // It has ended, or it belongs to somebody else.
    }
}

async function walkOnce(form, number, port) {
  const began = Date.now();
  const lines = [];
  const walk = {
    form,
    name: `${form}${number}`,
    port,
    root: join(scratch, `${form}${number}`),
    end: began + WALK_MS - CLEANUP_MS,
    children: [],
    frames: [],
    steps: [],
    stop: new AbortController(),
    went: null,
    keys: 0,
    fault: false,
    say(text) {
      let line = text.replaceAll(walk.root, "T");
      if (walk.password) line = line.replaceAll(walk.password, "***");
      lines.push(`            ${line}`);
    },
    step(name, good, note = "") {
      walk.steps.push({ name, good, note });
      return good;
    },
  };
  try {
    await steps(walk);
  } catch (error) {
    walk.fault = true;
    walk.say(`PROBE FAULT: ${error.stack}`);
  }
  try {
    await cleanUp(walk);
  } catch (error) {
    walk.fault = true;
    walk.say(`PROBE FAULT: ${error.stack}`);
  }
  const shown = walk.steps.map(({ name, good, note }) =>
    good ? `${name} ok` : `${name} NO${note ? ` (${note})` : ""}`,
  );
  const went =
    walk.went === null ? "" : ` | request after ${seconds(walk.went)}`;
  console.log(
    [
      `${version} ${walk.name.padEnd(4)} ${shown.join(" | ")}${went} | ${seconds(Date.now() - began)} in all`,
      ...lines,
    ].join("\n"),
  );
  return walk;
}

function summary(walks) {
  console.log(`\n=== ${version}: summary`);
  for (const form of ["A", "B", "C"]) {
    const mine = walks.filter((walk) => walk.form === form);
    const good = (name) =>
      mine.filter((walk) =>
        walk.steps.some((step) => step.name === name && step.good),
      ).length;
    const times = mine
      .map((walk) => walk.went)
      .filter((went) => went !== null)
      .sort((left, right) => left - right);
    console.log(
      `${form}: ${mine.length} walks; ${["server", "session", "events", "models", "request", "second session", "permission asked", "allowed", "answer read", "turn ended"].map((name) => `${name} ${good(name)}`).join(", ")}; first request after ${times.length ? `${seconds(times[0])} to ${seconds(times.at(-1))}` : "never"}`,
    );
  }
  console.log(
    `requests with a key: ${walks.reduce((sum, walk) => sum + walk.keys, 0)}`,
  );

  const kinds = new Map();
  for (const { event, raw } of walks.flatMap((walk) => walk.frames)) {
    if (!/^(session|permission|form)\./.test(event.type)) continue;
    const kind = kinds.get(event.type) ?? { named: 0, unnamed: 0, raw };
    if (typeof event.location?.directory === "string") kind.named++;
    else kind.unnamed++;
    kinds.set(event.type, kind);
  }
  console.log("events: type, with a location, without one");
  for (const [type, { named, unnamed }] of [...kinds].sort())
    console.log(`  ${type.padEnd(36)} ${named} ${unnamed}`);
  console.log("the first frame of each, whole:");
  for (const type of [
    "session.execution.started",
    "session.execution.succeeded",
    "session.execution.failed",
    "session.step.ended",
    "permission.asked",
  ])
    console.log(`  ${kinds.get(type)?.raw ?? `${type}: never seen`}`);
}

const said = spawnSync(vendor, ["--version"], {
  encoding: "utf8",
  timeout: 20_000,
  env: { PATH: process.env.PATH, HOME: scratch },
});
console.log(`${version} says: ${String(said.stdout).trim()}`);

const queue = [];
for (let number = 1; number <= WALKS; number++)
  for (const form of ["A", "B", "C"]) queue.push([form, number]);
const walks = [];
await Promise.all(
  Array.from({ length: AT_ONCE }, async () => {
    for (let next = queue.shift(); next; next = queue.shift())
      // Below the range the system hands out, so nobody else can hold the port.
      walks.push(await walkOnce(...next, 21_000 + queue.length));
  }),
);
summary(walks);
const faults = walks.filter((walk) => walk.fault).length;
const opened = walks.some((walk) =>
  walk.steps.some((step) => step.name === "session" && step.good),
);
if (faults || !opened)
  console.log(
    `::error title=The probe failed::${faults} walks broke in the probe itself; a session was ${opened ? "" : "never "}opened`,
  );
process.exit(faults || !opened ? 1 : 0);
