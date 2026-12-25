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

// ADE-676, a probe, never merged: what each return after a silent cut takes. When
// the new connection is up, when the line shows and goes, when the page closes the
// old socket, when the browser lets go of it, and whether the new connection is
// silenced meanwhile. A terminal prints four times a second, so silence shows.
test("the rounds of a return after a silent cut", async ({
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

  const trips = [100, 300, 300, 700, 700, 700, 700];
  const returned: number[] = [];
  for (const trip of trips) {
    await link(request, `round-trip=${String(trip)}`);
    await hide(page);
    await link(request, "cut=silent");
    returned.push(await page.evaluate(() => performance.now()));
    await show(page);
    await page.waitForTimeout(14_000);
  }
  await page.waitForTimeout(16_000);
  const marks = await page.evaluate(
    () => (globalThis as { adeMarks?: Mark[] }).adeMarks ?? [],
  );
  const end = await page.evaluate(() => performance.now());
  const say = (text: string) => {
    console.log(`ADE-676 ${browserName} ${text}`);
  };
  const seconds = (at: number | undefined, from: number) =>
    at === undefined ? "never" : `${((at - from) / 1000).toFixed(1)}`;
  const of = (socket: number, what: string) =>
    marks.find((mark) => mark.socket === socket && mark.what === what)?.at;
  const opened = marks.filter(({ what }) => what === "opened");
  let silences = 0;
  for (const [round, from] of returned.entries()) {
    const until = returned[round + 1] ?? end;
    const inside = marks.filter(({ at }) => at >= from && at < until);
    const first = (what: string) =>
      inside.find((mark) => mark.what === what)?.at;
    const [dial, ...more] = opened.filter(({ at }) => at >= from && at < until);
    const old = opened.filter(({ at }) => at < from).at(-1)?.socket ?? 0;
    const up = first("answered hello");
    say(
      `round ${String(round + 1)} +${String(trips[round])} from the return: dial ${seconds(dial?.at, from)}, new up ${seconds(up, from)}, line ${seconds(first("line"), from)}, line gone ${seconds(first("line gone"), from)}, old ${String(old)} close() ${seconds(of(old, "close()"), from)}, let go ${seconds(of(old, "gone"), from)}`,
    );
    for (const { at, socket } of more)
      say(
        `round ${String(round + 1)} ANOTHER SOCKET ${String(socket)}: opened ${seconds(at, from)}, first message ${seconds(of(socket ?? 0, "message"), from)}, close() ${seconds(of(socket ?? 0, "close()"), from)}`,
      );
    if (dial?.socket === undefined || up === undefined) continue;
    const heard = marks
      .filter(
        ({ at, socket, what }) =>
          what === "message" &&
          socket === dial.socket &&
          at >= up &&
          at < until,
      )
      .map(({ at }) => at);
    const gaps = [...heard, until]
      .map((at, index) => ({
        from: heard[index - 1] ?? up,
        long: at - (heard[index - 1] ?? up),
      }))
      .filter(({ long }) => long > 1_000);
    silences += gaps.length;
    say(
      `round ${String(round + 1)} new socket ${String(dial.socket)}: ${String(heard.length)} messages, silent for over 1 s: ${gaps.map((gap) => `${(gap.long / 1000).toFixed(1)} s from ${seconds(gap.from, from)}`).join("; ") || "never"}`,
    );
  }
  say(`silences in all: ${String(silences)}`);
});
