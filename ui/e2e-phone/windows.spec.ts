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

test("two windows in view keep one connection, and a text half written stays", async ({
  browserName,
  context,
  page: first,
  request,
}) => {
  test.skip(browserName !== "chromium", BEHAVIOUR);
  await pair(first, request);
  await first.getByRole("tab", { name: "Tasks", exact: true }).click();
  await first.getByRole("button", { name: "New task", exact: true }).click();
  const title = first.getByRole("textbox", { name: "Title", exact: true });
  const message = first.getByRole("textbox", {
    name: "Description",
    exact: true,
  });
  await title.fill("Written in the first window");
  await message.fill("A message that is not");

  const second = await another(context);
  await waits(first);
  const firstDials = countDials(first);
  const before = second.dials.count;
  // Longer than the 35 s after which the older window used to dial again.
  await first.waitForTimeout(40_000);
  expect(firstDials.count, "the waiting window does not dial").toBe(0);
  expect(second.dials.count, "the other one keeps its connection").toBe(before);
  await waits(first);
  await works(second.page);
  // What the core says now reaches the window that has the connection.
  await second.page.getByRole("tab", { name: "Terminals" }).click();
  const notice = await request.post("/_phone-e2e/notification");
  expect(notice.ok()).toBe(true);
  await expect(
    second.page
      .locator(".project-terminals")
      .getByRole("tablist", { name: "Active terminal" })
      .getByRole("tab"),
  ).toHaveCount(1);

  await expect(message).toHaveValue("A message that is not");
  await first.getByRole("button", { name: "Continue here" }).click();
  await works(first);
  await waits(second.page);
  await expect(message).toHaveValue("A message that is not");
  await message.pressSequentially(" sent yet");
  await first.getByRole("button", { name: "Save", exact: true }).click();
  await expect(
    first.getByText("Written in the first window", { exact: true }).first(),
  ).toBeVisible();
  expect(firstDials.count, "one connection of the window taken back").toBe(1);
  expect(second.dials.count, "it lets go without dialling").toBe(before);
});

test("a key pressed in the terminal of the waiting window is not swallowed in silence", async ({
  browserName,
  context,
  page: first,
  request,
}) => {
  test.skip(browserName !== "chromium", BEHAVIOUR);
  await pair(first, request);
  await first.getByRole("tab", { name: "Terminals" }).click();
  const terminals = first.locator(".project-terminals");
  await terminals.getByRole("button", { name: "New terminal" }).click();
  const screen = terminals.locator(".terminal-screen");
  await expect(screen).toHaveAttribute("data-attachment", "attached");
  const keys = terminals.locator("textarea.xterm-helper-textarea");
  const refusal = terminals.getByRole("alert");

  await expect(
    terminals.getByRole("button", { name: "New terminal" }),
  ).toBeEnabled();
  await another(context);
  await waits(first);
  // Longer than a page keeps its terminal after any other lost connection.
  await first.waitForTimeout(5_000);
  await keys.focus();
  await expect(refusal).toHaveCount(0);
  await first.keyboard.press("x");
  await expect(refusal).toHaveText("The terminal rejected input or a resize.");

  // The person has turned to this window, with the focus in its terminal.
  await first.evaluate(() => window.dispatchEvent(new Event("focus")));
  await works(first);
  await expect(screen).toHaveAttribute("data-attachment", "attached", {
    timeout: 20_000,
  });
  await expect(refusal, "it is still said in the new view").toHaveText(
    "The terminal rejected input or a resize.",
  );
  await expect(keys).toBeFocused();
  await first.keyboard.press("y");
  await expect(refusal).toHaveCount(0);
});

test("the waiting window has the connection again when the other is closed, hidden or crashes", async ({
  browserName,
  context,
  page: first,
  request,
}) => {
  test.skip(browserName !== "chromium", BEHAVIOUR);
  await pair(first, request);
  const dials = countDials(first);
  const ends: [string, (page: Page) => Promise<unknown>][] = [
    ["closed", (page) => page.close()],
    [
      "hidden",
      (page) =>
        page.evaluate(() => {
          Object.defineProperty(document, "visibilityState", {
            configurable: true,
            value: "hidden",
          });
          document.dispatchEvent(new Event("visibilitychange"));
        }),
    ],
    [
      "crashed",
      async (page) => {
        const crash = page.waitForEvent("crash");
        // The page never answers: its process is gone.
        page.goto("chrome://crash").catch(() => undefined);
        await crash;
      },
    ],
  ];
  for (const [index, [how, end]] of ends.entries())
    await test.step(how, async () => {
      const { page: second } = await another(context);
      await waits(first);
      // The core has closed the replaced connection by then (ADE-747).
      await first.waitForTimeout(4_000);
      const at = Date.now();
      await end(second);
      await expect(line(first), how).toHaveCount(0, { timeout: 30_000 });
      console.log(
        `the waiting window works ${String(Date.now() - at)} ms after the other was ${how}`,
      );
      expect(dials.count, how).toBe(index + 1);
    });
});

test("a press that spans the takeover starts nothing, and the next one does", async ({
  browserName,
  context,
  page: first,
  request,
}) => {
  test.skip(browserName !== "chromium", BEHAVIOUR);
  await pair(first, request);
  await first.getByRole("tab", { name: "Tasks", exact: true }).click();
  await first.getByRole("button", { name: "New task", exact: true }).click();
  const title = first.getByRole("textbox", { name: "Title", exact: true });
  await title.fill("Saved by the second press");
  await another(context);
  await waits(first);

  // The board's button is not grey: only the rule of the press holds it.
  const save = first.getByRole("button", { name: "Save", exact: true });
  await save.hover();
  await first.mouse.down();
  await first.evaluate(() => window.dispatchEvent(new Event("focus")));
  await works(first);
  // The line is gone and the page has moved: the mouse is on the button again.
  await save.hover();
  await first.mouse.up();
  await first.waitForTimeout(1_000);
  await expect(line(first)).toHaveCount(0);
  await expect(title).toHaveValue("Saved by the second press");
  await expect(save).toBeVisible();

  await save.click();
  await expect(title).toHaveCount(0);
  await expect(
    first.getByText("Saved by the second press", { exact: true }),
  ).toHaveCount(1);
});

test("what acts is grey while the window waits, and the pages still open", async ({
  browserName,
  context,
  page: first,
  request,
}) => {
  test.skip(browserName !== "chromium", BEHAVIOUR);
  await pair(first, request);
  const start = first.getByRole("button", {
    name: "Start the agent",
    exact: true,
  });
  await expect(start).toBeEnabled({ timeout: 20_000 });
  await another(context);
  await waits(first);
  await expect(start).toBeDisabled();
  await first.getByRole("tab", { name: "Terminals" }).click();
  const terminal = first
    .locator(".project-terminals")
    .getByRole("button", { name: "New terminal" });
  await expect(terminal).toBeDisabled();
  await first.getByRole("button", { name: "Continue here" }).click();
  await works(first);
  await expect(terminal).toBeEnabled();
  await first.getByRole("tab", { name: "Overview", exact: true }).click();
  await expect(start).toBeEnabled();
});

// The unit cases answer in the order the specification gives; here the browser does.
test("quick turns between two windows leave the connection in the last one", async ({
  browserName,
  context,
  page: first,
  request,
}) => {
  test.skip(browserName !== "chromium", BEHAVIOUR);
  await pair(first, request);
  const { page: second } = await another(context);
  await waits(first);
  const pages = [first, second];
  // Playwright gives every page the focus; a person's screen gives it to one.
  const turnTo = (page: Page) =>
    Promise.all(
      pages.map((one) =>
        one.evaluate((focused) => {
          document.hasFocus = () => focused;
          if (focused) window.dispatchEvent(new Event("focus"));
        }, one === page),
      ),
    );
  for (const page of [first, second, first, second]) await turnTo(page);
  await waits(first);
  await works(second);
  const dials = pages.map(countDials);
  for (const page of [first, second, first]) await turnTo(page);
  await waits(second);
  await works(first);
  // A window that is not at rest would dial within the second.
  await first.waitForTimeout(3_000);
  const settled = dials.map(({ count }) => count);
  await first.waitForTimeout(3_000);
  expect(dials.map(({ count }) => count)).toEqual(settled);
  await waits(second);
  await works(first);
});

// The PM reads these frames: the line has to fit in both languages, and the
// header is another one on a phone.
test("the line of the waiting window, on a phone and on a wide screen", async ({
  browserName,
  context,
  page: first,
  request,
}, info) => {
  test.skip(browserName !== "webkit", "how it looks runs in WebKit alone");
  await pair(first, request);
  const { page: second } = await another(context);
  for (const [locale, words, button] of [
    [
      "ru",
      "adehq открыт в другом окне. Здесь данные не обновляются.",
      "Продолжить здесь",
    ],
    [
      "en",
      "adehq is open in another window. This one is not being updated.",
      "Continue here",
    ],
  ] as const) {
    await first.evaluate(
      (chosen) => localStorage.setItem("ade.ui.language.v1", chosen),
      locale,
    );
    // Each reload takes the connection, so the other window's comes last.
    await first.reload();
    await expect(first.locator("[data-ui-ready]")).toBeVisible();
    await works(first);
    await expect(first.locator("html")).toHaveAttribute(
      "lang",
      new RegExp(`^${locale}`),
    );
    await second.reload();
    await waits(first);
    await expect(line(first).getByRole("status")).toHaveText(words);
    const take = line(first).getByRole("button", { name: button });
    for (const [width, height] of [
      [390, 844],
      [1440, 900],
    ] as const) {
      await first.setViewportSize({ width, height });
      await expect(take).toBeInViewport({ ratio: 1 });
      expect(
        await first.evaluate(
          () => document.documentElement.scrollWidth <= window.innerWidth,
        ),
        `${locale} at ${String(width)}`,
      ).toBe(true);
      await first.evaluate(() => document.fonts.ready.then(() => undefined));
      await first.screenshot({
        path: info.outputPath(`waiting-${locale}-${String(width)}.png`),
        animations: "disabled",
      });
    }
  }
});
