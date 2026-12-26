// How long `claude auth status` takes in an empty folder: nobody is signed in and nothing is sent.
import { spawn } from "node:child_process";
import { mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
const program = resolve(process.argv[2]);
const env = { ...process.env, CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC: "1", DISABLE_AUTOUPDATER: "1" };
const once = (folder) =>
  new Promise((done, fail) => {
    const begun = performance.now();
    const child = spawn(program, ["auth", "status"], { env: { ...env, CLAUDE_CONFIG_DIR: folder }, stdio: ["ignore", "pipe", "ignore"] });
    let first;
    child.stdout.on("data", () => (first ??= performance.now() - begun));
    child.on("error", fail);
    child.on("close", (code) => done({ first, end: performance.now() - begun, code }));
  });
const say = (what, all) => {
  const sorted = all.map((one) => one.end).sort((a, b) => a - b);
  const codes = [...new Set(all.map((one) => one.code))];
  console.log(`ran: ${what}: ${sorted.length} questions, first of all ${Math.round(all[0].end)} ms, median ${Math.round(sorted[Math.floor(sorted.length / 2)])} ms, worst ${Math.round(sorted.at(-1))} ms, exit codes ${codes}`);
};
const folder = mkdtempSync(join(tmpdir(), "nobody-"));
const alone = [];
for (let i = 0; i < 20; i++) alone.push(await once(folder));
say("one at a time", alone);
const beside = [];
for (let i = 0; i < 5; i++) beside.push(...(await Promise.all([1, 2, 3, 4].map(() => once(mkdtempSync(join(tmpdir(), "nobody-")))))));
say("four folders at once", beside);
