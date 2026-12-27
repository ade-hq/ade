import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, rename, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { join } from "node:path";

const model = "claude-sonnet-4-6";
const answer = "stand-in-ok";

function transcripts(request, response) {
  const usage = { input_tokens: 1, output_tokens: 1 };
  const block = { type: "text", text: answer };
  const delta = { stop_reason: "end_turn", stop_sequence: null };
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
  if (request.stream !== true) {
    response.writeHead(200, { "content-type": "application/json" });
    response.end(JSON.stringify({ ...message, ...delta, content: [block] }));
    return;
  }
  const events = [
    { type: "message_start", message },
    {
      type: "content_block_start",
      index: 0,
      content_block: { ...block, text: "" },
    },
    {
      type: "content_block_delta",
      index: 0,
      delta: { type: "text_delta", text: answer },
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

async function caseRun(executable, binary, mode, row) {
  const dir = await mkdtemp(join(process.env.TMPDIR, "fixture-"));
  const observation = join(dir, "counts.json");
  const admission = join(dir, "admission");
  const seed = randomUUID();
  const key = `sk-ant-api03-probe-${seed}`;
  const foreign = `sk-ant-api03-foreign-${seed}`;
  const counters = Object.fromEntries(["A", "B"].map((name) => [
    name, { requests: 0, messages: 0, owned: 0, foreign: 0 },
  ]));
  let saves = Promise.resolve();
  const servers = [];
  const save = () => {
    const snapshot = JSON.stringify(counters);
    saves = saves.then(async () => {
      const temporary = `${observation}.next`;
      await writeFile(temporary, snapshot, { mode: 0o600 });
      await rename(temporary, observation);
    });
    return saves;
  };
  try {
    for (const [name, port] of [["A", 47124], ["B", 47125]]) {
      const server = createServer(async (request, response) => {
        const count = counters[name];
        const path = request.url.split("?")[0];
        const showed = (value) => request.headers["x-api-key"] === value ||
          request.headers.authorization === `Bearer ${value}`;
        const authorized = showed(key);
        if (path === "/v1/models" && name === "A") {
          // The enrollment request is separate from any client launch request.
          request.resume();
          const result = {
            data: [{ id: model, display_name: "Probe Sonnet", type: "model" }],
            has_more: false,
          };
          response.writeHead(authorized ? 200 : 401, { "content-type": "application/json" });
          response.end(JSON.stringify(result));
          return;
        }
        count.requests++;
        if (showed(foreign)) count.foreign++;
        try {
          let body = "";
          request.setEncoding("utf8");
          for await (const chunk of request) {
            body += chunk;
            if (body.length > 2_000_000) throw new Error("Oversize");
          }
          if (path === "/v1/messages" && request.method === "POST") {
            count.messages++;
            if (authorized) count.owned++;
            await save();
            if (authorized) transcripts(JSON.parse(body), response);
            else response.writeHead(401).end();
          } else {
            await save();
            response.writeHead(404).end();
          }
        } catch {
          response.destroy();
        }
      });
      server.on("clientError", (_, socket) => {
        counters[name].requests++;
        void save();
        socket.destroy();
      });
      server.listen(port, "127.0.0.1");
      servers.push(server);
      await once(server, "listening");
    }
    const env = {
      ...process.env,
      ADE_CLAUDE: binary,
      ADE_924_PROBE_ADMISSION: admission,
      ADE_924_PROBE_OBSERVATIONS: observation,
      ADE_924_PROBE_MODE: mode,
      ADE_924_PROBE_ROW: row,
      ADE_924_PROBE_SEED: seed,
      DISABLE_AUTOUPDATER: "1",
      DISABLE_TELEMETRY: "1",
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      ...(row === "inherited" ? { ANTHROPIC_BASE_URL: "http://127.0.0.1:47125" } : {}),
    };
    const child = spawn(executable, [
      "--ignored", "--exact", "--nocapture",
      "owned_claude_launch_probe::linked_key_turn_uses_the_real_ade_launch",
    ], { env, stdio: ["ignore", "pipe", "ignore"] });
    const chunks = [];
    child.stdout.on("data", (data) => chunks.push(data));
    const [exit] = await once(child, "close");
    const output = Buffer.concat(chunks).toString();
    const result = output.split("\n").find((line) => line.startsWith(`${row} fixed=`));
    if (result && /^[a-z0-9_/= -]+$/iu.test(result)) console.log(result);
    else console.log(output.split("\n").filter((line) => /^ADE924 stage=[a-z-]+$/u.test(line)).at(-1) ?? "stage unknown", `${row} ${mode} failed (missing case tally)`);
    if (exit !== 0 || !output.includes("test result: ok. 1 passed; 0 failed") || !result)
      return false;
    return true;
  } finally {
    await Promise.all(servers.map((server) => new Promise((resolve) => {
      server.close(resolve);
      server.closeAllConnections();
    })));
    await saves;
    await rm(dir, { recursive: true, force: true });
  }
}

try {
  const [executable, binary, mode] = process.argv.slice(2);
  if (!binary || !["pinned", "control"].includes(mode) || process.getuid() === 0)
    throw new Error("FixtureArgs");
  const rows = ["project", "inherited", "foreign-key", "foreign-token", "provider", "live"];
  let passed = 0;
  for (const row of rows) if (await caseRun(executable, binary, mode, row)) passed++;
  console.log(`${mode}: ${passed} of ${rows.length} real-core rows verified`);
  if (passed !== rows.length) process.exitCode = 1;
} catch (error) {
  console.log(`fixture failed: ${error?.name === "Error" ? "Error" : "HarnessError"}`);
  process.exitCode = 1;
}
