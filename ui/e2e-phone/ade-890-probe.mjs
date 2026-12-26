// Throw-away hosted probe. Only the test's wait belongs on the delivery branch.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const spec = "ui/e2e-phone/windows.spec.ts";
const fixtureRunner = "ui/e2e-phone/run.mjs";
const suiteRunner = "scripts/phone-e2e.sh";
const original = readFileSync(spec, "utf8");
const title = "a key pressed in the terminal of the waiting window is not swallowed in silence";
const wait = `  await expect(
    terminals.getByRole("button", { name: "New terminal" }),
  ).toBeEnabled();
`;
const alert = "The connection was lost. It is not known whether adehq did this: check before you repeat it.";
const driver = readFileSync(fixtureRunner, "utf8").replace(
  '["scripts/browser-e2e.sh", `--project=${project}`]',
  '["scripts/browser-e2e.sh", `--project=${project}`, ...JSON.parse(process.env.ADE_890_ARGS)]',
);
assert.notEqual(driver, readFileSync(fixtureRunner, "utf8"));
writeFileSync(fixtureRunner, driver);
const runner = readFileSync(suiteRunner, "utf8");
const suiteStart = runner.indexOf("projects=(chromium webkit)");
assert(suiteStart > 0);
const target = join(process.env.RUNNER_TEMP, "ade-phone-target");
const env = { ...process.env, CARGO_TARGET_DIR: target };
writeFileSync(suiteRunner, runner.slice(0, suiteStart));
let build;
try {
  build = spawnSync("bash", [suiteRunner], { stdio: "inherit", env });
} finally {
  writeFileSync(suiteRunner, runner);
}
assert.equal(build.status, 0, "build the phone fixture");
const core = join(target, "debug/ade-core");
const version = spawnSync(core, ["--version"], { encoding: "utf8" });
assert.equal(version.status, 0);
const buildId = version.stdout.trim().replace(/^ade-core /, "");

// Delay the one decrypted response at the fixture's JS/wasm boundary, while
// keeping the terminal events and the later attach replies moving.
const glue = String.raw`
{
  const send = PhoneStream.prototype.send_frame;
  const receive = PhoneStream.prototype.receive_frame;
  const decoder = new TextDecoder();
  const watched = new WeakMap();
  const frameOf = (bytes) => bytes[0] === 0
    ? JSON.parse(decoder.decode(bytes.subarray(1)))
    : undefined;
  const state = { held: false, releaseSoon: undefined };
  window.ade890 = state;
  PhoneStream.prototype.send_frame = function (bytes, limit) {
    const request = frameOf(bytes);
    if (request?.t === "req" && request.op === "terminal.create") {
      watched.set(this, { id: request.id, read: undefined, delay: undefined });
    }
    return send.call(this, bytes, limit);
  };
  PhoneStream.prototype.receive_frame = async function (limit) {
    for (;;) {
      const own = watched.get(this);
      if (!own) {
        const bytes = await receive.call(this, limit);
        if (!watched.has(this)) return bytes;
        watched.get(this).read = Promise.resolve(bytes);
        continue;
      }
      const read = own.read ??= receive.call(this, limit);
      const bytes = own.delay ? await Promise.race([read, own.delay]) : await read;
      if (bytes === own.held) {
        own.delay = undefined;
        return bytes;
      }
      own.read = undefined;
      const response = frameOf(bytes);
      if (response?.t !== "res" || response.id !== own.id) return bytes;
      own.held = bytes;
      own.delay = new Promise((release) => {
        state.releaseSoon = (waitForTakeover) => {
          const timer = new Promise((done) => setTimeout(done, 300));
          const takeover = waitForTakeover
            ? new Promise((done) => { state.taken = done; })
            : undefined;
          void Promise.all([timer, takeover]).then(() => release(bytes));
        };
      });
      state.held = true;
    }
  };
}
`;
const inject = `  await first.route("**/ade_phone.js", async (route) => {
    const response = await route.fetch();
    await route.fulfill({ response, body: (await response.text()) + ${JSON.stringify(glue)} });
  });
`;
const release = (red) => `  await expect.poll(() => first.evaluate(() => Reflect.get(window, "ade890")?.held)).toBe(true);
  await first.evaluate(() => { Reflect.get(window, "ade890").releaseSoon(${red}); });
`;
const cut = original.indexOf(`test("${title}"`);
const end = original.indexOf('\ntest("the waiting window has', cut);
assert(cut > 0 && end > cut);
const scenario = original.slice(cut, end);
assert(scenario.includes(wait));

function run(caseName, count) {
  const result = spawnSync(process.execPath, [
    fixtureRunner, join(target, "debug/examples/phone-core"), "chromium", buildId, core, "windows",
  ], {
    encoding: "utf8",
    env: { ...env, ADE_890_ARGS: JSON.stringify(["--grep", caseName, "--repeat-each", String(count), "--reporter", "list", "--retries", "0"]) },
  });
  process.stdout.write(result.stdout ?? "");
  process.stderr.write(result.stderr ?? "");
  return result;
}

try {
  for (const variant of ["held red", "held green"]) {
    const name = `${title} (${variant})`;
    const red = variant === "held red";
    let test = scenario
      .replace(title, name)
      .replace("  await pair(first, request);", `${inject}  await pair(first, request);`)
      .replace(wait, release(red) + (red ? "" : wait));
    if (red)
      test = test
        .replace(
          "  await waits(first);",
          '  await waits(first);\n  await first.evaluate(() => { Reflect.get(window, "ade890").taken(); });',
        )
        .replace(
          "  await expect(refusal).toHaveCount(0);",
          `  try {
    await expect(refusal).toHaveCount(0);
  } catch (error) {
    console.log("Alert before the key:", (await refusal.allTextContents()).join(" "));
    throw error;
  }`,
        );
    writeFileSync(spec, original.slice(0, cut) + test + original.slice(end));
    const result = run(variant, 1);
    assert(result.stdout?.includes(name), `Playwright ran ${name}`);
    if (red) {
      assert.equal(result.status, 1, "the held answer fails without the wait");
      assert(result.stdout.includes(alert), "the before-key assertion sees the lost answer");
      assert.match(result.stdout, /expect\(refusal\)\.toHaveCount\(0\)/);
      assert.match(result.stdout, /1 failed/);
    } else {
      assert.equal(result.status, 0, "the held answer passes with the wait");
      assert.match(result.stdout, /1 passed/);
    }
  }
  writeFileSync(spec, original);
  const ordinary = run(title, 30);
  assert.equal(ordinary.status, 0, "the ordinary case passes with the wait");
  assert.equal(ordinary.stdout.split("\n").filter((line) => line.includes(title)).length, 30);
  assert.match(ordinary.stdout, /30 passed/);
} finally {
  writeFileSync(spec, original);
}
