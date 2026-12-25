// The plugin's hook on the client's retries, against a port that nothing
// listens on and then one that does.
import assert from "node:assert/strict";
import { createServer } from "node:net";
import plugin from "../../../../src/agents/opencode/tool-environment.mjs";

const shell = () => {
  const hooks = [];
  return { hooks, hook: async (name) => void hooks.push(name) };
};

// A client without the hook, and one that refuses it, keep their own tries,
// and the tools their environment.
for (const session of [
  undefined,
  {
    hook: async () => {
      throw new Error("no such hook");
    },
  },
]) {
  const tools = shell();
  await plugin.setup({ shell: tools, session });
  assert.deepEqual(tools.hooks, ["create.before"]);
}

let registered;
await plugin.setup({
  shell: shell(),
  session: {
    hook: async (name, callback, options) => {
      registered = { name, callback, options };
    },
  },
});
assert.equal(registered.name, "retry");
assert.deepEqual(registered.options, { providerID: "ade-local" });
const hold = registered.callback;

const listening = (port) =>
  new Promise((done) => {
    const server = createServer((socket) => socket.destroy());
    server.listen(port, "127.0.0.1", () => done(server));
  });
const probe = await listening(0);
const { port } = probe.address();
await new Promise((done) => probe.close(done));

const content = JSON.stringify({
  providers: {
    "ade-local": { settings: { baseURL: `http://127.0.0.1:${port}/v1` } },
  },
});

const refused = {
  type: "provider.transport",
  message: "ECONNREFUSED: Unable to connect",
};
const event = (sessionID, attempt, patch = {}) => ({
  sessionID,
  agent: "build",
  model: { providerID: "ade-local", id: "work" },
  error: refused,
  attempt,
  decision: { retry: true, delay: 2000 },
  ...patch,
});
// Unreferenced, so a wait that lost its race does not keep the script running.
const later = (ms) =>
  new Promise((done) => setTimeout(done, ms, "waiting").unref());
const atOnce = async (asked) => {
  const before = structuredClone(asked);
  assert.equal(
    await Promise.race([hold(asked).then(() => "done"), later(1000)]),
    "done",
  );
  assert.deepEqual(asked, before, "the client's decision is its own");
};

// Without an address to ask, nothing waits.
delete process.env.OPENCODE_CONFIG_CONTENT;
await atOnce(event("none", 2));
await atOnce(event("none", 3));

process.env.OPENCODE_CONFIG_CONTENT = content;
// A server that answered, a lost answer, another account and a last try.
for (const [name, patch] of [
  [
    "busy",
    { error: { type: "provider.rate-limit", message: "busy", status: 429 } },
  ],
  [
    "loading",
    {
      error: {
        type: "provider.transport",
        message: "ECONNREFUSED",
        status: 503,
      },
    },
  ],
  [
    "lost",
    {
      error: {
        type: "provider.transport",
        message: "Connection lost while reading the response: ETIMEDOUT",
      },
    },
  ],
  ["account", { model: { providerID: "anthropic", id: "work" } }],
  ["over", { decision: { retry: false } }],
]) {
  await atOnce(event(name, 2, patch));
  await atOnce(event(name, 3, patch));
}

// The first failed try goes on at once; the next one waits for the server.
await atOnce(event("back", 2));
const asked = event("back", 3);
const held = hold(asked).then(() => "done");
assert.equal(await Promise.race([held, later(1000)]), "waiting");
const server = await listening(port);
assert.equal(await Promise.race([held, later(10_000)]), "done");
assert.deepEqual(asked.decision, { retry: true, delay: 2000 });
await new Promise((done) => server.close(done));

// A count that went back is another turn, which starts its own wait.
await atOnce(event("turn", 4));
await atOnce(event("turn", 2));

// Ten minutes after the first failed try nothing waits any more.
await atOnce(event("long", 2));
const now = Date.now;
Date.now = () => now() + 601_000;
await atOnce(event("long", 3));
