import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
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

function codexResponse(response) {
  const id = randomUUID();
  const events = [
    { type: "response.created", response: { id } },
    {
      type: "response.output_item.done",
      item: {
        type: "message",
        role: "assistant",
        id,
        content: [{ type: "output_text", text: answer }],
      },
    },
    {
      type: "response.completed",
      response: {
        id,
        usage: {
          input_tokens: 1,
          output_tokens: 1,
          total_tokens: 2,
          input_tokens_details: null,
          output_tokens_details: null,
        },
      },
    },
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

const json = (response, status, body) => {
  response.writeHead(status, { "content-type": "application/json" });
  response.end(JSON.stringify(body));
};

async function measure(executable, binary, client, version, mode) {
  const dir = await mkdtemp(join(process.env.TMPDIR, "key-cache-"));
  const helperTrace = join(dir, "helper-times");
  const observation = join(dir, "counts.json");
  const rejectedMarker = join(dir, "reject");
  const seed = randomUUID();
  const old =
    client === "codex" ? `sk-probe-${seed}` : `sk-ant-api03-probe-${seed}`;
  const replacement = `${old}-next`;
  const counts = { old: 0, new: 0, foreign: 0, rejected: 0, b: 0 };
  const times = [];
  const servers = [];
  let saves = Promise.resolve();
  const save = () => {
    const snapshot = JSON.stringify(counts);
    saves = saves.then(async () => {
      const temporary = `${observation}.next`;
      await writeFile(temporary, snapshot, { mode: 0o600 });
      await rename(temporary, observation);
    });
    return saves;
  };
  try {
    await writeFile(helperTrace, "", { mode: 0o600 });
    for (const [name, port] of [
      ["A", 47124],
      ["B", 47125],
    ]) {
      const server = createServer(async (request, response) => {
        try {
          if (name === "B") {
            counts.b++;
            await save();
            request.resume();
            response.writeHead(500).end();
            return;
          }
          const supplied = (key) =>
            request.headers["x-api-key"] === key ||
            request.headers.authorization === `Bearer ${key}`;
          const label = supplied(old)
            ? "old"
            : supplied(replacement)
              ? "new"
              : "foreign";
          const path = request.url.split("?")[0];
          if (path === "/v1/models") {
            request.resume();
            const models =
              client === "codex"
                ? {
                    object: "list",
                    data: [{ object: "model", id: "gpt-6-sol" }],
                  }
                : {
                    data: [
                      {
                        id: model,
                        display_name: "Probe Sonnet",
                        type: "model",
                      },
                    ],
                    has_more: false,
                  };
            json(response, label === "foreign" ? 401 : 200, models);
            return;
          }
          const inference =
            client === "codex" ? "/v1/responses" : "/v1/messages";
          if (path !== inference || request.method !== "POST") {
            request.resume();
            response.writeHead(404).end();
            return;
          }
          const at = Date.now();
          let body = "";
          request.setEncoding("utf8");
          for await (const chunk of request) {
            body += chunk;
            if (body.length > 2_000_000) throw new Error("Oversize");
          }
          const reject =
            mode === "401" &&
            (await readFile(rejectedMarker).then(
              () => true,
              () => false,
            ));
          counts[label]++;
          if (reject && label !== "foreign") counts.rejected++;
          times.push({ at, label, rejected: reject || label === "foreign" });
          await save();
          if (reject || label === "foreign") {
            json(response, 401, {
              error: {
                message: "Synthetic credential refused",
                type: "invalid_request_error",
                code: "invalid_api_key",
              },
            });
          } else if (client === "codex") {
            codexResponse(response);
          } else {
            transcripts(JSON.parse(body), response);
          }
        } catch {
          response.destroy();
        }
      });
      server.on("clientError", (_, socket) => {
        if (name === "B") {
          counts.b++;
          void save();
        }
        socket.destroy();
      });
      server.listen(port, "127.0.0.1");
      servers.push(server);
      await once(server, "listening");
    }
    const env = {
      ...process.env,
      ADE_924_PROBE_ADMISSION: join(dir, "admission"),
      ADE_924_PROBE_BINARY: binary,
      ADE_924_PROBE_DIRECTORY: dir,
      ADE_924_PROBE_HELPER_TRACE: helperTrace,
      ADE_924_PROBE_MODE: mode,
      ADE_924_PROBE_SEED: seed,
      DISABLE_AUTOUPDATER: "1",
      DISABLE_TELEMETRY: "1",
      CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
      ...(client === "claude" ? { VERSION: version, ADE_CLAUDE: binary } : {}),
      ...(client === "claude" && mode === "60s"
        ? { CLAUDE_CODE_API_KEY_HELPER_TTL_MS: "60000" }
        : {}),
    };
    const child = spawn(
      executable,
      [
        "--ignored",
        "--exact",
        "--nocapture",
        "owned_key_cache_through_the_real_client",
      ],
      { env, stdio: ["ignore", "pipe", "pipe"] },
    );
    const chunks = [];
    const errors = [];
    child.stdout.on("data", (data) => chunks.push(data));
    child.stderr.on("data", (data) => errors.push(data));
    const [exit] = await once(child, "close");
    const output = Buffer.concat(chunks).toString();
    for (const line of output.split("\n")) {
      if (line.startsWith("cache-dialogue-reply ")) {
        console.log(
          line
            .replaceAll(replacement, "[synthetic key]")
            .replaceAll(old, "[synthetic key]")
            .replaceAll(seed, "[synthetic value]")
            .replaceAll(dir, "[fixture directory]"),
        );
        continue;
      }
      if (
        /^(?:cache sample turn=\d+ at-ms=\d+|cache-(?:stage [a-z-]+|rotation same-process=true turns=\d+ old=\d+ new=\d+ B=0|401 bound=true ended=(?:true|false) signed=\d+ typed-completion=(?:true|false) typed-other=(?:true|false)))$/u.test(
          line,
        )
      ) {
        console.log(line);
      }
    }
    const panic = Buffer.concat(errors)
      .toString()
      .match(/panicked at (crates\/ade-core\/[a-zA-Z_0-9/.-]+:\d+:\d+):/u);
    if (panic) console.log(`fixture panic at ${panic[1]}`);
    const replacedAt = Number(
      await readFile(join(dir, "replaced-at"), "utf8").catch(() => "0"),
    );
    const zero = replacedAt || times[0]?.at || Date.now();
    const signed = times.filter(({ label }) => label !== "foreign");
    const lastOld = signed.findLast(({ label }) => label === "old")?.at;
    const firstNew = signed.find(({ label }) => label === "new")?.at;
    const relative = (at) =>
      at === undefined ? "not-observed" : String(at - zero);
    const helper = (await readFile(helperTrace, "utf8"))
      .trim()
      .split("\n")
      .flatMap((line) => {
        const match = /^(\d+) (old|new)$/u.exec(line);
        return match ? [{ at: Number(match[1]), label: match[2] }] : [];
      });
    console.log(
      `cache ${client} ${mode} time-zero=${replacedAt ? "replacement-receipt" : "first-request"} sample=5s`,
    );
    for (const { at, label, rejected } of times)
      console.log(
        `request at_ms=${relative(at)} credential=${label} status=${rejected ? 401 : 200}`,
      );
    for (const { at, label } of helper)
      console.log(`helper at_ms=${relative(at)} credential=${label}`);
    console.log(
      `last-old-ms=${relative(lastOld)} first-new-ms=${relative(firstNew)} old=${counts.old} new=${counts.new} foreign=${counts.foreign} rejected=${counts.rejected} B=${counts.b}`,
    );
    if (
      exit !== 0 ||
      !output.includes("test result: ok. 1 passed; 0 failed") ||
      !helper.some(({ label }) => label === "old") ||
      counts.b ||
      counts.foreign
    ) {
      process.exitCode = 1;
    }
  } finally {
    await Promise.all(
      servers.map(
        (server) =>
          new Promise((resolve) => {
            server.close(resolve);
            server.closeAllConnections();
          }),
      ),
    );
    await saves;
    await rm(dir, { recursive: true, force: true });
  }
}

try {
  const [executable, binary, client, version, mode] = process.argv.slice(2);
  if (
    !executable ||
    !binary ||
    !/^\d+\.\d+\.\d+$/u.test(version) ||
    !["claude", "codex"].includes(client) ||
    !["default", "60s", "401"].includes(mode) ||
    process.getuid() === 0
  ) {
    throw new Error("FixtureArgs");
  }
  await measure(executable, binary, client, version, mode);
} catch (error) {
  console.log(
    `fixture failed: ${error?.name === "Error" ? "Error" : "HarnessError"}`,
  );
  process.exitCode = 1;
}
