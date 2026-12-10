import { randomBytes } from "node:crypto";
import { createConnection } from "node:net";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const [socketPath, root, stage] = process.argv.slice(2);

function uuid7() {
  const time = Date.now().toString(16).padStart(12, "0");
  const rand = randomBytes(9).toString("hex");
  return `${time.slice(0, 8)}-${time.slice(8)}-7${rand.slice(0, 3)}-8${rand.slice(3, 6)}-${rand.slice(6)}`;
}

const socket = createConnection(socketPath);
const pending = new Map();
let next = 1;
let buffer = Buffer.alloc(0);

function exchange(message) {
  const data = Buffer.from(JSON.stringify(message));
  const header = Buffer.alloc(5);
  header.writeUInt32BE(data.length + 1);
  return new Promise((resolve, reject) => {
    const id = message.id ?? 0;
    const timer = setTimeout(() => reject(new Error(`timeout: ${message.op ?? message.t}`)), 12000);
    pending.set(id, (response) => {
      clearTimeout(timer);
      resolve(response);
    });
    socket.write(Buffer.concat([header, data]));
  });
}

socket.on("data", (chunk) => {
  buffer = Buffer.concat([buffer, chunk]);
  while (buffer.length >= 5) {
    const length = buffer.readUInt32BE();
    if (buffer.length < length + 4) break;
    if (buffer[4] === 0) {
      const frame = JSON.parse(buffer.subarray(5, length + 4));
      const key = frame.t === "welcome" ? 0 : frame.t === "res" ? frame.id : -1;
      pending.get(key)?.(frame);
      pending.delete(key);
    }
    buffer = buffer.subarray(length + 4);
  }
});

async function request(op, args = {}, mutate = false) {
  const response = await exchange({
    t: "req", id: next++, op, args, ...(mutate ? { op_id: uuid7() } : {}),
  });
  if (!response.ok) throw new Error(`${op}: ${response.error?.code}`);
  return response.result;
}

try {
  await exchange({
    t: "hello", protocol: { versions: [1] },
    client: { name: "ade-research", version: "0.1.0" }, features: ["agents", "accounts", "sandbox"],
  });
  if (stage === "seed") {
    let ready = false;
    for (let attempt = 0; attempt < 45; attempt++) {
      const status = await request("core.status");
      if (status.core.state === "ready") { ready = true; break; }
      if (status.core.state === "degraded") throw new Error("scratch store degraded");
      await new Promise((resolve) => setTimeout(resolve, 40));
    }
    if (!ready) throw new Error("scratch core did not become ready");
    await request("project.register", { path: `${root}/fixture-alpha`, key: "fixture-alpha", name: "fixture-alpha" }, true);
    await request("project.create_sandbox", {}, true);
  }
  const { terminals } = await request("terminal.list");
  const roles = terminals.filter((terminal) => terminal.agent?.role_id);
  console.log(JSON.stringify({ stage, live: roles.filter((role) => role.state === "running").length, roles: roles.length }));
  if (stage === "extend" || stage === "active") {
    const { projects } = await request("project.list");
    const project = projects.find((item) => item.sandbox);
    if (!project) throw new Error("scratch sandbox is missing");
    const { roles } = await request("role.list", { project_id: project.id });
    for (const role of roles.filter((role) => stage === "extend" || role.key === "worker-1")) {
      const pre = terminals.find((terminal) => terminal.agent?.role_id === role.id);
      if (!pre) throw new Error("scratch role terminal is missing");
      if (stage === "extend") {
        const path = join(root, "ade-sandbox", ".git", "ade-replay", `${role.key}.json`);
        const scenario = JSON.parse(readFileSync(path, "utf8"));
        scenario.pace_ms = 2000;
        scenario.steps = Array.from({ length: 12 }, () => scenario.steps).flat();
        writeFileSync(path, JSON.stringify(scenario));
      }
      await request("agent.stop", { role_id: role.id, expect_generation: pre.generation }, true);
      const { terminal } = await request("agent.relaunch", {
        role_id: role.id, expect_generation: pre.generation, session: "new",
      }, true);
      console.log(JSON.stringify({ stage: "relaunched", running: terminal.state === "running", generation: terminal.generation }));
    }
  }
} finally {
  socket.destroy();
}
