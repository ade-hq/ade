// ADE-676: the phone's page comes back from the background, on a real core and a
// real relay. A connection that lives is kept, and the one dialled beside it is
// dropped; a connection that was cut meanwhile is replaced. The page is told that
// it was hidden, as in connection.spec.ts: the browser itself never sleeps.
import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type APIRequestContext,
  type Page,
  type WebSocket as OpenSocket,
} from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  relay: string;
  projectName: string;
};

test.use({ viewport: { width: 390, height: 844 } });
test.describe.configure({ timeout: 90_000 });

async function link(request: APIRequestContext, change: string) {
  const answer = await request.post(`/_phone-e2e/link?${change}`);
  expect(answer.ok()).toBe(true);
}

/** Pairs a phone whose way to the relay is the link, and opens the project. */
async function phone(page: Page, request: APIRequestContext, trip: number) {
  /** The sockets to the relay that are open, in the order they were opened. */
  const open: OpenSocket[] = [];
  page.on("websocket", (socket) => {
    open.push(socket);
    socket.on("close", () => open.splice(open.indexOf(socket), 1));
  });
  await link(request, `round-trip=${String(trip)}`);
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const url = new URL(((await offer.json()) as { link: string }).link);
  const fields = new URLSearchParams(url.hash.slice(1));
  fields.set("r", new URL(fixture.relay).origin);
  url.hash = fields.toString();
  try {
    await page.goto(url.href);
  } catch {
    throw new Error("The test browser could not open the pairing offer");
  }
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 40_000 });
  await expect(line(page)).toHaveCount(0);
  // Pairing had a connection of its own.
  await expect.poll(() => open.length).toBe(1);
  return open;
}

/** The line above the page that says how the connection is. */
const line = (page: Page) => page.locator(".core-status[data-core]");

const hide = (page: Page) =>
  page.evaluate(() => {
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "hidden",
    });
    document.dispatchEvent(new Event("visibilitychange"));
  });

const show = (page: Page) =>
  page.evaluate(() => {
    Reflect.deleteProperty(document, "visibilityState");
    document.dispatchEvent(new Event("visibilitychange"));
  });

type Mark = { at: number; what: string; socket?: number };

// ADE-676, a probe, never merged: a return after the relay's side has closed the
// socket. Which further sockets of the phone's key live beside the new
// connection, and whether the terminal goes on being drawn meanwhile.
const which = readFileSync(".tmp/probe-page", "utf8");

test("the rounds of a return after the relay closed the socket", async ({
  page,
  request,
  browserName,
}) => {
  test.setTimeout(280_000);
  await page.addInitScript(() => {
    const shared = globalThis as { adeMarks?: Mark[] };
    const marks = (shared.adeMarks ??= []);
    const mark = (what: string, socket?: number) =>
      marks.push({ at: performance.now(), what, socket });
    const numbers = new WeakMap<WebSocket, number>();
    let count = 0;
    const Plain = globalThis.WebSocket;
    const close = Plain.prototype.close;
    Plain.prototype.close = function (code?: number, reason?: string) {
      mark("close()", numbers.get(this));
      if (code === undefined) close.call(this);
      else close.call(this, code, reason);
    };
    globalThis.WebSocket = class extends Plain {
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        count += 1;
        const socket = count;
        numbers.set(this, socket);
        mark("opened", socket);
        this.addEventListener("message", () => mark("message", socket));
        this.addEventListener("close", () => mark("gone", socket));
      }
    };
    // Drawn as text, so that what is on the screen can be read.
    Reflect.set(globalThis, "ADE_RENDERER", "dom");
    let newest = "";
    setInterval(() => {
      const text = document.querySelector(".terminal-screen .xterm-rows");
      const last = text?.textContent.match(/\d{10}\.\d{9}/g)?.at(-1) ?? "";
      if (last > newest) {
        newest = last;
        // How old the newest line is when it is first seen on the screen.
        mark(`drawn ${String(Date.now() - Number(last) * 1_000)}`);
      }
    }, 50);
    let shown = false;
    new MutationObserver(() => {
      const now = !!document.querySelector(".core-status[data-core]");
      if (now !== shown) mark(now ? "line" : "line gone");
      shown = now;
    }).observe(document, { childList: true, subtree: true });
  });
  await phone(page, request, 100);
  await page.getByRole("tab", { name: "Terminals" }).click();
  const terminals = page.locator(".project-terminals");
  await terminals.getByRole("button", { name: "New terminal" }).click();
  await expect(terminals.locator(".terminal-screen")).toHaveAttribute(
    "data-attachment",
    "attached",
  );
  await terminals.locator("textarea.xterm-helper-textarea").focus();
  await page.keyboard.type("while sleep 0.25; do date +%s.%N; done");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(4_000);

  // When the relay's side closes the socket, and the round trip of the new way.
  const rounds = [100, 300, 100, 300, 100, 300].flatMap((trip) => [
    { trip, cut: "closed", name: "closed just before" },
    { trip, cut: "later", name: "closed 40 ms after" },
  ]);
  const now = () => page.evaluate(() => performance.now());
  const starts: number[] = [];
  const returned: number[] = [];
  for (const { trip, cut } of rounds) {
    starts.push(await now());
    await link(request, `round-trip=${String(trip)}`);
    await hide(page);
    await link(request, `cut=${cut}`);
    returned.push(await now());
    await show(page);
    await page.waitForTimeout(6_000);
  }
  const marks = await page.evaluate(
    () => (globalThis as { adeMarks?: Mark[] }).adeMarks ?? [],
  );
  const end = await page.evaluate(() => performance.now());
  const say = (text: string) => {
    console.log(`ADE-676 ${browserName} ${which} ${text}`);
  };
  const seconds = (at: number | undefined, from: number) =>
    at === undefined ? "never" : `${((at - from) / 1000).toFixed(1)}`;
  const of = (socket: number | undefined, what: string) =>
    marks.find((mark) => mark.socket === socket && mark.what === what)?.at;
  const ended = (socket: number | undefined) =>
    Math.min(
      of(socket, "close()") ?? Number.POSITIVE_INFINITY,
      of(socket, "gone") ?? Number.POSITIVE_INFINITY,
    );
  /** How often something happened, the longest time without it, and the last. */
  const quiet = (what: "heard" | "drawn", since: number, until: number) => {
    const seen = marks.filter(
      (mark) =>
        mark.what.startsWith(what) && mark.at >= since && mark.at < until,
    );
    const longest = Math.max(
      ...[...seen.map(({ at }) => at), until].map(
        (at, index) => at - (seen[index - 1]?.at ?? since),
      ),
    );
    const age = what === "drawn" ? seen.at(-1)?.what.split(" ")[1] : undefined;
    return {
      longest,
      text: `${what} ${String(seen.length)}, ${(seen.length / ((until - since) / 1000)).toFixed(1)} a second, longest pause ${(longest / 1000).toFixed(2)}${age === undefined ? "" : `, last line ${Number(age).toFixed(0)} ms old when drawn`}`,
    };
  };
  const cutFirst = starts[0] ?? end;
  say(
    `CONTROL, 3 s before the first cut: ${quiet("heard", cutFirst - 3_000, cutFirst).text}; ${quiet("drawn", cutFirst - 3_000, cutFirst).text}`,
  );
  let redials = 0;
  let beside = 0;
  let silences = 0;
  for (const [round, from] of returned.entries()) {
    const start = starts[round] ?? from;
    const until = starts[round + 1] ?? end;
    const inside = marks.filter(({ at }) => at >= start && at < until);
    const up = inside.find(({ what }) => what === "answered hello")?.at;
    const name = `round ${String(round + 1)} +${String(rounds[round]?.trip)} ${rounds[round]?.name ?? ""}`;
    if (up === undefined) {
      say(`${name}: no new connection`);
      continue;
    }
    const sockets = inside.filter(({ what }) => what === "opened");
    redials += sockets.length - 1;
    beside += sockets.filter(({ socket }) => ended(socket) > up).length - 1;
    const heard = quiet("heard", up, until);
    const drawn = quiet("drawn", up, until);
    if (heard.longest > 1_000 || drawn.longest > 1_000) silences += 1;
    say(
      `${name}: new up ${seconds(up, from)}; sockets ${sockets
        .map(({ at, socket }) => {
          const over = ended(socket);
          const how = of(socket, "close()") === over ? "closed" : "LOST";
          return `${String(socket)} from ${((at - from) / 1000).toFixed(2)} ${over < until ? `${how} ${((over - from) / 1000).toFixed(2)}` : "to the end"}`;
        })
        .join(", ")}; ${heard.text}; ${drawn.text}`,
    );
  }
  say(
    `IN ALL ${String(returned.length)} returns: ${String(redials)} further sockets, ${String(beside)} still held once the new connection was up, ${String(silences)} rounds with a silence over 1 s`,
  );
});

test("pictures of the terminal as a phone draws it", async ({
  page,
  request,
  browserName,
}, info) => {
  await phone(page, request, 100);
  await page.getByRole("tab", { name: "Terminals" }).click();
  const terminals = page.locator(".project-terminals");
  await terminals.getByRole("button", { name: "New terminal" }).click();
  const screen = terminals.locator(".terminal-screen");
  await expect(screen).toHaveAttribute("data-attachment", "attached");
  await terminals.locator("textarea.xterm-helper-textarea").focus();
  await page.keyboard.type("while sleep 0.25; do date +%s.%N; done");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(2_000);
  const picture = async (name: string) => {
    await page.screenshot({
      path: info.outputPath(`${browserName}-${which}-${name}.png`),
    });
    console.log(
      `ADE-676 ${browserName} ${which} picture ${name} at ${(Date.now() / 1000).toFixed(1)}`,
    );
  };
  await picture("1-before");
  await hide(page);
  await link(request, "cut=closed");
  await show(page);
  await page.waitForTimeout(3_000);
  await picture("2-after");
  await page.waitForTimeout(3_000);
  await picture("3-later");
});
