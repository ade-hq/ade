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

// A probe, never merged: the first press into the waiting window.
for (const [width, height] of [
  [1440, 900],
  [390, 844],
] as const)
  for (const order of ["focus after the press began", "focus just before"])
    test(`first press at ${String(width)}, ${order}`, async ({
      browserName,
      context,
      page: first,
      request,
    }) => {
      test.skip(browserName !== "chromium", BEHAVIOUR);
      await first.setViewportSize({ width, height });
      await pair(first, request);
      const button = first.locator(".single-agent-open");
      await expect(button).toBeVisible({ timeout: 20_000 });
      const live = await button.boundingBox();
      await another(context);
      await waits(first);
      await first.waitForTimeout(500);
      const waiting = await button.boundingBox();
      if (!waiting || !live) throw new Error("no button");
      const x = waiting.x + waiting.width / 2;
      const y = waiting.y + waiting.height / 2;
      await first.evaluate(() => {
        const seen: string[] = [];
        Object.assign(window, { seen });
        const from = performance.now();
        const name = (target: EventTarget | null) =>
          target instanceof Element
            ? `${target.tagName}.${target.className} ${(target.textContent ?? "").slice(0, 30)}`
            : "?";
        for (const type of ["pointerdown", "pointerup", "click", "focus"])
          window.addEventListener(
            type,
            (event) => {
              if (type === "focus" && event.target !== window) return;
              seen.push(
                `${String(Math.round(performance.now() - from))}ms ${type} ${name(event.target)}`,
              );
            },
            true,
          );
        const box = document.querySelector(".single-agent-open");
        let last: number | undefined;
        const look = () => {
          const top = Math.round(box?.getBoundingClientRect().top ?? -1);
          if (top !== last)
            seen.push(
              `${String(Math.round(performance.now() - from))}ms button top ${String(top)} line ${document.querySelector(".core-status")?.getAttribute("data-core") ?? "none"}`,
            );
          last = top;
          requestAnimationFrame(look);
        };
        look();
      });
      await first.mouse.move(x, y);
      const focus = () =>
        first.evaluate(() => window.dispatchEvent(new Event("focus")));
      if (order === "focus just before") await focus();
      await first.mouse.down();
      if (order !== "focus just before") await focus();
      await first.waitForTimeout(100);
      await first.mouse.up();
      await works(first);
      await first.waitForTimeout(500);
      const seen = await first.evaluate(
        () => (window as unknown as { seen: string[] }).seen,
      );
      console.log(
        `PRESS ${String(width)} ${order}: live top ${String(Math.round(live.y))}, waiting top ${String(Math.round(waiting.y))}, open ${String(await button.getAttribute("aria-expanded"))}\n${seen.map((row) => `PRESS    ${row}`).join("\n")}`,
      );
    });
