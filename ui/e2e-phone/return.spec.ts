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

type Mark = { at: number; socket: number; what: "opened" | "close()" | "gone" };

// ADE-676, a probe, never merged: whether the page closes the socket of a
// connection that was cut without a sign, when, and how long the browser then
// keeps it.
test("who keeps the socket after a silent cut", async ({
  page,
  request,
  browserName,
}) => {
  test.setTimeout(240_000);
  await page.addInitScript(() => {
    const marks: Mark[] = [];
    Reflect.set(globalThis, "adeSockets", marks);
    const numbers = new WeakMap<WebSocket, number>();
    let count = 0;
    const Plain = globalThis.WebSocket;
    const close = Plain.prototype.close;
    Plain.prototype.close = function (code?: number, reason?: string) {
      const socket = numbers.get(this) ?? -1;
      marks.push({ at: performance.now(), socket, what: "close()" });
      if (code === undefined) close.call(this);
      else close.call(this, code, reason);
    };
    globalThis.WebSocket = class extends Plain {
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        count += 1;
        const socket = count;
        numbers.set(this, socket);
        marks.push({ at: performance.now(), socket, what: "opened" });
        this.addEventListener("close", () => {
          marks.push({ at: performance.now(), socket, what: "gone" });
        });
      }
    };
  });
  const open = await phone(page, request, 100);
  const returned: number[] = [];
  // The way of the connection that is cut, and of the one dialled beside it.
  for (const [time, trip] of [100, 700, 700, 700].entries()) {
    await link(request, `round-trip=${String(trip)}`);
    await hide(page);
    await link(request, "cut=silent");
    returned.push(await page.evaluate(() => performance.now()));
    await show(page);
    await page.waitForTimeout(14_000);
    console.log(
      `ADE-676 ${browserName} 14 s after return ${String(time + 1)}: Playwright counts ${String(open.length)} open`,
    );
  }
  await page.waitForTimeout(60_000);
  const marks = await page.evaluate(
    () => Reflect.get(globalThis, "adeSockets") as Mark[],
  );
  console.log(
    `ADE-676 ${browserName} returns at ${returned.map((at) => (at / 1000).toFixed(1)).join(", ")} s; at the end Playwright counts ${String(open.length)} open`,
  );
  const sockets = [...new Set(marks.map(({ socket }) => socket))];
  const at = (socket: number, what: Mark["what"]) => {
    const mark = marks.find(
      (one) => one.socket === socket && one.what === what,
    );
    return mark ? `${(mark.at / 1000).toFixed(1)} s` : "never";
  };
  for (const socket of sockets)
    console.log(
      `ADE-676 ${browserName} socket ${String(socket)}: opened ${at(socket, "opened")}, close() ${at(socket, "close()")}, gone ${at(socket, "gone")}`,
    );
  const kept = sockets.filter((socket) => at(socket, "close()") === "never");
  expect(kept, "sockets the page never closed").toHaveLength(1);
});
