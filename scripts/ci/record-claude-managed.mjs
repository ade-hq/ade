// Record ADE-243's managed turns inside the workflow's loopback namespace.
import { execFile, spawn } from "node:child_process";
import { once } from "node:events";
import {
  appendFileSync,
  closeSync,
  globSync,
  mkdirSync,
  openSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { createInterface } from "node:readline";
import { text } from "node:stream/consumers";
import { promisify } from "node:util";

// The same synthetic inputs that the managed replay test submits.
const SESSION = "603c3fbe-00b9-4f37-b4bd-6adae69ced0c";
const PHASES = {
  new: [
    "1f799c76-62a4-4bdf-8005-2d18e62a4b06",
    "1f799c76-62a4-4bdf-8005-2d18e62a4b08",
  ],
  resume: ["1f799c76-62a4-4bdf-8005-2d18e62a4b07"],
};
const PROMPT = "Run the managed recording.";
const TOOL_INPUT = {
  command: "printf %s managed-recording",
  description: "Print recording marker",
};
const HOOK_EVENTS = [
  "SessionStart",
  "UserPromptSubmit",
  "PermissionRequest",
  "Stop",
];
const CORRELATIONS = ["user_message_uuid", "user_message_uuids"];
const run = promisify(execFile);

function pick(record, ...keys) {
  return Object.fromEntries(
    keys
      .filter((key) => Object.hasOwn(record, key))
      .map((key) => [key, record[key]]),
  );
}

function readJsonl(path) {
  return readFileSync(path, "utf8")
    .trimEnd()
    .split("\n")
    .map((line) => JSON.parse(line));
}

function writeJsonl(path, records) {
  writeFileSync(
    path,
    records.map((record) => JSON.stringify(record) + "\n").join(""),
  );
}

async function recordHook(path) {
  const event = JSON.parse(await text(process.stdin));
  appendFileSync(
    path,
    JSON.stringify(
      pick(event, "hook_event_name", "session_id", "tool_name", "source"),
    ) + "\n",
  );
}

function reply(response, body, contentType = "application/json") {
  response.writeHead(200, {
    "Content-Type": contentType,
    "Content-Length": Buffer.byteLength(body),
  });
  response.end(body);
}

function fakeModel() {
  const state = { offeredTool: false, requests: 0 };
  const server = createServer(async (request, response) => {
    if (request.method === "GET") {
      reply(response, '{"data":[],"has_more":false}');
      return;
    }
    if (request.method !== "POST") {
      response.writeHead(405).end();
      return;
    }
    const endpoint = request.url.split("?", 1)[0];
    let body;
    try {
      body = await text(request);
      if (endpoint === "/v1/messages") body = JSON.parse(body);
    } catch {
      response.writeHead(400).end();
      return;
    }
    if (endpoint === "/v1/messages/count_tokens") {
      reply(response, '{"input_tokens":20}');
      return;
    }
    if (endpoint !== "/v1/messages") {
      reply(response, "{}");
      return;
    }
    if (typeof body?.model !== "string") {
      response.writeHead(400).end();
      return;
    }

    const message = {
      id: `msg_recording_${++state.requests}`,
      type: "message",
      role: "assistant",
      model: body.model,
      content: [],
      stop_reason: null,
      stop_sequence: null,
      usage: { input_tokens: 20, output_tokens: 0 },
    };
    let block, delta, complete, reason;
    if (
      !state.offeredTool &&
      body.tools?.some((tool) => tool.name === "Bash")
    ) {
      state.offeredTool = true;
      block = {
        type: "tool_use",
        id: "toolu_recording",
        name: "Bash",
        input: {},
      };
      delta = {
        type: "input_json_delta",
        partial_json: JSON.stringify(TOOL_INPUT),
      };
      complete = { ...block, input: TOOL_INPUT };
      reason = "tool_use";
    } else {
      block = { type: "text", text: "" };
      delta = { type: "text_delta", text: "Managed recording completed." };
      complete = { ...block, text: delta.text };
      reason = "end_turn";
    }
    if (!body.stream) {
      reply(
        response,
        JSON.stringify({
          ...message,
          content: [complete],
          stop_reason: reason,
        }),
      );
      return;
    }
    const events = [
      ["message_start", { message }],
      ["content_block_start", { index: 0, content_block: block }],
      ["content_block_delta", { index: 0, delta }],
      ["content_block_stop", { index: 0 }],
      [
        "message_delta",
        {
          delta: { stop_reason: reason, stop_sequence: null },
          usage: { output_tokens: 10 },
        },
      ],
      ["message_stop", {}],
    ];
    const stream = events
      .map(
        ([type, fields]) =>
          `event: ${type}\ndata: ${JSON.stringify({ ...fields, type })}\n\n`,
      )
      .join("");
    reply(response, stream, "text/event-stream");
  });
  return { server, state };
}

function retainFrame(frame) {
  switch (frame.type) {
    case "control_response": {
      const response = pick(frame.response, "subtype", "request_id");
      const details = frame.response.response;
      if (details && typeof details === "object" && !Array.isArray(details)) {
        response.response = pick(
          details,
          "session_state",
          "resumes_deferred_tool",
        );
      }
      return { type: frame.type, response };
    }
    case "control_request": {
      const request = pick(frame.request, "subtype", "tool_name", "input");
      if (
        request.input &&
        typeof request.input === "object" &&
        !Array.isArray(request.input)
      ) {
        request.input = pick(request.input, "command", "description");
      }
      return { type: frame.type, request_id: frame.request_id, request };
    }
    case "control_cancel_request":
      return pick(frame, "type", "request_id", "session_id");
    case "system":
      if (
        frame.subtype === "init" ||
        frame.subtype === "session_state_changed"
      ) {
        return pick(frame, "type", "subtype", "session_id", "state");
      }
      return null;
    case "user":
      return frame.isReplay === true
        ? pick(frame, "type", "uuid", "session_id", "isReplay")
        : null;
    case "result":
      return pick(
        frame,
        "type",
        "subtype",
        "session_id",
        "is_error",
        ...CORRELATIONS,
      );
    default:
      return null;
  }
}

async function bounded(promise, timeout, message) {
  let timer;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error(message)), timeout);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

async function launch(binary, env, root, phase, prompts) {
  const records = [];
  const args = [
    phase === "new" ? "--session-id" : "--resume",
    SESSION,
    "--settings",
    join(root, "settings.json"),
    "--name",
    "ADE recording",
    "--verbose",
    "--print",
    "--input-format",
    "stream-json",
    "--output-format",
    "stream-json",
    "--permission-prompt-tool",
    "stdio",
    "--replay-user-messages",
    "--model",
    "sonnet",
  ];
  const diagnostics = openSync(join(root, `${phase}.stderr`), "w", 0o600);
  let child;
  try {
    child = spawn(binary, args, {
      cwd: join(root, "work"),
      env,
      stdio: ["pipe", "pipe", diagnostics],
    });
  } finally {
    closeSync(diagnostics);
  }
  const exited = new Promise((resolve) => {
    child.once("error", () => resolve({ error: true }));
    child.once("close", (code, signal) => resolve({ code, signal }));
  });
  const lines = createInterface({ input: child.stdout, crlfDelay: Infinity });
  const frames = lines[Symbol.asyncIterator]();
  // A failed write is reported by its callback, including an early exit (EPIPE).
  child.stdin.on("error", () => {});
  const deadline = performance.now() + 90_000;

  function send(frame) {
    return new Promise((resolve, reject) => {
      child.stdin.write(JSON.stringify(frame) + "\n", (error) => {
        if (error)
          reject(new Error(`${phase}: could not write to Claude stdin`));
        else resolve();
      });
    });
  }

  async function receive(stage) {
    const timeout = Math.min(32_000, deadline - performance.now());
    const message = `${phase}: timed out waiting for ${stage}`;
    if (timeout <= 0) throw new Error(message);
    const line = await bounded(frames.next(), timeout, message);
    if (line.done)
      throw new Error(
        `${phase}: Claude closed output while waiting for ${stage}`,
      );
    const frame = JSON.parse(line.value);
    const kept = retainFrame(frame);
    if (kept) records.push({ recording: phase, frame: kept });
    return frame;
  }

  try {
    const init = `init-${phase}`;
    await send({
      type: "control_request",
      request_id: init,
      request: { subtype: "initialize" },
    });
    while (true) {
      const frame = await receive("initialize response");
      if (
        frame.type !== "control_response" ||
        frame.response.request_id !== init
      )
        continue;
      if (frame.response.subtype !== "success")
        throw new Error(`${phase}: initialization refused`);
      break;
    }

    for (const uuid of prompts) {
      await send({
        type: "user",
        uuid,
        session_id: SESSION,
        parent_tool_use_id: null,
        client_composed: true,
        message: { role: "user", content: PROMPT },
      });
      while (true) {
        const frame = await receive("turn result");
        if (frame.type === "control_request") {
          const request = frame.request;
          if (
            request.subtype !== "can_use_tool" ||
            request.tool_name !== "Bash"
          ) {
            throw new Error(`${phase}: unexpected permission request`);
          }
          await send({
            type: "control_response",
            response: {
              subtype: "success",
              request_id: frame.request_id,
              response: { behavior: "deny", message: "Recording denial." },
            },
          });
        }
        if (frame.type === "result") break;
      }
      while (true) {
        const frame = await receive("idle state after the turn result");
        if (
          frame.type === "system" &&
          frame.subtype === "session_state_changed" &&
          frame.state === "idle"
        )
          break;
      }
    }

    child.stdin.end();
    const result = await bounded(
      exited,
      12_000,
      `${phase}: Claude did not exit after stdin closed`,
    );
    if (result.error) throw new Error(`${phase}: could not launch Claude`);
    if (result.code !== 0)
      throw new Error(
        `${phase}: Claude exited with ${result.signal ?? result.code}`,
      );
  } finally {
    lines.close();
    if (child.pid && child.exitCode === null && child.signalCode === null) {
      child.kill("SIGKILL");
      await bounded(
        exited,
        5_000,
        `${phase}: Claude did not exit after SIGKILL`,
      );
    }
  }

  if (
    !records.some(
      ({ frame }) => frame.subtype === "init" && frame.session_id === SESSION,
    )
  ) {
    throw new Error(`${phase}: missing session init`);
  }
  const replayed = records
    .filter(({ frame }) => frame.type === "user")
    .map(({ frame }) => frame.uuid);
  if (JSON.stringify(replayed) !== JSON.stringify(prompts)) {
    throw new Error(
      `${phase}: replayed user IDs differ from the submitted IDs`,
    );
  }
  return records;
}

async function record(binary, version, root, incompatible) {
  const home = join(root, "home");
  const work = join(root, "work");
  const tmp = join(root, "tmp");
  for (const directory of [home, work, tmp])
    mkdirSync(directory, { recursive: true, mode: 0o700 });
  const hooks = join(root, "hooks.jsonl");
  const command = [process.execPath, import.meta.filename, "hook", hooks]
    .map((arg) => `'${arg.replaceAll("'", "'\\''")}'`)
    .join(" ");
  const settings = {
    permissions: { ask: ["Bash"] },
    hooks: Object.fromEntries(
      HOOK_EVENTS.map((event) => [
        event,
        [{ hooks: [{ type: "command", command }] }],
      ]),
    ),
  };
  writeFileSync(join(root, "settings.json"), JSON.stringify(settings));

  const { server, state } = fakeModel();
  const listening = once(server, "listening");
  server.listen(0, "127.0.0.1");
  await listening;
  const env = {
    PATH: "/usr/bin:/bin",
    HOME: home,
    USER: "recording",
    TMPDIR: tmp,
    XDG_CONFIG_HOME: join(home, ".config"),
    XDG_DATA_HOME: join(home, ".local/share"),
    XDG_CACHE_HOME: join(home, ".cache"),
    CLAUDE_CONFIG_DIR: join(home, ".claude"),
    ANTHROPIC_BASE_URL: `http://127.0.0.1:${server.address().port}`,
    ANTHROPIC_API_KEY: "fake-key-for-loopback",
    CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
    CLAUDE_CODE_SDK_READS_SESSION_STATE: "1",
    DISABLE_AUTOUPDATER: "1",
    DISABLE_TELEMETRY: "1",
    DISABLE_ERROR_REPORTING: "1",
  };
  const records = [];
  try {
    const result = await run(binary, ["--version"], {
      cwd: work,
      env,
      timeout: 15_000,
      killSignal: "SIGKILL",
    }).catch(() => {
      throw new Error("Could not read the installed Claude Code version");
    });
    if (result.stdout.trim().split(/\s+/, 1)[0] !== version) {
      throw new Error("Installed Claude Code reported a different version");
    }
    for (const [phase, prompts] of Object.entries(PHASES)) {
      records.push(...(await launch(binary, env, root, phase, prompts)));
      console.log(
        `Recorded ${phase}: ${prompts.length} managed turn(s) with Claude Code ${version}`,
      );
    }
  } finally {
    server.close();
    server.closeAllConnections();
  }

  const hookRecords = readJsonl(hooks);
  const starts = hookRecords.filter(
    (hook) => hook.hook_event_name === "SessionStart",
  );
  if (
    starts.length !== 2 ||
    starts[0].source !== "startup" ||
    starts[1].source !== "resume"
  ) {
    throw new Error("Missing startup or resume SessionStart hook");
  }
  if (
    !state.offeredTool ||
    !hookRecords.some((hook) => hook.hook_event_name === "PermissionRequest")
  ) {
    throw new Error("The recording did not exercise Bash permission hooks");
  }
  records.push(...hookRecords.map((hook) => ({ hook })));

  const projects = join(home, ".claude/projects");
  const transcripts = globSync(`**/${SESSION}.jsonl`, { cwd: projects });
  if (transcripts.length !== 1)
    throw new Error(
      "Expected one saved transcript for the new and resumed session",
    );
  const transcript = readJsonl(join(projects, transcripts[0]))
    .filter(
      (event) => event.type === "user" && event.message?.content === PROMPT,
    )
    .map((event) => pick(event, "type", "uuid", "sessionId"));
  const submitted = [...PHASES.new, ...PHASES.resume];
  if (
    JSON.stringify(transcript.map((event) => event.uuid)) !==
    JSON.stringify(submitted)
  ) {
    throw new Error("Transcript user IDs differ from the submitted IDs");
  }

  if (incompatible) {
    const result = records.find(({ frame }) => frame?.type === "result")?.frame;
    if (
      !result ||
      !CORRELATIONS.some((field) => Object.hasOwn(result, field))
    ) {
      throw new Error("The real result already lacks correlation fields");
    }
    for (const field of CORRELATIONS) delete result[field];
    console.log(
      "Removed correlation fields from the first recorded result to exercise replay rejection",
    );
  }

  writeJsonl(join(root, "managed-stream.jsonl"), records);
  writeJsonl(join(root, "managed-transcript.jsonl"), transcript);
  console.log(
    `Saved ${records.length} stream and hook records and ${transcript.length} transcript records`,
  );
}

const [binary, version, directory, incompatible] = process.argv.slice(2);
try {
  if (binary === "hook") await recordHook(version);
  else if (binary && version && directory)
    await record(binary, version, directory, incompatible === "true");
  else
    throw new Error(
      "Expected the Claude binary, version and recording directory",
    );
} catch (error) {
  console.error(
    error instanceof SyntaxError
      ? "Invalid JSON in the Claude recording"
      : error.message,
  );
  process.exitCode = 1;
}
