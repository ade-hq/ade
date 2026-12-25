// ADE-748, a probe, never merged: each rule broken by itself in a copy of its own,
// and the phone's unit cases run on all copies at once.
import { execFile } from "node:child_process";
import {
  cpSync,
  mkdirSync,
  readFileSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { resolve } from "node:path";

const turn = "ui/src/phone/turn.ts";
const session = "ui/src/phone/session.ts";
const source = "ui/src/data/core-source.ts";
const breaks = {
  "nothing broken": [],
  "every window connects": [
    [session, "!suspended && !turn.mine()", "!suspended && false"],
  ],
  "a window that turns up does not take it": [
    [
      turn,
      'request("asked", visible());',
      'request(visible() ? "queued" : "asked");',
    ],
  ],
  "the focus does not count": [
    [turn, "const focused = () => take();", "const focused = () => undefined;"],
  ],
  "a turn during another steal is lost": [
    [turn, 'if (claim.state !== "kept") confirm(claim);', ""],
  ],
  "the loser does not queue": [
    [turn, 'else if (visible()) request("queued");', ""],
  ],
  "the loser keeps its connection": [
    [
      session,
      "        active.link.abandon();\n        active.client.close();\n",
      "",
    ],
  ],
  "the loser says farewell": [
    [
      session,
      "        active.link.abandon();\n        active.client.close();\n",
      "        active.client.close();\n",
    ],
  ],
  "a hidden holder keeps the lock": [
    [
      turn,
      '    else if (claim?.state === "held") {\n      claim.state = "kept";\n      claim.end();\n    }\n',
      "",
    ],
  ],
  "a hidden holder just lets go": [
    [
      turn,
      '      claim.state = "kept";\n      claim.end();\n',
      "      leave();\n      events.lost();\n",
    ],
  ],
  "a hidden window waits on": [
    [turn, 'if (claim?.state === "queued") leave();\n    else if', "if"],
  ],
  "one opened hidden takes it": [
    [turn, 'request("asked", visible());', 'request("asked", true);'],
  ],
  "one that comes back at once is not heard": [
    [turn, "if (returned) take();\n    else if", "if"],
  ],
  "a dial under way goes on": [[session, "        dialling?.giveWay();\n", ""]],
  "a closed page keeps the lock": [
    [session, "            turn.leave();\n", ""],
  ],
  "a waited press is not refused": [
    ["ui/src/phone/press.ts", "    refuse(true);\n", ""],
  ],
  "a press before the connection counts as a new one": [
    [source, "waits: () => unconnected,", "waits: () => givenAway,"],
  ],
  "the next connection does not know of it": [
    [
      source,
      "        client = connected;\n        holdActs();\n",
      "        client = connected;\n",
    ],
  ],
  "a held key is a new press": [
    [
      "ui/src/phone/press.ts",
      "    if ((event as Partial<KeyboardEvent>).repeat) return;\n",
      "",
    ],
  ],
  "a drag ends with its pointer": [
    ["ui/src/phone/press.ts", "if (!dragged) endIn(0);", "endIn(0);"],
  ],
  "what follows the release is let through": [
    ["ui/src/phone/press.ts", "FOLLOWS_MS = 5_000", "FOLLOWS_MS = 0"],
  ],
  "a press that ended in time is held against the next": [
    ["ui/src/phone/press.ts", "if (waits()) allow();\n    else timer", "timer"],
  ],
  "the values go after 4 s": [[source, "if (!givenAway) held =", "held ="]],
};
const run = (name, changes, index) =>
  new Promise((done) => {
    const copy = resolve(`.tmp/breaks/${index}`);
    mkdirSync(copy, { recursive: true });
    for (const path of ["ui", "package.json", "scripts", "contracts", "crates"])
      cpSync(path, `${copy}/${path}`, {
        recursive: true,
        filter: (from) => !/node_modules|\/dist$|\/target$/.test(from),
      });
    symlinkSync(resolve("node_modules"), `${copy}/node_modules`);
    for (const [file, from, to] of changes) {
      const text = readFileSync(`${copy}/${file}`, "utf8");
      if (text.split(from).length !== 2)
        throw new Error(`${name}: not found once in ${file}`);
      writeFileSync(
        `${copy}/${file}`,
        text.replace(from, () => to),
      );
    }
    execFile(
      "node",
      [
        resolve("node_modules/vitest/vitest.mjs"),
        "run",
        "--config",
        "ui/vite.config.ts",
        "src/phone/",
        "--reporter=json",
      ].filter(Boolean),
      { cwd: copy, maxBuffer: 1 << 28, timeout: 170_000 },
      (_error, out, err) => {
        try {
          const report = JSON.parse(
            readFileSync(`${copy}/ui/.vitest/json/output.json`, "utf8"),
          );
          const red = report.testResults
            .flatMap(({ assertionResults }) => assertionResults)
            .filter(({ status }) => status === "failed");
          console.log(
            `BREAK ${name}: ${red.length} red of ${report.numTotalTests}`,
          );
          for (const { title, failureMessages } of red)
            console.log(
              `BREAK    ${title} | ${failureMessages[0]?.split("\n")[0].slice(0, 160)}`,
            );
        } catch {
          console.log(
            `BREAK ${name}: no report\n${out.slice(-600)}\n${err.slice(-600)}`,
          );
        }
        done();
      },
    );
  });
const jobs = Object.entries(breaks).map(
  ([name, changes], index) =>
    () =>
      run(name, changes, index),
);
await Promise.all(
  Array.from({ length: 4 }, async () => {
    for (let job = jobs.shift(); job; job = jobs.shift()) await job();
  }),
);
