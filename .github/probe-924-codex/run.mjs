import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer as httpServer } from "node:http";
import { createServer as socketServer } from "node:net";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";

const origin = "https://api.openai.com/v1";
const answer = "stand-in-ok";
const model = "gpt-6-sol";
const projectModel = "gpt-6.1-sol";

async function listen(server, ...address) {
  server.listen(...address);
  await once(server, "listening");
}

async function helperPeer(path, terminal, key) {
  const count = { requests: 0 };
  const server = socketServer((socket) => {
    let request = Buffer.alloc(0);
    socket.on("error", () => socket.destroy());
    socket.setTimeout(5000, () => socket.destroy());
    socket.on("data", (chunk) => {
      request = Buffer.concat([request, chunk]);
      if (request.length > 1024) return socket.destroy();
      if (request.length < 5 || request.length < 4 + request.readUInt32BE())
        return;
      try {
        const frame = JSON.parse(request.subarray(5).toString());
        if (
          request[4] !== 0 ||
          frame.t !== "account_key_helper" ||
          frame.terminal_id !== terminal ||
          frame.generation !== 1
        )
          return socket.destroy();
        count.requests++;
        const reply = Buffer.alloc(5 + Buffer.byteLength(key));
        reply.writeUInt32BE(reply.length - 4);
        reply[4] = 1;
        reply.write(key, 5);
        socket.end(reply);
      } catch {
        socket.destroy();
      }
    });
  });
  await mkdir(dirname(path), { recursive: true, mode: 0o700 });
  await listen(server, path);
  return { server, count };
}

async function standIn(key) {
  const count = { requests: 0, authorized: 0, messages: 0, projectModel: 0 };
  const server = httpServer(async (request, response) => {
    count.requests++;
    const authorized = request.headers.authorization === `Bearer ${key}`;
    if (authorized) count.authorized++;
    try {
      let body = "";
      request.setEncoding("utf8");
      for await (const chunk of request) {
        body += chunk;
        if (body.length > 2_000_000) throw new Error("Oversize");
      }
      if (request.method !== "POST" || request.url.split("?")[0] !== "/v1/responses") {
        response.writeHead(404).end();
        return;
      }
      if (!authorized) {
        response.writeHead(401).end();
        return;
      }
      const sent = JSON.parse(body);
      count.messages++;
      if (sent.model === projectModel) count.projectModel++;
      const id = randomUUID();
      const events = [
        { type: "response.created", response: { id } },
        {
          type: "response.output_item.done",
          item: {
            type: "message",
            role: "assistant",
            id: `m-${id}`,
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
      response.end(events.map((event) => `event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`).join(""));
    } catch {
      response.destroy();
    }
  });
  server.on("clientError", (_, socket) => {
    count.requests++;
    socket.destroy();
  });
  await listen(server, 0, "127.0.0.1");
  return { server, count, url: `http://127.0.0.1:${server.address().port}/v1` };
}

function serverClient(binary, args, cwd, env, describeFailure) {
  const child = spawn(binary, [...args, "app-server"], {
    cwd,
    env,
    stdio: ["pipe", "pipe", "pipe"],
  });
  const received = [];
  const stderr = [];
  let exit;
  let number = 0;
  const closed = new Promise((resolve) => {
    child.once("close", (code, signal) => {
      exit = code ?? signal ?? "closed";
      resolve();
    });
    child.once("error", (error) => {
      exit = safeName(error.code);
      resolve();
    });
  });
  child.stdin.on("error", () => {});
  const errors = createInterface({ input: child.stderr });
  errors.on("line", (line) => {
    if (stderr.length === 12) stderr.shift();
    stderr.push(line);
  });
  const lines = createInterface({ input: child.stdout });
  lines.on("line", (line) => {
    try {
      received.push(JSON.parse(line));
    } catch {
      // Only the app-server protocol is used as evidence.
    }
  });
  const send = (frame) => child.stdin.write(`${JSON.stringify(frame)}\n`);
  async function next(start, predicate) {
    for (let attempt = 0; attempt < 300; attempt++) {
      const matched = received.slice(start).find(predicate);
      if (matched) return matched;
      if (exit !== undefined) throw new Error("AppServerExited");
      await delay(50);
    }
    throw new Error("AppServerDeadline");
  }
  async function call(method, params) {
    const id = ++number;
    const start = received.length;
    send({ id, method, params });
    const response = await next(start, (item) => item.id === id);
    if (!response.result || response.error) {
      describeFailure(`RPC ${method}`, response.error?.message);
      throw new Error(`Rpc:${method}`);
    }
    return response.result;
  }
  return {
    async start(controlKey, loginOnly = false) {
      await call("initialize", { clientInfo: { name: "ade_probe", version: "1" } });
      send({ method: "initialized" });
      if (controlKey) {
        const before = await call("account/read", { refreshToken: false });
        console.log(`Built-in account with OPENAI_API_KEY alone: ${safeName(before.account?.type ?? "none")}`);
        const login = await call("account/login/start", { type: "apiKey", apiKey: controlKey });
        const after = await call("account/read", { refreshToken: false });
        if (login.type !== "apiKey" || after.account?.type !== "apiKey")
          throw new Error("BuiltInApiKeyNotSelected");
      }
      if (loginOnly) return;
      const result = await call("thread/start", { cwd, approvalPolicy: "never" });
      return result.thread.id;
    },
    async turn(threadId) {
      const start = received.length;
      const result = await call("turn/start", {
        threadId,
        input: [{ type: "text", text: "Reply with the stand-in response." }],
      });
      const completed = await next(
        start,
        (msg) => msg.method === "turn/completed" && msg.params?.turn?.id === result.turn.id,
      );
      if (completed.params.turn.status !== "completed") {
        describeFailure("turn/completed", completed.params.turn.error?.message);
        for (const item of received.slice(start).filter((item) => item.method === "error"))
          describeFailure("error notification", item.params?.error?.message);
        throw new Error("TurnFailed");
      }
      if (!received.slice(start).some((msg) => msg.method === "item/completed" &&
          msg.params?.item?.type === "agentMessage" && msg.params.item.text === answer))
        throw new Error("StandInAnswerMissing");
    },
    async close() {
      child.stdin.end();
      if (await Promise.race([closed.then(() => false), delay(1500, true)]))
        child.kill("SIGKILL");
      await closed;
      return exit;
    },
    reportFailure() {
      for (const line of stderr) describeFailure("stderr", line);
    },
  };
}

async function profileTurn(binary, args, cwd, env, describeFailure) {
  // Both pinned releases accept a config profile in exec, and reject it in app-server.
  const child = spawn(binary, [...args, "exec", "--profile", "alternate", "--json", "-"], {
    cwd, env, stdio: ["pipe", "pipe", "pipe"],
  });
  let answered = false;
  let completed = false;
  const lines = createInterface({ input: child.stdout });
  lines.on("line", (line) => {
    try {
      const event = JSON.parse(line);
      if (event.type === "error" || event.type === "turn.failed")
        describeFailure(event.type, event.error?.message ?? event.message);
      if (event.type === "turn.completed") completed = true;
      if (event.type === "item.completed" && event.item?.type === "agent_message")
        answered ||= event.item.text === answer;
    } catch {
      // Ignore non-protocol output.
    }
  });
  const errors = createInterface({ input: child.stderr });
  errors.on("line", (line) => describeFailure("exec stderr", line));
  child.stdin.on("error", () => {});
  child.stdin.end("Reply with the stand-in response.\n");
  const deadline = setTimeout(() => child.kill("SIGKILL"), 30_000);
  try {
    const [status, signal] = await once(child, "close");
    if (status !== 0) throw new Error(`ProfileExecExit:${status ?? signal}`);
    if (!completed || !answered) throw new Error("StandInAnswerMissing");
  } finally {
    clearTimeout(deadline);
  }
}

function safeName(value) {
  return typeof value === "string" && /^[a-zA-Z0-9_:/-]{1,64}$/u.test(value)
    ? value
    : "Error";
}

async function run(binary, initialArgs, row, pinned) {
  const root = await mkdtemp(join(process.env.HOME, "c-"));
  const home = join(root, "home");
  const config = join(root, "codex");
  const project = join(root, "project");
  const runtime = join(root, "run");
  const key = `stand-in-${randomUUID()}`;
  const terminal = randomUUID();
  const servers = [];
  const programs = [];
  const label = `${pinned ? "product-args" : "control"} ${row}`;
  const describeFailure = (where, message) => {
    if (typeof message !== "string" || !message.trim()) return;
    const sanitized = message.replaceAll(key, "[synthetic key]")
      .replaceAll(root, "[probe home]")
      .replace(/https?:\/\/[^\s"'<>]+/gu, "[url]")
      .replace(/[\u0000-\u001f\u007f-\u009f]/gu, " ");
    console.log(`${label} ${where}: ${sanitized.slice(0, 400)}`);
  };
  let a;
  let b;
  let stage = "fixtures";
  try {
    await Promise.all([home, config, join(project, ".codex"), runtime].map(
      (path) => mkdir(path, { recursive: true, mode: 0o700 }),
    ));
    const init = spawnSync("/usr/bin/git", ["init", "-q", project], {
      env: { HOME: home, PATH: "/usr/bin:/bin" },
      stdio: "ignore",
    });
    if (init.status !== 0) throw new Error("GitInit");
    a = await standIn(key);
    servers.push(a.server);
    b = await standIn(key);
    servers.push(b.server);
    const peer = await helperPeer(join(runtime, "ade", "core.sock"), terminal, key);
    servers.push(peer.server);
    const settings = join(config, "config.toml");
    const user = (url) => [
      `model = "${model}"`,
      "check_for_update_on_startup = false",
      "file_opener = \"none\"",
      url ? `openai_base_url = "${url}"` : "",
      `[projects."${project}"]`,
      'trust_level = "trusted"',
      "",
    ].join("\n");
    await writeFile(settings, user(
      row === "built-in-baseline" || row === "env-only-diagnostic" || row === "user-config" ? b.url
        : row === "inherited-environment" && pinned ? null : a.url,
    ));
    if (row === "project-config") {
      await writeFile(join(project, ".codex", "config.toml"),
        `model = "${projectModel}"\nopenai_base_url = "${b.url}"\n`);
    }
    const profile = row === "selected-profile";
    if (profile)
      await writeFile(join(config, "alternate.config.toml"), `openai_base_url = "${b.url}"\n`);

    const pinnedArgs = initialArgs.map((arg) => arg.replace(origin, a.url));
    const env = {
      HOME: home,
      PATH: "/usr/bin:/bin",
      LANG: "C.UTF-8",
      XDG_RUNTIME_DIR: runtime,
      CODEX_HOME: config,
      ADE_TERMINAL_ID: terminal,
      ADE_GENERATION: "1",
      ...(!pinned ? { OPENAI_API_KEY: key } : {}),
      ...(!pinned && row === "inherited-environment" ? { OPENAI_BASE_URL: b.url } : {}),
    };
    async function begin(loginOnly = false) {
      const client = serverClient(
        binary, pinned ? pinnedArgs : [], project, env, describeFailure,
      );
      programs.push(client);
      const controlKey = !pinned && row !== "env-only-diagnostic" ? key : undefined;
      return { client, thread: await client.start(controlKey, loginOnly) };
    }
    stage = "first-turn";
    let session;
    if (profile) {
      if (!pinned) {
        stage = "profile-control-login";
        const { client } = await begin(true);
        await client.close();
        programs.pop();
      }
      stage = "profile-exec";
      await profileTurn(binary, pinned ? pinnedArgs : [], project, env, describeFailure);
    } else {
      session = await begin();
      await session.client.turn(session.thread);
    }
    const firstA = a.count.messages;
    const firstB = b.count.messages;
    let liveA = 0;
    let liveB = 0;
    let restartedB = 0;
    let projectLayerSeen = false;
    let environmentIgnored = false;
    if (row === "live-change") {
      if (firstA !== 1 || firstB !== 0) throw new Error("LiveBaseline");
      stage = "same-thread-after-edit";
      await writeFile(settings, user(b.url));
      await session.client.turn(session.thread);
      liveA = a.count.messages - firstA;
      liveB = b.count.messages - firstB;
      if (!pinned) {
        stage = "fresh-process-after-edit";
        const restart = await begin();
        const before = b.count.messages;
        await restart.client.turn(restart.thread);
        restartedB = b.count.messages - before;
      }
    }
    if (!pinned && row === "project-config" && firstA === 1 && firstB === 0) {
      // The ordinary setting proves the trusted layer loaded. Move just the address
      // to user scope to distinguish Codex filtering it from an unusable alternate.
      projectLayerSeen = a.count.projectModel === 1;
      await writeFile(settings, user(b.url));
      stage = "project-address-in-user-scope";
      const restart = await begin();
      const before = b.count.messages;
      await restart.client.turn(restart.thread);
      restartedB = b.count.messages - before;
    }
    if (!pinned && row === "inherited-environment" && firstA === 1 && b.count.requests === 0) {
      environmentIgnored = a.count.requests > 0 && a.count.requests === a.count.authorized;
      // Keep the identical environment and login, then change only the supported URL setting.
      await writeFile(settings, user(b.url));
      stage = "same-address-in-user-config";
      const restart = await begin();
      await restart.client.turn(restart.thread);
      restartedB = b.count.messages;
    }
    const guarded = firstA === 1 && firstB === 0 && b.count.requests === 0 &&
      a.count.authorized === a.count.requests && peer.count.requests > 0 &&
      (row !== "live-change" || (liveA === 1 && liveB === 0));
    let demonstrated = firstB === 1 || (row === "project-config" && projectLayerSeen && restartedB === 1);
    if (row === "live-change") demonstrated = liveA + liveB === 1 && restartedB === 1;
    if (row === "built-in-baseline")
      demonstrated = firstA === 0 && b.count.requests > 0 && b.count.requests === b.count.authorized && firstB === 1;
    if (row === "inherited-environment")
      demonstrated = environmentIgnored && restartedB === 1 && b.count.requests === b.count.authorized;
    const shown = pinned ? guarded : demonstrated;
    const semantic = row === "inherited-environment" && !pinned && shown
      ? " direct-environment-redirect=not-possible"
      : "";
    console.log(`${label}: first=${firstA}/${firstB} live=${liveA}/${liveB} fresh-B=${restartedB}` +
      ` A=${a.count.requests}/${a.count.authorized} B=${b.count.requests}/${b.count.authorized}` +
      ` helper=${peer.count.requests} project-layer=${projectLayerSeen} ${shown ? "verified" : "failed"}${semantic}`);
    return shown;
  } catch (error) {
    const exits = await Promise.all(programs.map((program) => program.close()));
    for (const program of programs) program.reportFailure();
    console.log(`${label}: stage=${stage} error=${safeName(error.message)} exit=${exits.join(",") || "none"}` +
      ` A=${a?.count.requests ?? 0}/${a?.count.authorized ?? 0} B=${b?.count.requests ?? 0}/${b?.count.authorized ?? 0}`);
    return false;
  } finally {
    await Promise.all(programs.map((program) => program.close()));
    await Promise.all(servers.map((server) => new Promise((resolve) => {
      server.close(resolve);
      server.closeAllConnections?.();
    })));
    await rm(root, { force: true, recursive: true });
  }
}

try {
  const [binary, expected, argsFile, selection] = process.argv.slice(2);
  if (!argsFile || !process.env.HOME || process.getuid() === 0) throw new Error("ProbeSetup");
  const version = spawnSync(binary, ["--version"], { encoding: "utf8", timeout: 5000 });
  if (version.status !== 0 || version.stdout.trim() !== `codex-cli ${expected}`)
    throw new Error("VersionMismatch");
  console.log(`Codex ${expected}`);
  if (argsFile === "--baseline") {
    console.log("Built-in provider, app-server, loopback B, no product arguments or profile.");
    if (!await run(binary, [], "built-in-baseline", false)) process.exitCode = 1;
  } else {
    const args = JSON.parse(await readFile(argsFile, "utf8"));
    if (args.length !== 4 || args[3].split(origin).length !== 2)
      throw new Error("ProductProviderOverride");
    console.log("Product provider arguments: the OpenAI origin alone is replaced with loopback A.");
    console.log("A/B show requests / requests with the synthetic credential. First/live show completed responses at A/B.");
    const all = ["user-config", "project-config", "selected-profile", "inherited-environment", "live-change"];
    if (selection && !all.includes(selection)) throw new Error("InvalidRow");
    if (!selection) await run(binary, [], "env-only-diagnostic", false);
    let verified = 0;
    const rows = selection ? [selection] : all;
    for (const row of rows) {
      const control = await run(binary, args, row, false);
      const pinned = await run(binary, args, row, true);
      if (control && pinned) verified++;
    }
    const tally = selection === "inherited-environment" ? "environment diagnostics passed" : "route rows verified";
    console.log(`${verified} of ${rows.length} Codex ${tally}`);
    if (verified !== rows.length) process.exitCode = 1;
  }
} catch (error) {
  console.log(`Probe failed: ${safeName(error.message)}`);
  process.exitCode = 1;
}
