import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { existsSync } from "node:fs";
import { mkdtemp, readFile, rename, rm, writeFile } from "node:fs/promises";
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

const refusalRows = ["balance-start", "auth-live", "spend-limit"];

async function caseRun(executable, binary, mode, row) {
  const dir = await mkdtemp(join(process.env.TMPDIR, "fixture-"));
  const observation = join(dir, "counts.json");
  const admission = join(dir, "admission");
  const hookTrace = join(dir, "hooks.log");
  const revoked = join(dir, "revoked");
  const authRow = refusalRows.includes(row);
  const spendReply = row === "spend-limit"
    ? await readFile(process.env.ADE_1089_SPEND_REPLY, "utf8")
    : null;
  const seed = randomUUID();
  const key = `sk-ant-api03-probe-${seed}`;
  const foreign = `sk-ant-api03-foreign-${seed}`;
  const counters = Object.fromEntries(["A", "B"].map((name) => [
    name, { requests: 0, messages: 0, owned: 0, foreign: 0, rejected: 0 },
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
    if (authRow) await writeFile(hookTrace, "", { mode: 0o600 });
    for (const [name, port] of [["A", 47124], ["B", 47125]]) {
      const server = createServer(async (request, response) => {
        const receivedAt = Date.now();
        const count = counters[name];
        const path = request.url.split("?")[0];
        const showed = (value) => request.headers["x-api-key"] === value ||
          request.headers.authorization === `Bearer ${value}`;
        const authorized = showed(key);
        const trace = (endpoint, status) => {
          if (authRow) console.log(
            `${row} at_ms=${receivedAt} server=${name} endpoint=${endpoint} status=${status} fixture-key=${authorized}`,
          );
        };
        if (path === "/v1/models" && name === "A") {
          // The enrollment request is separate from any client launch request.
          request.resume();
          const result = {
            data: [{ id: model, display_name: "Probe Sonnet", type: "model" }],
            has_more: false,
          };
          response.writeHead(authorized ? 200 : 401, { "content-type": "application/json" });
          response.end(JSON.stringify(result));
          trace("models", authorized ? 200 : 401);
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
            const reject = !authorized || row === "balance-start" || spendReply !== null ||
              (row === "auth-live" && existsSync(revoked));
            if (reject) count.rejected++;
            await save();
            const status = !authorized ? 401 : spendReply !== null ? 429 : row === "balance-start" ? 400 : 401;
            trace("messages", reject ? status : 200);
            if (reject) {
              response.writeHead(status, { "content-type": "application/json" });
              response.end(status === 429 ? spendReply : JSON.stringify({
                type: "error",
                error: status === 400
                  ? { type: "invalid_request_error",
                      message: "Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or purchase credits." }
                  : { type: "authentication_error", message: "Fixture rejected this API key." },
              }));
            } else transcripts(JSON.parse(body), response);
          } else {
            await save();
            trace("other", 404);
            response.writeHead(404).end();
          }
        } catch {
          trace("invalid", "closed");
          response.destroy();
        }
      });
      server.on("clientError", (_, socket) => {
        counters[name].requests++;
        if (authRow) console.log(`${row} at_ms=${Date.now()} server=${name} invalid-request`);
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
      ...(authRow ? { ADE_924_PROBE_HOOK_TRACE: hookTrace, ADE_924_PROBE_REVOKED: revoked } : {}),
      DISABLE_AUTOUPDATER: "1",
      DISABLE_TELEMETRY: "1",
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      ...(row === "inherited" ? { ANTHROPIC_BASE_URL: "http://127.0.0.1:47125" } : {}),
    };
    const child = spawn(executable, [
      "--ignored", "--exact", "--nocapture",
      "owned_claude_launch_probe::linked_key_turn_uses_the_real_ade_launch",
    ], { env, stdio: ["ignore", "pipe", "pipe"] });
    const chunks = [];
    const errors = [];
    child.stdout.on("data", (data) => chunks.push(data));
    child.stderr.on("data", (data) => errors.push(data));
    const [exit] = await once(child, "close");
    const output = Buffer.concat(chunks).toString();
    const resultPrefix = authRow ? "observed" : "fixed";
    const result = output.split("\n").find((line) => line.startsWith(`${row} ${resultPrefix}=`));
    if (authRow) {
      const hooks = await readFile(hookTrace, "utf8");
      for (const line of hooks.split("\n"))
        if (/^at_ms=\d+ hook=[A-Za-z]+ error=[a-z_]+$/u.test(line)) console.log(`${row} ${line}`);
    }
    for (const line of output.split("\n")) {
      if (/^(?:balance-start|spend-limit) record(?:=[a-z_]+| type=[a-z_]+ subtype=[a-z_]+ api_status=(?:none|[1-5][0-9]{2}) error=[a-z_]+ message_error=[a-z_]+ is_api_error=(?:true|false) credit_balance=(?:true|false) spend_code=(?:true|false))$/u.test(line))
        console.log(line);
    }
    if (result && /^[a-z0-9_/= -]+$/iu.test(result)) console.log(result);
    else {
      for (const line of output.split("\n")) {
        if (/^ADE924 (?:stage=[a-z-]+|start=[a-z-]+ ok=(?:true|false) code=[a-z_.]+ reason=[a-z_.]+ field=[a-z_.]+ kind=[a-z_.]+ host=[a-z0-9.-]+ pointer=[a-z0-9_/]+ detail_names=[a-z_.,]*)$/u.test(line))
          console.log(line);
      }
      const stderr = Buffer.concat(errors).toString();
      const panic = stderr.match(/panicked at (crates\/ade-core\/[a-zA-Z_0-9/.-]+:\d+:\d+):\n([^\n]*)/u);
      if (panic) {
        const reportable = [
          "unadmitted account did not hit card 2 refusal",
          "synthetic enrollment refused",
          "unknown fixture row",
        ];
        const message = reportable.includes(panic[2]) ? ` ${panic[2]}` : "";
        console.log(`panic at ${panic[1]}${message}`);
      }
      console.log(`${row} ${mode} failed (missing case tally, exit=${exit ?? "signal"})`);
    }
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
  const [executable, binary, selection, row] = process.argv.slice(2);
  const authRow = refusalRows.includes(selection);
  const mode = authRow ? "pinned" : selection;
  if (!binary || !["pinned", "control"].includes(mode) || process.getuid() === 0)
    throw new Error("FixtureArgs");
  const rows = authRow ? [selection] : ["project", "inherited", "foreign-key", "foreign-token", "provider", "live"];
  if (row && !rows.includes(row)) throw new Error("FixtureRow");
  const selected = row ? [row] : rows;
  let passed = 0;
  for (const row of selected) if (await caseRun(executable, binary, mode, row)) passed++;
  console.log(`${mode}: ${passed} of ${selected.length} real-core rows verified`);
  if (passed !== selected.length) process.exitCode = 1;
} catch (error) {
  console.log(`fixture failed: ${error?.name === "Error" ? "Error" : "HarnessError"}`);
  process.exitCode = 1;
}
