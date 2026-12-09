import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { setInterval, setTimeout as wait } from "node:timers/promises";

const NAME = "Relay projects fixture";

export async function startRealCore(binary, origin, relay) {
  const work = await mkdtemp(resolve(".tmp/phone-core-"));
  const root = resolve(work, "core");
  const home = resolve(work, "home");
  const projects = resolve(home, "project");
  const repo = resolve(projects, "relay-fixture");
  const runtime = resolve(work, "run");
  const portFile = resolve(root, "port.json");
  const notificationFile = resolve(root, "port.notification.json");
  const claude = resolve(work, "claude");
  let core;
  let exited;

  async function close() {
    if (core?.pid && core.exitCode === null && core.signalCode === null) {
      core.kill("SIGTERM");
      if (
        !(await Promise.race([
          exited.then(() => true),
          wait(35_000, false, { ref: false }),
        ]))
      ) {
        core.kill("SIGKILL");
        await exited;
      }
    }
    await rm(work, { recursive: true, force: true });
  }

  try {
    for (const dir of [resolve(root, "config"), repo, runtime]) {
      await mkdir(dir, { recursive: true, mode: 0o700 });
    }
    await writeFile(
      claude,
      `#!${process.execPath}
import { execSync } from "node:child_process";
import { readFileSync } from "node:fs";
const settings = process.argv[process.argv.indexOf("--settings") + 1];
const { hooks } = JSON.parse(readFileSync(settings, "utf8"));
execSync(hooks.Stop[0].hooks[0].command, { input: "{}" });
process.stdin.resume();
`,
      { mode: 0o700 },
    );
    const env = {
      PATH: process.env.PATH,
      HOME: home,
      LANG: "en_US.UTF-8",
      XDG_CONFIG_HOME: resolve(home, ".config"),
      XDG_CACHE_HOME: resolve(work, "cache"),
      XDG_DATA_HOME: resolve(work, "data"),
      XDG_STATE_HOME: resolve(work, "state"),
      XDG_RUNTIME_DIR: runtime,
    };
    execFileSync("git", ["init", "-q", "-b", "main", repo], { env });
    execFileSync(
      "git",
      [
        "-C",
        repo,
        "-c",
        "user.name=ADE e2e",
        "-c",
        "user.email=e2e@example.invalid",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "Relay fixture",
      ],
      { env },
    );
    await writeFile(
      resolve(root, "config/config.toml"),
      [
        "config_version = 1",
        `projects_root = ${JSON.stringify(projects)}`,
        `relay_url = ${JSON.stringify(relay)}`,
        `app_url = ${JSON.stringify(origin)}`,
        "",
      ].join("\n"),
      { mode: 0o600 },
    );
    core = spawn(
      binary,
      [
        "--service",
        "--test-loopback",
        portFile,
        "--test-origin",
        origin,
        "--test-root",
        root,
        "--test-instance",
        `phone${process.pid}`,
      ],
      { env, stdio: ["ignore", "ignore", "inherit"] },
    );
    exited = once(core, "exit");
    const owner = await Promise.race([
      readEndpoint(core, portFile),
      exited.then(([code, signal]) => {
        throw new Error(`Test core exited (${code ?? signal})`);
      }),
    ]);
    const { offer, build, projectId } = await withOwner(
      owner,
      origin,
      async (request, build) => {
        // The owner WebSocket accepts hello while the store and Git are still starting.
        const readyBy = Date.now() + 60_000;
        let {
          core: { state },
        } = await request("core.status", {});
        if (state === "starting") {
          for await (const _tick of setInterval(100)) {
            if (Date.now() >= readyBy) break;
            ({
              core: { state },
            } = await request("core.status", {}));
            if (state !== "starting") break;
          }
        }
        if (state !== "ready")
          throw new Error(
            `Test core did not become ready (last state: ${state})`,
          );

        const { project } = await request(
          "project.register",
          { path: repo, name: NAME },
          "01a254c1-8b60-7100-8100-5eed00000100",
        );
        const offer = (await request("remote.pairing_offer", {})).link;
        const deadline = Date.now() + 15_000;
        while (Date.now() < deadline) {
          const status = await request("remote.status", {});
          if (status.state === "online")
            return { offer, build, projectId: project.id };
          if (status.state === "failed") break;
          await wait(100);
        }
        throw new Error("Test core did not register with the local relay");
      },
    );
    const revoke = () =>
      withOwner(owner, origin, async (request) => {
        const { devices } = await request("device.list", {});
        if (devices.length !== 1 || devices[0].access !== "remote")
          throw new Error("Expected the core to have one paired remote device");
        await request("device.revoke", { device_id: devices[0].id });
      });
    const notify = () =>
      withOwner(owner, origin, async (request) => {
        await request("notifications.configure", {
          desktop: true,
          telegram: false,
        });
        const { terminal } = await request(
          "terminal.create",
          {
            cwd: { kind: "project", project_id: projectId },
            shell: { program: claude, args: [] },
          },
          "01a254c1-8b60-7100-8100-5eed00000101",
        );
        const deadline = Date.now() + 5_000;
        while (Date.now() < deadline) {
          try {
            const link = JSON.parse(await readFile(notificationFile, "utf8"));
            return { link, terminal: terminal.id };
          } catch (error) {
            if (error.code !== "ENOENT") throw error;
            await wait(50);
          }
        }
        throw new Error(
          "Core dispatch did not capture an agent notification link",
        );
      });
    return { offer, build, projectName: NAME, notify, revoke, close };
  } catch (error) {
    await close();
    throw error;
  }
}

async function readEndpoint(core, portFile) {
  const deadline = Date.now() + 15_000;
  while (
    core.exitCode === null &&
    core.signalCode === null &&
    Date.now() < deadline
  ) {
    try {
      const port = await readFile(portFile, "utf8");
      // The listener creates this file before writing its JSON.
      if (port.endsWith("\n")) return JSON.parse(port);
    } catch (error) {
      if (error.code !== "ENOENT") throw error;
    }
    await wait(100);
  }
  throw new Error("Test core did not open its owner endpoint");
}

async function withOwner(owner, origin, action) {
  // ADE's native test listener checks Origin, even on loopback.
  const socket = new WebSocket(`ws://127.0.0.1:${owner.port}/core`, {
    protocols: ["ade-core.1"],
    headers: { Origin: origin },
  });
  const message = async (frame) => {
    const inbound = once(socket, "message", {
      signal: AbortSignal.timeout(15_000),
    });
    socket.send(JSON.stringify(frame));
    const [received] = await inbound;
    return JSON.parse(received.data);
  };
  let next = 1;
  const request = async (op, args, op_id) => {
    const id = next++;
    const reply = await message({
      t: "req",
      id,
      op,
      args,
      ...(op_id ? { op_id } : {}),
    });
    if (reply.t !== "res" || reply.id !== id || !reply.ok)
      throw new Error(
        `Test core refused ${op} (${reply.error?.code ?? reply.code ?? "unexpected reply"})`,
      );
    return reply.result;
  };
  try {
    await once(socket, "open", { signal: AbortSignal.timeout(15_000) });
    const welcome = await message({
      t: "hello",
      protocol: { versions: [1] },
      client: { name: "ade-phone-e2e", version: "0.1.0" },
      features: [],
      auth: { scheme: "loopback-token", proof: owner.token },
    });
    const build = welcome.core?.build;
    if (welcome.t !== "welcome" || !build)
      throw new Error("Test core did not negotiate its UI build");
    return await action(request, build);
  } finally {
    socket.close();
  }
}
