import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";

const model = "claude-sonnet-4-6";
const notice = "ADE inbox notice: You have unread role mail.";
const json = (response, code, body) => {
  response.writeHead(code, { "content-type": "application/json" });
  response.end(JSON.stringify(body));
};

function reply(request, response, command) {
  const usage = { input_tokens: 1, output_tokens: 1 };
  const text = "stand-in-ok";
  const tool = command && {
    type: "tool_use",
    id: `toolu_${randomUUID().replaceAll("-", "")}`,
    name: "Bash",
    input: {
      command,
      description: "Read or acknowledge the fixture role mail",
    },
  };
  const delta = {
    stop_reason: tool ? "tool_use" : "end_turn",
    stop_sequence: null,
  };
  const message = {
    id: `msg_${randomUUID()}`,
    type: "message",
    role: "assistant",
    model,
    stop_reason: null,
    stop_sequence: null,
    content: [],
    usage,
  };
  if (!request.stream) {
    return json(response, 200, {
      ...message,
      ...delta,
      content: [tool || { type: "text", text }],
    });
  }
  const events = [
    { type: "message_start", message },
    {
      type: "content_block_start",
      index: 0,
      content_block: tool ? { ...tool, input: {} } : { type: "text", text: "" },
    },
    {
      type: "content_block_delta",
      index: 0,
      delta: tool
        ? { type: "input_json_delta", partial_json: JSON.stringify(tool.input) }
        : { type: "text_delta", text },
    },
    { type: "content_block_stop", index: 0 },
    { type: "message_delta", usage, delta },
    { type: "message_stop" },
  ];
  response.writeHead(200, { "content-type": "text/event-stream" });
  response.end(
    events
      .map(
        (event) => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`,
      )
      .join(""),
  );
}

async function readIds(file) {
  for (let attempt = 0; attempt < 150; attempt++) {
    if (existsSync(file)) {
      const ids = JSON.parse(await readFile(file, "utf8"));
      if (ids.length > 0 && ids.every((id) => /^[a-f0-9-]{36}$/u.test(id)))
        return ids;
      throw new Error("FixtureIdShape");
    }
    await delay(20);
  }
  throw new Error("MissingFixtureIds");
}

function tally(ids, last) {
  const results = Array.isArray(last)
    ? last.filter((entry) => entry.type === "tool_result")
    : [];
  const text = JSON.stringify(results);
  return ids.map((id) => text.split(id).length - 1);
}

const [executable, binary, mode] = process.argv.slice(2);
if (!["wake", "control"].includes(mode)) throw new Error("UnknownMode");
const dir = await mkdtemp(join(process.env.TMPDIR, "mail-wake-"));
const path = (name) => join(dir, name);
const seed = randomUUID();
const firstKey = `sk-ant-api03-probe-${seed}`;
const nextKey = `sk-ant-api03-probe-${seed}-next`;
const counts = {
  a: 0,
  b: 0,
  old: 0,
  next: 0,
  unsigned: 0,
  rejected: 0,
  before: [],
  after: [],
  empty: false,
  wakeRequests: 0,
  staleAfter: 0,
  phase: "ready",
};
let phase = "ready";
let pending = Promise.resolve();
const save = () => {
  counts.phase = phase;
  const snapshot = JSON.stringify(counts);
  pending = pending.then(async () => {
    await writeFile(path("counts.next"), snapshot, { mode: 0o600 });
    await rename(path("counts.next"), path("counts.json"));
  });
  return pending;
};
const servers = [];

try {
  await writeFile(path("hooks"), "", { mode: 0o600 });
  await save();
  for (const [side, port] of [
    ["A", 47124],
    ["B", 47125],
  ]) {
    const server = createServer(async (request, response) => {
      try {
        if (side === "B") {
          counts.b++;
          await save();
          return json(response, 404, {});
        }
        const showed = (key) =>
          request.headers["x-api-key"] === key ||
          request.headers.authorization === `Bearer ${key}`;
        const old = showed(firstKey);
        const fresh = showed(nextKey);
        const route = request.url.split("?")[0];
        if (route === "/v1/models") {
          request.resume();
          return json(response, old || fresh ? 200 : 401, {
            data: [{ id: model, display_name: "Probe Sonnet", type: "model" }],
            has_more: false,
          });
        }
        if (route !== "/v1/messages" || request.method !== "POST") {
          request.resume();
          return json(response, 404, {});
        }
        counts.a++;
        if (old) counts.old++;
        else if (fresh) counts.next++;
        else counts.unsigned++;
        const repaired = existsSync(path("replacement"));
        if (repaired) counts.wakeRequests++;
        if (repaired && old) counts.staleAfter++;
        let body = "";
        request.setEncoding("utf8");
        for await (const chunk of request) {
          body += chunk;
          if (body.length > 2_000_000) throw new Error("Oversize");
        }
        const wire = JSON.parse(body);
        const last = wire.messages?.at(-1)?.content;
        if (
          phase === "ready" &&
          existsSync(path("arm")) &&
          JSON.stringify(last)?.includes(notice)
        ) {
          phase = "claiming";
          await save();
          return reply(wire, response, "ade --json mail inbox");
        }
        if (phase === "claiming") {
          counts.before = tally(await readIds(path("first.json")), last);
          phase = "refusing";
        }
        const refuses = repaired ? !fresh : !old || phase === "refusing";
        const time = Date.now();
        console.log(
          `request at_ms=${time} side=A credential=${old ? "first" : fresh ? "next" : "none"} status=${refuses ? 401 : 200} phase=${phase}`,
        );
        if (refuses) {
          counts.rejected++;
          await save();
          return json(response, 401, {
            type: "error",
            error: {
              type: "authentication_error",
              message: "Fixture rejected this API key.",
            },
          });
        }
        let command;
        if (
          repaired &&
          phase === "refusing" &&
          JSON.stringify(last)?.includes(notice)
        ) {
          phase = "redelivering";
          command = "ade --json mail inbox";
        } else if (phase === "redelivering") {
          const ids = await readIds(path("held.json"));
          counts.after = tally(ids, last);
          phase = "acknowledging";
          command = `ade --json mail ack ${ids.join(" ")}`;
        } else if (phase === "acknowledging") {
          phase = "checking-empty";
          command = "ade --json mail inbox";
        } else if (phase === "checking-empty") {
          counts.empty = tally(await readIds(path("held.json")), last).every(
            (count) => count === 0,
          );
          phase = "complete";
        }
        await save();
        reply(wire, response, command);
      } catch (error) {
        console.log(
          `stand-in failure ${error instanceof Error ? error.name : "Error"}`,
        );
        response.destroy();
      }
    });
    server.on("clientError", (_, socket) => {
      if (side === "B") counts.b++;
      void save();
      socket.destroy();
    });
    server.listen(port, "127.0.0.1");
    servers.push(server);
    await once(server, "listening");
  }
  const child = spawn(
    executable,
    [
      "--ignored",
      "--exact",
      "--nocapture",
      "owned_claude_launch_probe::linked_key_mail_wakes_in_the_same_managed_dialogue",
    ],
    {
      env: {
        ...process.env,
        ADE_CLAUDE: binary,
        VERSION: "2.1.358",
        ADE_924_PROBE_ADMISSION: path("admission"),
        ADE_924_PROBE_HOOK_TRACE: path("hooks"),
        ADE_924_PROBE_DIRECTORY: dir,
        ADE_924_PROBE_MODE: mode,
        ADE_924_PROBE_SEED: seed,
        DISABLE_AUTOUPDATER: "1",
        DISABLE_TELEMETRY: "1",
        CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      },
      stdio: ["ignore", "pipe", "pipe"],
    },
  );
  const exited = once(child, "close");
  const capture = async (stream) => {
    let output = "";
    for await (const chunk of stream) output += chunk;
    for (const line of output.split("\n")) {
      if (
        /^ADE924 stage=[a-z-]+$/u.test(line) ||
        /^test result: .* passed; .* failed;/u.test(line) ||
        /^running 1 test$/u.test(line) ||
        /panicked at crates\/ade-core\/tests\/fixtures\/owned_claude_launch_probe\.rs:\d+:\d+:/u.test(
          line,
        )
      ) {
        console.log(line);
      }
    }
    return output.includes("test result: ok. 1 passed; 0 failed");
  };
  const captures = Promise.all([capture(child.stdout), capture(child.stderr)]);
  const [exit, signal] = await exited;
  const [passed] = await captures;
  const hooks = (await readFile(path("hooks"), "utf8"))
    .split("\n")
    .filter((line) => /^at_ms=\d+ hook=[A-Za-z_]+ error=[a-z_]+$/u.test(line));
  for (const hook of hooks) console.log(hook);
  console.log(
    `${mode}: exit=${exit ?? signal} tally=${JSON.stringify(counts)}`,
  );
  if (exit !== 0 || !passed || counts.b !== 0) process.exitCode = 1;
} finally {
  for (const server of servers) {
    server.closeAllConnections();
    server.close();
  }
  await pending;
  await rm(dir, { recursive: true, force: true });
}
