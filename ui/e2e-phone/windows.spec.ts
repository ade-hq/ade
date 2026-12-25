// ADE-748: two windows of one paired browser, on a real core and a real relay.
// They share the phone's key, and the relay delivers only to the newest socket of
// a key. Before the browser's lock decided, two windows in view ended each other's
// connection every 35 s. Playwright keeps the focus on every page at once, so the
// button and the pages' own events stand for the person who turns to a window.
import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type APIRequestContext,
  type BrowserContext,
  type Page,
} from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  projectName: string;
};

test.use({ viewport: { width: 1440, height: 900 } });
test.describe.configure({ timeout: 120_000 });

const BEHAVIOUR = "behaviour runs in Chromium alone";

/** The line above the page that says how the connection is. */
const line = (page: Page) => page.locator(".core-status[data-core]");

async function waits(page: Page) {
  await expect(line(page)).toHaveAttribute("data-core", "elsewhere", {
    timeout: 10_000,
  });
}

/** The page is connected: the line is gone, and a list that is read is there. */
async function works(page: Page) {
  await expect(line(page)).toHaveCount(0, { timeout: 30_000 });
}

async function openProject(page: Page) {
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 40_000 });
  await works(page);
}

/** Counts the connections of a page: each one has a socket to the relay. */
function countDials(page: Page) {
  const dials = { count: 0 };
  page.on("websocket", () => (dials.count += 1));
  return dials;
}

/** Pairs the browser in this window and opens the project. */
async function pair(page: Page, request: APIRequestContext) {
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const { link } = (await offer.json()) as { link: string };
  try {
    await page.goto(link);
  } catch {
    throw new Error("The test browser could not open the pairing offer");
  }
  await openProject(page);
}

/** One more window of the same browser. It takes the connection. */
async function another(context: BrowserContext) {
  const page = await context.newPage();
  const dials = countDials(page);
  await page.goto(fixture.origin);
  await openProject(page);
  return { page, dials };
}

// A probe, never merged: a press on a tab of the waiting window, which moves up
// when the line above it goes.
test.use({ hasTouch: true });
for (const [how, width, height] of [
  ["mouse", 1440, 900],
  ["mouse", 390, 844],
  ["finger", 390, 844],
] as const)
  for (const early of [false, true])
    test(`${how} at ${String(width)}, focus ${early ? "before" : "after"} the press began`, async ({
      browserName,
      context,
      page: first,
      request,
    }) => {
      test.skip(browserName !== "chromium", BEHAVIOUR);
      await first.setViewportSize({ width, height });
      await pair(first, request);
      const tab = first.getByRole("tab", { name: "Tasks", exact: true });
      const live = await tab.boundingBox();
      await another(context);
      await waits(first);
      await first.waitForTimeout(500);
      const waiting = await tab.boundingBox();
      if (!waiting || !live) throw new Error("no tab");
      const x = waiting.x + waiting.width / 2;
      const y = waiting.y + waiting.height / 2;
      await tab.evaluate((element) => {
        const seen: string[] = [];
        Object.assign(window, { seen });
        const from = performance.now();
        const at = () => `${String(Math.round(performance.now() - from))}ms`;
        for (const type of [
          "pointerdown",
          "pointerup",
          "pointercancel",
          "click",
        ])
          window.addEventListener(
            type,
            ({ target }) =>
              seen.push(
                `${at()} ${type} on ${target instanceof Element ? `${target.tagName} "${(target.textContent ?? "").slice(0, 25)}"` : "?"}`,
              ),
            true,
          );
        window.addEventListener("focus", () => seen.push(`${at()} focus`));
        let last: number | undefined;
        const look = () => {
          const top = Math.round(element.getBoundingClientRect().top);
          if (top !== last) seen.push(`${at()} tab top ${String(top)}`);
          last = top;
          requestAnimationFrame(look);
        };
        look();
      });
      const cdp = await context.newCDPSession(first);
      const down = () =>
        how === "mouse"
          ? first.mouse.down()
          : cdp.send("Input.dispatchTouchEvent", {
              type: "touchStart",
              touchPoints: [{ x, y }],
            });
      const up = () =>
        how === "mouse"
          ? first.mouse.up()
          : cdp.send("Input.dispatchTouchEvent", {
              type: "touchEnd",
              touchPoints: [],
            });
      if (how === "mouse") await first.mouse.move(x, y);
      const focus = () =>
        first.evaluate(() => window.dispatchEvent(new Event("focus")));
      if (early) await focus();
      await down();
      if (!early) await focus();
      await first.waitForTimeout(100);
      await up();
      await works(first);
      await first.waitForTimeout(500);
      const seen = await first.evaluate(
        () => (window as unknown as { seen: string[] }).seen,
      );
      console.log(
        `PRESS ${how} ${String(width)} early ${String(early)}: tab ${String(Math.round(waiting.height))} high, top live ${String(Math.round(live.y))}, waiting ${String(Math.round(waiting.y))}, selected ${String(await tab.getAttribute("aria-selected"))}\n${seen.map((row) => `PRESS    ${row}`).join("\n")}`,
      );
    });
