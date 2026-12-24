import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { once } from "node:events";
import { createReadStream } from "node:fs";
import { stat, writeFile, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { extname, resolve, sep } from "node:path";
import { createInterface } from "node:readline";
import { startSlowLink } from "./slow-link.mjs";
import { startRealCore } from "./core.mjs";

const [fixtureBinary, project, build, coreBinary, suite] =
  process.argv.slice(2);
// ADE-57 accounts; ADE-65 single-agent; ADE-72 size-owner; ADE-167 control: each on a real core
// of its own.
const suites = [
  "accounts",
  "single-agent",
  "size-owner",
  "control",
  "owner-pages",
  "load",
];
if (
  !fixtureBinary ||
  !build ||
  (project !== "chromium" && project !== "webkit") ||
  (suite !== undefined && (!suites.includes(suite) || !coreBinary))
)
  throw new Error(
    "Usage: run.mjs <native fixture binary> <chromium|webkit> <build> [core binary [accounts|single-agent|size-owner|control|owner-pages|load]]",
  );

const site = resolve(".tmp/phone-site");
const input = ".tmp/phone-e2e.json";
const secret = randomBytes(24).toString("base64url");
const contentTypes = {
  ".html": "text/html",
  ".css": "text/css",
  ".js": "text/javascript",
  ".wasm": "application/wasm",
  ".woff2": "font/woff2",
};

let core;
/** ADE-658: the relay again, behind a named round trip; ADE-677: and the site. */
let slow;
let slowSite;
/** ADE-677: what the browser asked the site for since the last look. */
let served = [];

/** What the public site answers with, read from it on 24 December 2026. */
function caching(pathname) {
  if (/^\/(assets|ui)\//.test(pathname))
    return "public, max-age=31536000, immutable";
  return pathname === "/ade_phone.js"
    ? "private, no-cache, no-store"
    : "no-cache";
}
const server = createServer(async (request, response) => {
  try {
    const pathname = decodeURIComponent(
      new URL(request.url, "http://localhost").pathname,
    );
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/revoke" &&
      core
    ) {
      await core.revoke();
      response.writeHead(204).end();
      return;
    }
    // ADE-57: each accounts test pairs anew and starts without accounts.
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/accounts/rulesync-handover" &&
      core &&
      suite === "accounts"
    ) {
      const params = new URL(request.url, "http://localhost").searchParams;
      const state = [...params.keys()].every((key) =>
        ["action", "accountId"].includes(key),
      )
        ? await core.rulesyncHandover({
            action: params.get("action"),
            accountId: params.get("accountId"),
          })
        : null;
      response.writeHead(state ? 200 : 400, {
        "Content-Type": "application/json",
      });
      response.end(JSON.stringify(state));
      return;
    }
    if (request.method === "POST" && pathname === "/_phone-e2e/offer" && core) {
      // The size-owner suite keeps two browsers paired at once.
      const link = await core.newOffer(suite !== "size-owner");
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify({ link }));
      return;
    }
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/accounts/reset" &&
      core
    ) {
      await core.resetAccounts();
      response.writeHead(204).end();
      return;
    }
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/accounts/change" &&
      core
    ) {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      const change = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      if (change.removeClient) await core.removeClient(change.removeClient);
      else if (change.restoreClient)
        await core.removeClient(change.restoreClient, true);
      else await core.changeHome(change.home, change.change);
      response.writeHead(204).end();
      return;
    }
    // ADE-65 B1: the owner restarts the agent from another connection, and
    // reads the agent tab's generation afterwards.
    if (
      request.method === "POST" &&
      (pathname === "/_phone-e2e/agent/restart" ||
        pathname === "/_phone-e2e/agent/state") &&
      core
    ) {
      const result =
        pathname === "/_phone-e2e/agent/restart"
          ? await core.restartAgent()
          : await core.agentState();
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify(result));
      return;
    }
    // ADE-167: an outside `ade session open` that waits for the owner, and
    // how it ended.
    if (
      request.method === "POST" &&
      (pathname === "/_phone-e2e/control/ask" ||
        pathname === "/_phone-e2e/control/outcome") &&
      core &&
      suite === "control"
    ) {
      const chunks = [];
      for await (const chunk of request) chunks.push(chunk);
      const { name } = JSON.parse(Buffer.concat(chunks).toString("utf8"));
      if (pathname === "/_phone-e2e/control/ask") {
        await core.askSession(name);
        response.writeHead(204).end();
      } else {
        response.writeHead(200, { "Content-Type": "application/json" });
        response.end(JSON.stringify(await core.sessionOutcome(name)));
      }
      return;
    }
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/owner-pages" &&
      suite === "owner-pages" &&
      core
    ) {
      const action = new URL(request.url, "http://localhost").searchParams.get(
        "action",
      );
      const result = await core.ownerPagesAction(action);
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify(result));
      return;
    }
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/network" &&
      slow
    ) {
      const ms = Number(
        new URL(request.url, "http://localhost").searchParams.get("ms"),
      );
      slow.setRoundTrip(ms);
      slowSite.setRoundTrip(ms);
      response.writeHead(204).end();
      return;
    }
    if (pathname === "/_phone-e2e/served") {
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify(served));
      served = [];
      return;
    }
    // ADE-72: the core's trace of the sizes it gave a terminal's PTY.
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/size/watch" &&
      core
    ) {
      await core.startSizeWatch();
      response.writeHead(204).end();
      return;
    }
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/size/reset" &&
      core
    ) {
      await core.closeTerminals();
      response.writeHead(204).end();
      return;
    }
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/size/marks" &&
      core
    ) {
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify(core.readSizeMarks()));
      return;
    }
    if (
      request.method === "POST" &&
      pathname === "/_phone-e2e/notification" &&
      core
    ) {
      const notice = await core.notify();
      response.writeHead(200, { "Content-Type": "application/json" });
      response.end(JSON.stringify(notice));
      return;
    }
    const path = resolve(
      site,
      "." + pathname + (pathname === "/" ? "index.html" : ""),
    );
    if (!path.startsWith(site + sep) || !(await stat(path)).isFile()) {
      served.push([pathname, 404]);
      response.writeHead(404).end();
      return;
    }
    const { mtimeMs, size } = await stat(path);
    const etag = `W/"${Math.floor(mtimeMs / 1000).toString(16)}-${size.toString(16)}"`;
    const headers = {
      "Content-Type": contentTypes[extname(path)] ?? "application/octet-stream",
      "Cache-Control": caching(pathname),
      ETag: etag,
      "Last-Modified": new Date(mtimeMs).toUTCString(),
    };
    if (request.headers["if-none-match"] === etag) {
      served.push([pathname, 304]);
      response.writeHead(304, headers).end();
      return;
    }
    served.push([pathname, 200]);
    response.writeHead(200, headers);
    createReadStream(path).pipe(response);
  } catch (error) {
    if (request.method === "POST") {
      console.error(error.message);
      response.writeHead(500).end();
    } else {
      response.writeHead(404).end();
    }
  }
});
const fixture = spawn(fixtureBinary, coreBinary ? ["--relay-only"] : [], {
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
      throw new Error(`Native fixture exited (${code})`);
    }),
    new Promise((_, reject) => {
      timer = setTimeout(
        () => reject(new Error("Native fixture did not start")),
        20_000,
      );
    }),
  ]);
  const { endpoint, relay } = JSON.parse(line);
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const origin = `http://127.0.0.1:${server.address().port}`;
  if (suite === "load") {
    slow = await startSlowLink(relay);
    slowSite = await startSlowLink(origin, { shared: true });
  }
  if (coreBinary) {
    core = await startRealCore(coreBinary, origin, relay, {
      accounts:
        suite === "accounts" ||
        suite === "single-agent" ||
        suite === "load" ||
        suite === "owner-pages",
      claudeAccount:
        suite === "single-agent" || suite === "load" || suite === "owner-pages",
      control: suite === "control" || suite === "owner-pages",
      ownerPages: suite === "owner-pages",
    });
    if (core.build !== build)
      throw new Error("Browser build differs from the core's welcome");
  }
  const pairing = core
    ? {
        offer: core.offer,
        projectName: core.projectName,
        claudeAccount: core.claudeAccount,
        home: core.home,
        realCore: true,
        ...(suite ? { suite } : {}),
        ...(suite === "load" ? { probed: process.env.ADE_PROBED_PAGE } : {}),
        ...(slow ? { slowRelay: slow.origin, slowSite: slowSite.origin } : {}),
      }
    : { endpoint, secret };
  await writeFile(input, JSON.stringify({ origin, relay, build, ...pairing }), {
    mode: 0o600,
  });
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
  slow?.close();
  slowSite?.close();
  await core?.close();
  await rm(input, { force: true });
}
