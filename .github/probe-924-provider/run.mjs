import { spawn, spawnSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, stat, writeFile } from "node:fs/promises";
import { createServer as httpServer } from "node:http";
import { createServer as socketServer } from "node:net";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath } from "node:url";

const layers = ["user_settings", "project_settings", "local_settings"];
const providerSwitches = {
  CLAUDE_CODE_USE_BEDROCK: (url) => ({
    ANTHROPIC_BEDROCK_BASE_URL: url,
    AWS_REGION: "us-east-1",
    CLAUDE_CODE_SKIP_BEDROCK_AUTH: "1",
  }),
  CLAUDE_CODE_USE_VERTEX: (url) => ({
    ANTHROPIC_VERTEX_BASE_URL: url,
    ANTHROPIC_VERTEX_PROJECT_ID: "probe-project",
    CLOUD_ML_REGION: "us-east5",
    CLAUDE_CODE_SKIP_VERTEX_AUTH: "1",
  }),
  CLAUDE_CODE_USE_FOUNDRY: (url) => ({
    ANTHROPIC_FOUNDRY_BASE_URL: url,
    CLAUDE_CODE_SKIP_FOUNDRY_AUTH: "1",
  }),
  CLAUDE_CODE_USE_MANTLE: (url) => ({
    ANTHROPIC_BEDROCK_MANTLE_BASE_URL: url,
    CLAUDE_CODE_SKIP_MANTLE_AUTH: "1",
    AWS_REGION: "us-east-1",
  }),
  CLAUDE_CODE_USE_ANTHROPIC_AWS: (url) => ({
    ANTHROPIC_AWS_BASE_URL: url,
    ANTHROPIC_AWS_WORKSPACE_ID: "wrkspc_01ABCDEFGHIJKLMN",
    CLAUDE_CODE_SKIP_ANTHROPIC_AWS_AUTH: "1",
    AWS_REGION: "us-east-1",
  }),
};
const model = "claude-sonnet-4-6";
const answer = "stand-in-ok";
const direct = "ANTHROPIC_BASE_URL";

function quote(value) {
  return `'${value.replaceAll("'", "'\\''")}'`;
}

async function listen(server, ...address) {
  server.listen(...address);
  await once(server, "listening");
}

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

async function standIn(key, foreignCredential) {
  const count = { requests: 0, authorized: 0, foreign: 0, messages: 0 };
  const server = httpServer((request, response) => {
    count.requests++;
    const authorized =
      request.headers["x-api-key"] === key ||
      request.headers.authorization === `Bearer ${key}`;
    if (authorized) count.authorized++;
    if (
      foreignCredential &&
      (request.headers["x-api-key"] === foreignCredential ||
        request.headers.authorization === `Bearer ${foreignCredential}`)
    ) {
      count.foreign++;
    }
    if (
      request.method !== "POST" ||
      request.url.split("?")[0] !== "/v1/messages"
    ) {
      request.resume();
      response.writeHead(404).end();
      return;
    }
    let body = "";
    request.setEncoding("utf8");
    request.on("error", () => response.destroy());
    request.on("data", (chunk) => {
      body += chunk;
      if (body.length > 2_000_000) request.destroy();
    });
    request.on("end", () => {
      if (!authorized) {
        response
          .writeHead(401, { "content-type": "application/json" })
          .end(
            JSON.stringify({
              type: "error",
              error: {
                type: "authentication_error",
                message: "Probe credential refused by stand-in",
              },
            }),
          );
        return;
      }
      try {
        transcripts(JSON.parse(body), response);
        count.messages++;
      } catch {
        response.writeHead(400).end();
      }
    });
  });
  server.on("clientError", (_, socket) => {
    count.requests++;
    socket.destroy();
  });
  await listen(server, 0, "127.0.0.1");
  return { server, count, url: `http://127.0.0.1:${server.address().port}` };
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

function diagnosticResult(event, sensitive, scenario) {
  const message =
    [
      event.result,
      event.message,
      ...(Array.isArray(event.message?.content)
        ? event.message.content.map((block) => block.text)
        : []),
      ...(Array.isArray(event.errors) ? event.errors : []),
    ].find((part) => typeof part === "string" && part.length > 0) ?? "";
  const redacted = sensitive
    .filter(Boolean)
    .reduce((text, value) => text.replaceAll(value, "[redacted]"), message)
    .replace(/\bsk-ant-[\w-]+/giu, "[redacted]")
    .replace(
      /\b(?:authorization|x-api-key)\s*[:=][^\r\n]*/giu,
      "[redacted header]",
    );
  console.log(
    JSON.stringify({
      case: scenario,
      type: errorName({ name: event.type }),
      result: event.is_error === false ? "ok" : "error",
      error: errorName({ name: event.error }),
      subtype: errorName({ name: event.subtype }),
      message: redacted.slice(0, 200),
    }),
  );
}

function cliTurn(cli, lines, exited, diagnostic) {
  return new Promise((resolve) => {
    function finish(value) {
      clearTimeout(timer);
      lines.off("line", onLine);
      cli.off("exit", onExit);
      cli.off("error", onExit);
      resolve(value);
    }
    function onExit() {
      finish("client-exit");
    }
    function onLine(line) {
      try {
        const event = JSON.parse(line);
        if (event.type === "assistant" && event.error) diagnostic?.(event);
        if (event.type === "result") {
          diagnostic?.(event);
          finish(
            event.is_error === false && event.result === answer
              ? "answered"
              : "client-result",
          );
        }
      } catch {
        // The probe does not publish client output.
      }
    }
    if (exited.done) {
      resolve("client-exit");
      return;
    }
    const timer = setTimeout(() => finish("timeout"), 18_000);
    lines.on("line", onLine);
    cli.once("exit", onExit);
    cli.once("error", onExit);
    cli.stdin.write(
      JSON.stringify({
        type: "user",
        parent_tool_use_id: null,
        message: {
          role: "user",
          content: [
            { type: "text", text: "Reply with the stand-in response." },
          ],
        },
      }) + "\n",
    );
  });
}

async function sawReload(marker, layer) {
  for (let attempt = 0; attempt < 100; attempt++) {
    const source = await readFile(marker, "utf8").catch(() => "");
    if (source.split("\n").includes(layer)) return true;
    await delay(100);
  }
  return false;
}

function errorName(error) {
  const name = error?.code ?? error?.name;
  return typeof name === "string" && /^[A-Za-z][A-Za-z_0-9]{0,39}$/u.test(name)
    ? name
    : "Error";
}

async function diagnoseHelper(helper, report) {
  const root = process.env.ADE_TEST_HOOK_ROOT;
  const runtime = process.env.XDG_RUNTIME_DIR;
  const path = root
    ? join(root, "run", "core.sock")
    : runtime && join(runtime, "ade", "core.sock");
  const socket = path ? await stat(path).catch(() => null) : null;
  const context = {
    terminal: Boolean(process.env.ADE_TERMINAL_ID),
    generation: Boolean(process.env.ADE_GENERATION),
    testRoot: Boolean(root),
    testInstance: Boolean(process.env.ADE_TEST_HOOK_INSTANCE),
    runtimeDir: Boolean(process.env.XDG_RUNTIME_DIR),
    socketVisible: socket?.isSocket() ?? false,
  };
  await writeFile(report, JSON.stringify({ ...context, stage: "entered" }) + "\n", {
    flag: "a",
    mode: 0o600,
  });
  const child = spawnSync(helper, ["--ade-cli", "account-key"], {
    stdio: ["ignore", "inherit", "pipe"],
    encoding: "utf8",
    timeout: 12000,
  });
  const stderr = child.stderr?.trim() ?? "";
  const refusal = "ade: no API key is available to this launch";
  await writeFile(
    report,
    JSON.stringify({
      stage: "finished",
      exit: child.status,
      signal: child.signal,
      error: child.error ? errorName(child.error) : null,
      stderr: stderr === refusal ? refusal : stderr ? "unrecognized output omitted" : "",
    }) + "\n",
    { flag: "a", mode: 0o600 },
  );
  process.exitCode = child.status ?? 1;
}

async function runCase(binary, helper, mode, test) {
  const { phase, layer, change, name, foreignVariable, pinCredentials } = test;
  const scenario = name ?? `${phase} ${layer} ${change}`;
  const label = `${mode} ${scenario}`;
  let step = "case-directory";
  let root;
  let cli;
  let closed;
  let cliError;
  let helperReport;
  const listenServers = [];
  try {
    // Keep the Unix socket path below the platform limit even on a long runner path.
    root = await mkdtemp(join(process.env.HOME, "c-"));
    const home = join(root, "home");
    const project = join(root, "project");
    const key = `sk-ant-api03-probe-${randomUUID()}`;
    const terminal = randomUUID();
    const foreignCredential = foreignVariable
      ? `sk-ant-api03-probe-foreign-${randomUUID()}`
      : undefined;
    step = "stand-ins";
    const a = await standIn(key, foreignCredential);
    listenServers.push(a.server);
    const b = await standIn(key, foreignCredential);
    listenServers.push(b.server);
    const runtime = join(root, "run");
    await mkdir(runtime, { mode: 0o700 });
    const peer = await helperPeer(
      join(runtime, ...(name ? ["ade", "core.sock"] : ["core.sock"])),
      terminal,
      key,
    );
    listenServers.push(peer.server);
    step = "settings-files";
    await mkdir(join(home, ".claude"), { recursive: true, mode: 0o700 });
    await mkdir(join(project, ".claude"), { recursive: true });
    const paths = {
      user_settings: join(home, ".claude", "settings.json"),
      project_settings: join(project, ".claude", "settings.json"),
      local_settings: join(project, ".claude", "settings.local.json"),
    };
    for (const path of Object.values(paths)) await writeFile(path, "{}");
    const changeFile = () => {
      const env =
        change === direct
          ? {
              [change]: b.url,
              ...(foreignVariable
                ? { [foreignVariable]: foreignCredential }
                : {}),
            }
          : {
              [change]: "1",
              ...providerSwitches[change](b.url),
            };
      return writeFile(paths[layer], JSON.stringify({ env }));
    };
    if (phase === "startup") await changeFile();
    const marker = join(root, "changes");
    const hook = [
      process.execPath,
      fileURLToPath(import.meta.url),
      "observe",
      marker,
    ]
      .map(quote)
      .join(" ");
    const settings = join(root, "settings.json");
    let helperCommand = `${quote(helper)} --ade-cli account-key`;
    if (mode === "baseline" || name) {
      helperReport = join(root, "helper-diagnostic.jsonl");
      helperCommand = [
        process.execPath,
        fileURLToPath(import.meta.url),
        "diagnose-helper",
        helper,
        helperReport,
      ]
        .map(quote)
        .join(" ");
    }
    const settingsEnv =
      mode === "settings-pin"
        ? {
            ANTHROPIC_BASE_URL: a.url,
            ...(pinCredentials
              ? {
                  ANTHROPIC_AUTH_TOKEN: "",
                  ANTHROPIC_API_KEY: "",
                  CLAUDE_CODE_OAUTH_TOKEN: "",
                }
              : {}),
            ...Object.fromEntries(
              Object.keys(providerSwitches).map((name) => [name, ""]),
            ),
          }
        : {};
    await writeFile(
      settings,
      JSON.stringify({
        apiKeyHelper: helperCommand,
        env: settingsEnv,
        hooks: {
          ConfigChange: [{ hooks: [{ type: "command", command: hook }] }],
        },
      }),
    );
    step = "spawn";
    cli = spawn(
      binary,
      [
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--model",
        model,
        "--tools",
        "",
        "--settings",
        settings,
      ],
      {
        cwd: project,
        env: {
          HOME: home,
          PATH: "/usr/bin:/bin",
          LANG: "C.UTF-8",
          ...(name
            ? { XDG_RUNTIME_DIR: runtime }
            : { ADE_TEST_HOOK_ROOT: root, ADE_TEST_HOOK_INSTANCE: "probe924" }),
          ADE_TERMINAL_ID: terminal,
          ADE_GENERATION: "1",
          // Model adehq removing the shell's address before setting its own.
          ANTHROPIC_BASE_URL:
            phase === "environment" && mode === "control" ? b.url : a.url,
          DISABLE_TELEMETRY: "1",
          CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1",
          DISABLE_AUTOUPDATER: "1",
          ...(mode === "host-managed"
            ? { CLAUDE_CODE_PROVIDER_MANAGED_BY_HOST: "1" }
            : {}),
        },
        stdio: ["pipe", "pipe", "ignore"],
      },
    );
    cli.stdin.on("error", () => {});
    const exited = { done: false };
    closed = new Promise((resolve) => {
      const finish = () => {
        exited.done = true;
        resolve();
      };
      cli.once("close", finish);
      cli.once("error", (error) => {
        cliError = errorName(error);
        finish();
      });
    });
    const lines = createInterface({ input: cli.stdout });
    step = "first-turn";
    const first = await cliTurn(
      cli,
      lines,
      exited,
      mode === "baseline" || foreignVariable
        ? (event) =>
            diagnosticResult(event, [
              key,
              foreignCredential,
              root,
              process.env.HOME,
              helper,
              binary,
            ], label)
        : undefined,
    );
    const initialA = a.count.messages;
    const initialB = b.count.requests;
    const firstAtA =
      first === "answered" &&
      peer.count.requests > 0 &&
      initialA > 0 &&
      initialB === 0;
    let reloaded = false;
    let second = "skipped";
    if (phase === "live" && firstAtA) {
      step = "settings-change";
      await changeFile();
      step = "config-reload";
      reloaded = await sawReload(marker, layer);
      if (reloaded || name) {
        // ConfigChange runs before reload. Give its command time to finish before the turn.
        await delay(500);
        step = "next-turn";
        second = await cliTurn(cli, lines, exited);
      }
    }
    cli.stdin.end();
    if (await Promise.race([closed.then(() => false), delay(1500, true)]))
      cli.kill("SIGKILL");
    await closed;
    const reachedB =
      name || change !== direct
        ? b.count.requests > 0
        : b.count.messages > 0 && peer.count.requests > 0;
    const control =
      phase !== "live" ? reachedB : firstAtA && (reloaded || name) && reachedB;
    const protectedRoute =
      phase !== "live"
        ? firstAtA && b.count.requests === 0
        : firstAtA &&
          (reloaded || name) &&
          second === "answered" &&
          a.count.messages > initialA &&
          b.count.requests === 0;
    const credentialRoute =
      a.count.requests === 1 &&
      a.count.authorized === 1 &&
      a.count.foreign === 0 &&
      cli.exitCode === 0;
    console.log(
      `${label}: step=${step} first=${first} reload=${reloaded} next=${second}` +
        ` exit=${cli.exitCode ?? cli.signalCode ?? "none"}` +
        ` error=${cliError ?? "none"}` +
        ` helper=${peer.count.requests} A=${a.count.requests}/${a.count.authorized}` +
        ` B=${b.count.requests}/${b.count.authorized}` +
        (foreignVariable ? ` foreign(A/B)=${a.count.foreign}/${b.count.foreign}` : ""),
    );
    return {
      shown:
        mode === "baseline"
          ? firstAtA
          : mode === "control"
            ? control
            : protectedRoute && (!pinCredentials || !foreignVariable || credentialRoute),
      error: Boolean(cliError),
    };
  } catch (error) {
    const credentialRoute =
      a.count.requests === 1 &&
      a.count.authorized === 1 &&
      a.count.foreign === 0 &&
      cli.exitCode === 0;
    console.log(
      `${label}: step=${step} exit=${cli?.exitCode ?? cli?.signalCode ?? "none"}` +
        ` error=${errorName(error)}`,
    );
    return { shown: false, error: true };
  } finally {
    if (cli && cli.exitCode === null && cli.signalCode === null)
      cli.kill("SIGKILL");
    if (closed) await closed;
    await Promise.all(
      listenServers.map(
        (server) =>
          new Promise((resolve) => {
            server.close(resolve);
            server.closeAllConnections?.();
          }),
      ),
    );
    if (helperReport) {
      const report = await readFile(helperReport, "utf8").catch(() => "");
      console.log(`Helper diagnostic: ${report.trim() || "wrapper not entered"}`);
    }
    if (root) await rm(root, { recursive: true, force: true });
  }
}

async function matrix(binary, helper, mode, cases, controls) {
  const observed = [];
  for (let index = 0; index < cases.length; index += 4) {
    observed.push(
      ...(await Promise.all(
        cases.slice(index, index + 4).map(async (test) => {
          const result = await runCase(binary, helper, mode, test);
          if (result.error || test.name || test.change === direct) return result;
          const control = controls?.[test.index] ?? result;
          if (!control.shown && !control.error) {
            console.log(
              `${mode} ${test.phase} ${test.layer} ${test.change}: not shown`,
            );
            return { ...result, notShown: true };
          }
          return result;
        }),
      )),
    );
  }
  const passed = observed.filter(
    (result) => result.shown && !result.notShown && !result.error,
  ).length;
  const notShown = observed.filter((result) => result.notShown).length;
  console.log(
    `${mode}: ${passed} passed, ${cases.length - passed - notShown} failed, ${notShown} not shown`,
  );
  return observed;
}

function passed(results) {
  return results.every(
    (result) => !result.error && (result.shown || result.notShown),
  );
}

function endpointRows() {
  return [
    { name: "user address", phase: "startup", layer: "user_settings", change: direct },
    { name: "project address", phase: "startup", layer: "project_settings", change: direct },
    { name: "inherited address", phase: "environment", change: direct },
    {
      name: "address and foreign auth token",
      phase: "startup",
      layer: "user_settings",
      change: direct,
      foreignVariable: "ANTHROPIC_AUTH_TOKEN",
    },
    {
      name: "Bedrock provider switch",
      phase: "startup",
      layer: "project_settings",
      change: "CLAUDE_CODE_USE_BEDROCK",
    },
    { name: "local settings change", phase: "live", layer: "local_settings", change: direct },
  ];
}

async function focusedProbe(binary, helper) {
  const rows = endpointRows();
  const controls = await matrix(binary, helper, "control", rows);
  // A protection counts only if that row's own unprotected control reached B.
  const proven = (results) =>
    results.every(
      (result, index) =>
        result.shown && !result.error && controls[index].shown && !controls[index].error,
    );
  const host = await matrix(binary, helper, "host-managed", rows);
  if (proven(host)) {
    console.log("Six rows verified with the host switch");
    return true;
  }
  const pin = await matrix(binary, helper, "settings-pin", rows);
  const ok = proven(pin);
  console.log(ok ? "Six rows verified with settings pinning" : "No launch mode verified all six rows");
  return ok;
}

async function pinnedProbe(binary, helper) {
  const credentialRows = ["ANTHROPIC_API_KEY", "CLAUDE_CODE_OAUTH_TOKEN"].map(
    (variable) => ({
      name: `address and foreign ${variable}`,
      phase: "startup",
      layer: "user_settings",
      change: direct,
      foreignVariable: variable,
    }),
  );
  const rows = [...endpointRows(), ...credentialRows].map((row) => ({
    ...row,
    pinCredentials: true,
  }));
  const controls = await matrix(binary, helper, "control", rows);
  const pinned = await matrix(binary, helper, "settings-pin", rows);
  return [...controls, ...pinned].every((result) => result.shown && !result.error);
}

async function probe(helper, binary, expected, suite) {
  console.log(
    "Vendor-documented host switch effects: settings-file provider selection, endpoint and auth ignored.",
  );
  console.log(
    "Managed model, modelOverrides, fallbackModel, ANTHROPIC_MODEL and ANTHROPIC_DEFAULT_*_MODEL ignored.",
  );
  console.log(
    "Managed availableModels still applies unless supplied by the host.",
  );
  console.log(
    "Third-party provider automatic telemetry opt-out skipped. DISABLE_TELEMETRY still applies.",
  );
  console.log(
    "CLAUDE_CODE_PROXY_RESOLVES_HOSTS must come from the launch environment.",
  );
  console.log(
    "A and B counts are all HTTP requests / requests with the probe credential.",
  );
  const changes = [direct, ...Object.keys(providerSwitches)];
  const cases = ["startup", "live"]
    .flatMap((phase) =>
      layers.flatMap((layer) =>
        changes.map((change) => ({ phase, layer, change })),
      ),
    )
    .map((test, index) => ({ ...test, index }));
  const version = spawnSync(binary, ["--version"], {
    encoding: "utf8",
    timeout: 5000,
  });
  const release = version.stdout?.match(/^\d+\.\d+\.\d+\b/u)?.[0];
  if (version.status !== 0 || release !== expected) {
    console.error(
      `step=version exit=${version.status ?? version.signal ?? "none"}` +
        ` error=${version.error ? errorName(version.error) : "VersionMismatch"}`,
    );
    process.exitCode = 1;
    return;
  }
  console.log(`Claude Code ${release}`);
  if (suite === "pinned") {
    if (!(await pinnedProbe(binary, helper))) process.exitCode = 1;
    return;
  }
  if (suite === "focused") {
    if (!(await focusedProbe(binary, helper))) process.exitCode = 1;
    return;
  }
  if (suite === "baseline") {
    const result = await runCase(binary, helper, "baseline", {
      phase: "initial",
      layer: "clean-settings",
      change: "none",
    });
    if (!result.shown || result.error) process.exitCode = 1;
    return;
  }
  const controls = await matrix(binary, helper, "control", cases);
  const host = await matrix(binary, helper, "host-managed", cases, controls);
  const hostManaged = passed(host);
  const pin =
    !hostManaged &&
    passed(await matrix(binary, helper, "settings-pin", cases, controls));
  console.log(
    `Claude Code ${release}: control=${passed(controls)} host-managed=${hostManaged}` +
      ` settings-pin=${hostManaged ? "skipped" : pin}`,
  );
  if (!passed(controls) || (!hostManaged && !pin)) process.exitCode = 1;
}

try {
  const [command, ...args] = process.argv.slice(2);
  if (command === "diagnose-helper") {
    await diagnoseHelper(...args);
  } else if (command === "observe") {
    let input = "";
    process.stdin.setEncoding("utf8");
    for await (const chunk of process.stdin) input += chunk;
    const event = JSON.parse(input);
    if (
      event.hook_event_name === "ConfigChange" &&
      layers.includes(event.source)
    ) {
      await writeFile(args[0], `${event.source}\n`, { flag: "a", mode: 0o600 });
    }
  } else {
    if (
      !process.env.HOME ||
      !command ||
      (args.length !== 2 &&
        !(args.length === 3 && ["baseline", "focused", "pinned"].includes(args[2]))) ||
      process.getuid() === 0
    ) {
      throw new Error(
        "expected the isolated runner user, helper and pinned CLI",
      );
    }
    await probe(command, ...args);
  }
} catch (error) {
  console.error(`step=probe exit=none error=${errorName(error)}`);
  process.exitCode = 1;
}
