import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { createReadStream } from "node:fs";
import { stat, writeFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, resolve, sep } from "node:path";
import { createInterface } from "node:readline";

const [binary, project] = process.argv.slice(2);
if (!binary || (project !== "chromium" && project !== "webkit"))
  throw new Error("Usage: run.mjs <native endpoint binary> <chromium|webkit>");

const site = resolve(process.env.ADE_PHONE_TEST_SITE ?? ".tmp/phone-site");
const input = ".tmp/phone-e2e.json";
const secret = randomBytes(24).toString("base64url");
const build = "0.1.0-43+abcdef123456";
const contentTypes = {
  ".html": "text/html",
  ".css": "text/css",
  ".js": "text/javascript",
  ".wasm": "application/wasm",
  ".woff2": "font/woff2",
};

const server = createServer(async (request, response) => {
  try {
    const pathname = decodeURIComponent(
      new URL(request.url, "http://localhost").pathname,
    );
    const path = resolve(
      site,
      "." + pathname + (pathname === "/" ? "index.html" : ""),
    );
    if (!path.startsWith(site + sep) || !(await stat(path)).isFile()) {
      response.writeHead(404).end();
      return;
    }
    response.writeHead(200, {
      "Content-Type": contentTypes[extname(path)] ?? "application/octet-stream",
    });
    createReadStream(path).pipe(response);
  } catch {
    response.writeHead(404).end();
  }
});
const fixture = spawn(binary, {
  stdio: ["ignore", "pipe", "inherit"],
  env: {
    ...process.env,
    ADE_TEST_PAIR_SECRET: secret,
    ADE_TEST_UI_BUILD: build,
  },
});
const ready = createInterface({ input: fixture.stdout });
let timer;
try {
  const [line] = await Promise.race([
    once(ready, "line"),
    once(fixture, "exit").then(([code]) => {
      throw new Error(`Native endpoint exited (${code})`);
    }),
    new Promise((_, reject) => {
      timer = setTimeout(
        () => reject(new Error("Native endpoint did not reach its relay")),
        20_000,
      );
    }),
  ]);
  const { endpoint, relay } = JSON.parse(line);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const origin = `http://127.0.0.1:${server.address().port}`;
  await writeFile(
    input,
    JSON.stringify({ origin, endpoint, relay, secret, build }),
    { mode: 0o600 },
  );
  const test = spawn(
    "bash",
    ["scripts/browser-e2e.sh", `--project=${project}`],
    {
      stdio: "inherit",
      env: {
        ...process.env,
        ADE_PLAYWRIGHT_CONFIG: "ui/playwright.phone.config.ts",
        ADE_PLAYWRIGHT_NETWORK: "host",
      },
    },
  );
  const [code] = await once(test, "exit");
  process.exitCode = code ?? 1;
} finally {
  clearTimeout(timer);
  ready.close();
  fixture.kill();
  server.close();
  await rm(input, { force: true });
}
