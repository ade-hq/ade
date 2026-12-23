// Walks the first turn of an official OpenCode 2 build step by step and prints how far each walk
// came (ADE-537). Only .github/workflows/opencode-probe.yml runs it, without a network.
//
// Three forms, ten walks each, three walks at a time:
//   A  as ADE starts OpenCode: its private server, its tool plugin, the prompt through the client
//   D  the client starts without a prompt and the prompt goes to the server at once; then a second
//      prompt is typed into the client
//   E  the client starts without a prompt and the first one is typed into it right away
//
// For each prompt it prints which model took it, which host the request went to and the name and
// status of an error, and checks that it reached the stand-in once and stands on the screen once.
// The log is public: no error text, no line of OpenCode's log, no raw event, no path.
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
const SECOND_REQUEST_MS = 12_000;
const LOOK_EVERY_MS = 4_000;
const ROWS = 40;
const COLUMNS = 100;
const KEY_MS = 10;
const FORMS = ["A", "D", "E"];
const PROMPT = "ALPHA read the settings";
const SECOND = "BRAVO read them again";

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
const fixtures = [
  {
    match: { systemMessage: "You name conversations" },
    response: { content: "A made-up title" },
  },
  {
    match: { userMessage: "BRAVO" },
    response: { content: "read again", usage },
  },
  { match: { userMessage: "ALPHA" }, response: { content: "read", usage } },
];

const seconds = (ms) => `${(ms / 1000).toFixed(1)} s`;
const quoted = (word) => `'${word.replaceAll("'", `'\\''`)}'`;
const list = (value) => (Array.isArray(value) ? value : []);
/** An id or a name as it is; anything that could be a sentence, an address or a path is not printed. */
const plain = (value) =>
  value === undefined || value === null
    ? "none"
    : /^[\w.:-]{1,60}$/.test(String(value))
      ? String(value)
      : "unreadable";
const named = (model) => `${plain(model?.providerID)}/${plain(model?.id)}`;
/** Only the name of the host in an error's text or in a record, never the rest of it. */
const hostIn = (text) =>
  /(?:Can't reach |getaddrinfo \w+ |https?:\/\/)([a-z0-9-]+(?:\.[a-z0-9-]+)+)/i.exec(
    text ?? "",
  )?.[1];
/** A fault of the probe: its name and its lines here, without the text. */
const fault = (error) =>
  `PROBE FAULT: ${plain(error.name)} ${plain(error.code)}, lines ${[...String(error.stack).matchAll(/opencode-probe\.mjs:(\d+)/g)].map((found) => found[1]).join(" ")}`;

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
  child.on("error", (error) =>
    walk.say(`could not start: ${plain(error.code)}`),
  );
  child.stdin?.on("error", () => {});
  walk.children.push(child);
  return child;
}

async function api(
  walk,
  method,
  path,
  { query = {}, body, wait = 4_000 } = {},
) {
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
      signal: AbortSignal.timeout(wait),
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
        copies: (sentence) =>
          messages.filter(
            (message) =>
              message.role === "user" &&
              JSON.stringify(message.content ?? "").includes(sentence),
          ).length,
      };
    })
    .filter((entry) => !marker || (!entry.title && entry.text.includes(marker)))
    .sort((left, right) => left.at - right.at);
}

const eventsOf = (walk, session) =>
  walk.frames.filter(({ event }) => event.data?.sessionID === session);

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
  fs.writeFileSync(join(plugin, "index.ts"), toolPlugin, { mode: 0o600 });
  fs.writeFileSync(settings, JSON.stringify({ plugins: [plugin] }), {
    mode: 0o600,
  });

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
        walk.say(`the event stream failed: ${plain(error.name)}`);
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

/** What the client has drawn, as text: enough of a terminal to find a sentence on its screen. */
function newScreen() {
  const cells = Array.from({ length: ROWS }, () => Array(COLUMNS).fill(" "));
  const decoder = new TextDecoder();
  const csi = /([0-?]*)[ -/]*([@-~])/y;
  let row = 0;
  let column = 0;
  let rest = "";
  let written = "";
  let taken = false;

  const within = (value, size) => Math.min(Math.max(value, 0), size - 1);
  const blank = (from, to) => {
    for (let line = from; line < to; line++) cells[line].fill(" ");
  };
  const control = (params, final) => {
    if (params === "?1049" && final === "h") {
      taken = true;
      return blank(0, ROWS);
    }
    if (/^[<=>?]/.test(params)) return;
    const [first = 0, second = 0] = params
      .split(";")
      .map((value) => Number.parseInt(value, 10) || 0);
    const step = Math.max(first, 1);
    if (final === "H" || final === "f") {
      row = within(first - 1, ROWS);
      column = within(second - 1, COLUMNS);
    } else if (final === "A") row = within(row - step, ROWS);
    else if (final === "B") row = within(row + step, ROWS);
    else if (final === "C") column = within(column + step, COLUMNS);
    else if (final === "D") column = within(column - step, COLUMNS);
    else if (final === "G") column = within(first - 1, COLUMNS);
    else if (final === "d") row = within(first - 1, ROWS);
    else if (final === "X") cells[row].fill(" ", column, column + step);
    else if (final === "K" || final === "J") {
      if (first === 0) cells[row].fill(" ", column);
      else if (first === 1) cells[row].fill(" ", 0, column + 1);
      else cells[row].fill(" ");
      if (final === "K") return;
      if (first !== 1) blank(row + 1, ROWS);
      if (first !== 0) blank(0, row);
    }
  };
  const newline = () => {
    if (row < ROWS - 1) row++;
    else cells.push(cells.shift().fill(" "));
  };
  const put = (char) => {
    if (char === "\r") column = 0;
    else if (char === "\n") newline();
    else if (char === "\b") column = within(column - 1, COLUMNS);
    else if (char >= " ") {
      if (column >= COLUMNS) {
        column = 0;
        newline();
      }
      cells[row][column++] = char;
      if (char !== " ") written += char;
    }
  };
  /** Where the sequence at `at` ends, or -1 while its end has not come. */
  const sequence = (text, at) => {
    const kind = text[at + 1];
    if (kind === undefined) return -1;
    if (kind === "[") {
      csi.lastIndex = at + 2;
      const found = csi.exec(text);
      if (!found) return text.length - at > 256 ? at + 2 : -1;
      control(found[1], found[2]);
      return at + 2 + found[0].length;
    }
    if ("]PX^_".includes(kind)) {
      const bell = text.indexOf("\x07", at);
      const tail = text.indexOf("\x1b\\", at + 2);
      if (bell < 0 && tail < 0) return -1;
      return tail < 0 || (bell >= 0 && bell < tail) ? bell + 1 : tail + 2;
    }
    return at + ("()*+#%".includes(kind) ? 3 : 2);
  };
  return {
    write(bytes) {
      const text = rest + decoder.decode(bytes, { stream: true });
      let at = 0;
      while (at < text.length) {
        if (text[at] === "\x1b") {
          const next = sequence(text, at);
          if (next < 0) break;
          at = next;
        } else {
          const char = String.fromCodePoint(text.codePointAt(at));
          at += char.length;
          put(char);
        }
      }
      rest = text.slice(at);
    },
    /** Whether the client has the terminal, so that keys go to it and not to the line editor. */
    ready: () => taken && written !== "",
    /** How often the sentence stands on the screen now. */
    count: (sentence) =>
      cells
        .map((line) => line.join(""))
        .join("\n")
        .split(sentence).length - 1,
    /** Whether it was ever drawn, found without the positions, as a check of `count`. */
    drew: (sentence) => written.includes(sentence.replaceAll(" ", "")),
  };
}

/** The terminal client in a pseudo-terminal; `text` is the prompt it is given, if any. */
function openTerminal(walk, session, text) {
  walk.screen = newScreen();
  walk.since = Date.now();
  const command = [
    walk.client,
    ...(text === undefined ? [] : ["--prompt", text]),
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
      `stty cols ${COLUMNS} rows ${ROWS}; exec ${command.map(quoted).join(" ")}`,
      "/dev/null",
    ],
    { cwd: walk.project, env: walk.env, stdio: ["pipe", "pipe", "ignore"] },
  );
  walk.keys = terminal.stdin;
  terminal.on("exit", (code, signal) => {
    if (!walk.stop.signal.aborted)
      walk.say(`the terminal client ended by itself: ${code ?? signal}`);
  });
  let rest = "";
  terminal.stdout.on("data", (data) => {
    walk.screen.write(data);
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

// The server holds a prompt until its plugins are loaded, so this answer may take longer.
const prompt = (walk, session, text) =>
  api(walk, "POST", `/api/session/${session}/prompt`, {
    body: { text },
    wait: 12_000,
  });

/** Until the prompt is at the stand-in, or the time is up. */
const atStandIn = (walk, sentence, ms) =>
  until(walk, ms, async () => (await requests(walk, sentence))[0]);

/**
 * Types a prompt into the client and sends it, as a person does who starts at once: the keys go in
 * as soon as the client has the terminal, Enter once the whole sentence can be read. What the
 * client lost is typed again. An Enter that sends nothing is repeated, after Escape, since the
 * client may have opened a dialog.
 */
async function typeIn(walk, session, sentence) {
  await until(walk, 8_000, () => walk.screen.ready());
  const before = eventsOf(walk, session).length;
  const taken = () =>
    eventsOf(walk, session)
      .slice(before)
      .some(({ event }) =>
        /^session\.(inbox\.enqueued|model\.selected|agent\.selected)$/.test(
          event.type,
        ),
      );
  let typed = 0;
  let whole = false;
  while (!whole && typed < 10) {
    if (typed > 0) walk.keys.write("\x15");
    typed++;
    for (const key of sentence) {
      walk.keys.write(key);
      await sleep(KEY_MS);
    }
    whole = await until(walk, 400, () => walk.screen.count(sentence) > 0);
  }
  const entered = Date.now() - walk.since;
  let pressed = 0;
  let sent = false;
  while (whole && !sent && pressed < 6) {
    if (pressed > 0) {
      walk.keys.write("\x1b");
      await sleep(400);
    }
    walk.keys.write("\r");
    pressed++;
    sent = await until(walk, 2_000, taken);
  }
  walk.say(
    `typed ${typed} times, first Enter ${seconds(entered)} after the client's start, Enter pressed ${pressed} times`,
  );
  return walk.step(
    "typed prompt sent",
    Boolean(sent),
    whole ? "" : "not whole",
  );
}

/** The session's events in order, each with its time after the prompt was sent. */
function timeline(walk, session, since) {
  const parts = [];
  // The server's list of models changes while it loads; that belongs beside the client's choice.
  const shown = walk.frames.filter(
    ({ event }) =>
      event.data?.sessionID === session ||
      ["provider.updated", "model.updated"].includes(event.type),
  );
  for (const { at, event } of shown) {
    const name = event.type.replace(/^session\./, "");
    const last = parts.at(-1);
    if (last?.name === name) last.count++;
    else parts.push({ name, count: 1, at: at - since });
  }
  return parts
    .map(
      ({ name, count, at }) =>
        `${name}${count > 1 ? ` x${count}` : ""} ${at < 0 ? "" : "+"}${seconds(at)}`,
    )
    .join(", ");
}

/** The host the provider's own record names, for an error that does not name one. */
async function configuredHost(walk, model) {
  const [provider, catalogue] = await Promise.all([
    api(walk, "GET", `/api/provider/${model?.providerID}`, here(walk)),
    api(walk, "GET", "/api/model", here(walk)),
  ]);
  const record = list(catalogue.json?.data).find(
    (entry) => entry.providerID === model?.providerID && entry.id === model?.id,
  );
  return (
    hostIn(JSON.stringify(record?.settings ?? "")) ??
    hostIn(JSON.stringify(provider.json?.data?.settings ?? ""))
  );
}

/** Where one prompt went: its model, host and errors, and how often it is in the session. */
async function whereItWent(walk, session, label, sentence) {
  const answer = await api(walk, "GET", `/api/session/${session}/message`, {
    query: { limit: "50" },
  });
  const messages = list(answer.json?.data).toSorted(
    (left, right) => (left.time?.created ?? 0) - (right.time?.created ?? 0),
  );
  const asks = (message) => message.type === "user";
  const mine = messages.findIndex(
    (message) => asks(message) && String(message.text).includes(sentence),
  );
  const after = mine < 0 ? [] : messages.slice(mine + 1);
  const next = after.findIndex(asks);
  const answers = (next < 0 ? after : after.slice(0, next)).filter(
    (message) => message.type === "assistant",
  );
  const errors = eventsOf(walk, session)
    .map(({ event }) => event.data)
    .filter(
      (data) =>
        data.error && answers.some(({ id }) => id === data.assistantMessageID),
    )
    .map((data) => data.error);
  const model = answers[0]?.model;
  const reached = await requests(walk, sentence);
  let host = reached.length ? "the stand-in" : hostIn(errors[0]?.message);
  if (!host)
    host = `${(await configuredHost(walk, model)) ?? "unknown"} by its settings`;
  const names = new Set(
    errors.map((error) => `${plain(error.type)} status ${plain(error.status)}`),
  );
  const found = `${label}: model ${named(model)}, host ${host}, errors ${[...names].join(", ") || "none"}`;
  walk.found.push(found);
  walk.say(`${found}${errors.length ? ` (${errors.length} times)` : ""}`);
  return messages.filter(
    (message) => asks(message) && String(message.text).includes(sentence),
  ).length;
}

/** A prompt must be neither doubled nor hidden. */
async function onceAndShown(walk, label, sentence, kept) {
  const all = await requests(walk);
  const turns = (await requests(walk, sentence)).length;
  const copies = Math.max(
    0,
    ...all.filter(({ title }) => !title).map((entry) => entry.copies(sentence)),
  );
  walk.step(
    `${label} once`,
    turns === 1 && copies === 1 && kept === 1,
    `${turns} times at the stand-in, at most ${copies} in one request, ${kept} in the session`,
  );
  const shown = walk.screen.count(sentence);
  walk.step(
    `${label} shown`,
    shown === 1,
    `${shown} on the screen, ${walk.screen.drew(sentence) ? "drawn" : "never drawn"}`,
  );
}

async function steps(walk) {
  await prepare(walk);
  if (!(await startServer(walk))) return;
  const { id: session, status } = await openSession(walk);
  if (!walk.step("session", Boolean(session), String(status))) return;
  walk.step("events", Boolean(await listen(walk)));
  void lookAsAde(walk, session);

  openTerminal(walk, session, walk.form === "A" ? PROMPT : undefined);
  if (walk.form === "D") {
    const sent = await prompt(walk, session, PROMPT);
    walk.step("server took it", sent.ok, String(sent.status));
    walk.say(
      `the server answered the prompt after ${seconds(Date.now() - walk.since)}`,
    );
    // Its own event must be in, or the typed prompt below would be taken for sent.
    await until(walk, 3_000, () =>
      eventsOf(walk, session).some(
        ({ event }) => event.type === "session.inbox.enqueued",
      ),
    );
    await typeIn(walk, session, SECOND);
  }
  if (walk.form === "E") await typeIn(walk, session, PROMPT);

  const first = await atStandIn(walk, PROMPT, FIRST_REQUEST_MS);
  walk.step("first request", Boolean(first));
  walk.went = first ? first.at - walk.since : null;
  if (walk.form === "D")
    walk.step(
      "second request",
      Boolean(await atStandIn(walk, SECOND, SECOND_REQUEST_MS)),
    );
  modelStep(walk, await models(walk));

  // Leaves time for the end of the turn, and for a second turn or a second copy on the screen.
  await sleep(2_000);
  const chosen = eventsOf(walk, session)
    .filter(({ event }) => event.type === "session.model.selected")
    .map(({ event }) => named(event.data.model));
  walk.say(`the client chose: ${chosen.join(", ") || "nothing"}`);
  await onceAndShown(
    walk,
    "first",
    PROMPT,
    await whereItWent(walk, session, "first", PROMPT),
  );
  if (walk.form === "D")
    await onceAndShown(
      walk,
      "second",
      SECOND,
      await whereItWent(walk, session, "second", SECOND),
    );
  walk.say(`events: ${timeline(walk, session, walk.since)}`);
}

async function cleanUp(walk) {
  walk.stop.abort();
  walk.withKey = (await requests(walk)).filter((entry) => entry.key).length;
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
    withKey: 0,
    found: [],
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
    walk.say(fault(error));
  }
  try {
    await cleanUp(walk);
  } catch (error) {
    walk.fault = true;
    walk.say(fault(error));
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
  for (const form of FORMS) {
    const mine = walks.filter((walk) => walk.form === form);
    const good = (name) =>
      mine.filter((walk) =>
        walk.steps.some((step) => step.name === name && step.good),
      ).length;
    const names = [
      ...new Set(mine.flatMap((walk) => walk.steps.map(({ name }) => name))),
    ];
    const times = mine
      .map((walk) => walk.went)
      .filter((went) => went !== null)
      .sort((left, right) => left - right);
    console.log(
      `${form}: ${mine.length} walks; ${names.map((name) => `${name} ${good(name)}`).join(", ")}; first request after ${times.length ? `${seconds(times[0])} to ${seconds(times.at(-1))}` : "never"}`,
    );
  }
  console.log(
    `requests with a key: ${walks.reduce((sum, walk) => sum + walk.withKey, 0)}`,
  );

  console.log("where each prompt went, in how many walks:");
  const kinds = new Map();
  for (const walk of walks)
    for (const found of walk.found) {
      const kind = `${walk.form} ${found}`;
      kinds.set(kind, (kinds.get(kind) ?? 0) + 1);
    }
  for (const [kind, count] of [...kinds].sort())
    console.log(`  ${kind}: ${count}`);
}

const said = spawnSync(vendor, ["--version"], {
  encoding: "utf8",
  timeout: 20_000,
  env: { PATH: process.env.PATH, HOME: scratch },
});
console.log(`${version} says: ${String(said.stdout).trim()}`);

const queue = [];
for (let number = 1; number <= WALKS; number++)
  for (const form of FORMS) queue.push([form, number]);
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
