import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import plugin from "../../../../src/agents/opencode/tool-environment.mjs";

const [root, pin, ownerConfig] = process.argv.slice(2);
const ownerPath = (name) =>
  ownerConfig === "explicit" ? join(root, name) : "";
const fixtures = [
  ["XDG_CONFIG_HOME", ownerPath("owner-config")],
  ["XDG_DATA_HOME", ownerPath("owner-data")],
  ["XDG_CACHE_HOME", ownerPath("owner-cache")],
  ["XDG_STATE_HOME", ownerPath("owner-state")],
  ["TMPDIR", ownerPath("owner-temp")],
];
const owner = { HOME: root, PATH: process.env.PATH };
if (process.env.SystemRoot) owner.SystemRoot = process.env.SystemRoot;
for (const [name, value] of fixtures) {
  if (value) owner[name] = value;
}
const config = owner.XDG_CONFIG_HOME || join(root, ".config");
for (const name of ["gh", "git"]) {
  mkdirSync(join(config, name), { recursive: true });
}
writeFileSync(join(config, "gh", "config"), "fixture-user");
writeFileSync(join(config, "git", "config"), "[user]\n  name = fixture-user\n");

const client = { ...owner };
const serverVariables = [
  "OPENCODE_PASSWORD",
  "OPENCODE_SERVER_PASSWORD",
  "OPENCODE_SERVER_URL",
];
for (const name of serverVariables) client[name] = "fixture-server-value";
for (const [name, value] of fixtures) {
  const scoped = join(root, "scoped", name);
  client[name] = scoped;
  process.env[`ADE_OPENCODE_TOOL_${name}`] = value;
  process.env[name] = scoped;
}
let called = false;
const hookEnv = { ...client };
await plugin.setup({
  shell: {
    async hook(name, callback) {
      assert.equal(name, "create.before");
      await callback({ env: hookEnv });
      called = true;
    },
  },
});
assert.ok(called);
for (const name of serverVariables) {
  assert.equal(Object.hasOwn(hookEnv, name), false, `${pin}: ${name}`);
  assert.equal(client[name], "fixture-server-value");
}
const fakeGh = join(root, "fake-gh.mjs");
writeFileSync(
  fakeGh,
  `
  import assert from "node:assert/strict";
  import { readFileSync } from "node:fs";
  import { join } from "node:path";
  for (const name of ${JSON.stringify(serverVariables)}) {
    assert.equal(Object.hasOwn(process.env, name), false);
  }
  const config = process.env.XDG_CONFIG_HOME || join(process.env.HOME, ".config");
  process.stdout.write(readFileSync(join(config, "gh", "config"), "utf8"));
`,
);
const nested = join(root, "nested-tool.mjs");
writeFileSync(
  nested,
  `
  import { spawnSync } from "node:child_process";
  const child = spawnSync(process.execPath, [process.argv[2]], { encoding: "utf8", timeout: 3000 });
  if (child.status !== 0) process.exit(1);
  process.stdout.write(child.stdout);
`,
);
const identity = spawnSync(process.execPath, [nested, fakeGh], {
  env: hookEnv,
  encoding: "utf8",
  timeout: 5000,
});
assert.equal(identity.status, 0);
assert.equal(identity.stdout, "fixture-user");
const git = spawnSync("git", ["config", "--global", "user.name"], {
  env: hookEnv,
  encoding: "utf8",
  timeout: 5000,
});
assert.equal(git.status, 0);
assert.equal(git.stdout.trim(), "fixture-user");
assert.equal(
  readFileSync(join(config, "gh", "config"), "utf8"),
  identity.stdout,
);
for (const [name, value] of fixtures) {
  assert.equal(hookEnv[name], value);
  assert.equal(process.env[name], client[name]);
}
