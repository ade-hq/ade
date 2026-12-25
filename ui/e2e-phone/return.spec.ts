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
const which = process.env.ADE_PROBE_PAGE ?? "?";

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
    let shown = false;
    new MutationObserver(() => {
      const now = !!document.querySelector(".core-status[data-core]");
      if (now !== shown) mark(now ? "line" : "line gone");
      shown = now;
    }).observe(document, { childList: true, subtree: true });
    new MutationObserver((changes) => {
      if (
        changes.some(({ target }) =>
          (target instanceof Element ? target : target.parentElement)?.closest(
            ".terminal-screen",
          ),
        )
      )
        mark("drawn");
    }).observe(document, {
      characterData: true,
      childList: true,
      subtree: true,
    });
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
  await page.keyboard.type("while sleep 0.25; do date +%T.%N; done");
  await page.keyboard.press("Enter");
  await page.waitForTimeout(3_000);

  const trips = [100, 300, 100, 300, 100, 300, 100, 300, 100, 300];
  const returned: number[] = [];
  for (const trip of trips) {
    await link(request, `round-trip=${String(trip)}`);
    await hide(page);
    await link(request, "cut=closed");
    returned.push(await page.evaluate(() => performance.now()));
    await show(page);
    await page.waitForTimeout(7_000);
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
  let late = 0;
  let beside = 0;
  let silences = 0;
  for (const [round, from] of returned.entries()) {
    const until = returned[round + 1] ?? end;
    const inside = marks.filter(({ at }) => at >= from && at < until);
    const up = inside.find(({ what }) => what === "answered hello")?.at;
    if (up === undefined) {
      say(`round ${String(round + 1)}: no new connection`);
      continue;
    }
    // iroh hears of the cut before the page is seen again.
    const sockets = marks.filter(
      ({ at, what }) => what === "opened" && at > from - 500 && at < until,
    );
    const lives = sockets.filter(({ socket }) => ended(socket) > up);
    late += sockets.filter(({ at }) => at > up).length;
    beside += Math.max(0, lives.length - 1);
    const drawn = inside
      .filter(({ at, what }) => what === "drawn" && at >= up)
      .map(({ at }) => at);
    const gaps = [...drawn, until]
      .map((at, index) => ({
        from: drawn[index - 1] ?? up,
        long: at - (drawn[index - 1] ?? up),
      }))
      .filter(({ long }) => long > 1_000);
    silences += gaps.length;
    say(
      `round ${String(round + 1)} +${String(trips[round])} new up ${seconds(up, from)}; sockets ${sockets
        .map(({ at, socket }) => {
          const over = ended(socket);
          return `${String(socket)} from ${seconds(at, from)} to ${over < until ? seconds(over, from) : "the next return"}`;
        })
        .join(
          ", ",
        )}; terminal still for over 1 s: ${gaps.map((gap) => `${(gap.long / 1000).toFixed(1)} s from ${seconds(gap.from, from)}`).join(", ") || "never"}`,
    );
  }
  say(
    `IN ALL ${String(returned.length)} returns: ${String(late)} further sockets opened after the new connection was up, ${String(beside)} living beside it, ${String(silences)} times still`,
  );
});
