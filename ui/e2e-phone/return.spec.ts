// ADE-748, a probe, never merged: one paired browser with one visible window,
// then with two. It asserts nothing about the connections: it writes down each
// time a window dials, is connected and loses its connection.
import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  relay: string;
  projectName: string;
};

type Mark = { at: number; what: string };

const ALONE_MS = 75_000;
const TOGETHER_MS = 240_000;

const line = (page: Page) => page.locator(".core-status[data-core]");

const marksOf = (page: Page) =>
  page.evaluate(() => (globalThis as { adeMarks?: Mark[] }).adeMarks ?? []);

async function openProject(page: Page) {
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 40_000 });
  await expect(line(page)).toHaveCount(0);
}

test("two visible windows of one paired browser", async ({
  context,
  page: first,
  request,
  browserName,
}) => {
  test.setTimeout(480_000);
  const say = (text: string) => {
    console.log(`ADE-748 ${browserName} ${text}`);
  };
  await context.addInitScript(() => {
    const shared = globalThis as { adeMarks?: Mark[] };
    const marks = (shared.adeMarks ??= []);
    const mark = (what: string) => marks.push({ at: Date.now(), what });
    const Plain = globalThis.WebSocket;
    let count = 0;
    globalThis.WebSocket = class extends Plain {
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        const socket = (count += 1);
        mark(`socket ${String(socket)} opened`);
        this.addEventListener("close", () =>
          mark(`socket ${String(socket)} gone`),
        );
      }
    };
    let shown: string | null = null;
    new MutationObserver(() => {
      const now =
        document
          .querySelector(".core-status[data-core]")
          ?.getAttribute("data-core") ?? null;
      if (now !== shown) mark(now ? `line ${now}` : "line gone");
      shown = now;
    }).observe(document, { attributes: true, childList: true, subtree: true });
    document.addEventListener("visibilitychange", () =>
      mark(`visibility ${document.visibilityState}`),
    );
  });

  expect((await request.post("/_phone-e2e/link?round-trip=100")).ok()).toBe(
    true,
  );
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const url = new URL(((await offer.json()) as { link: string }).link);
  const fields = new URLSearchParams(url.hash.slice(1));
  fields.set("r", new URL(fixture.relay).origin);
  url.hash = fields.toString();
  try {
    await first.goto(url.href);
  } catch {
    throw new Error("The test browser could not open the pairing offer");
  }
  await openProject(first);

  const alone = Date.now();
  await first.waitForTimeout(ALONE_MS);

  const second = await context.newPage();
  const together = Date.now();
  await second.goto(fixture.origin);
  await openProject(second);
  await second.waitForTimeout(TOGETHER_MS);
  const end = Date.now();

  const pages: [string, Page][] = [
    ["first", first],
    ["second", second],
  ];
  const all: (Mark & { window: string })[] = [];
  for (const [window, page] of pages) {
    say(
      `${window}: visibility at the end ${await page.evaluate(() => document.visibilityState)}`,
    );
    for (const mark of await marksOf(page)) all.push({ ...mark, window });
  }
  all.sort((a, b) => a.at - b.at);
  for (const { at, window, what } of all)
    if (at >= alone)
      say(
        `${((at - together) / 1000).toFixed(1).padStart(7)} s  ${window.padEnd(6)}  ${what}`,
      );
  const count = (window: string, what: string, from: number, to: number) =>
    all.filter(
      (mark) =>
        mark.window === window &&
        mark.what.startsWith(what) &&
        mark.at >= from &&
        mark.at < to,
    ).length;
  say(
    `alone for ${String((together - alone) / 1000)} s: connected ${String(count("first", "connected", alone, together))} times more, lost ${String(count("first", "lost", alone, together))}`,
  );
  for (const [window] of pages)
    say(
      `together for ${String((end - together) / 1000)} s, ${window}: connected ${String(count(window, "connected", together, end))}, lost ${String(count(window, "lost", together, end))}`,
    );
});
