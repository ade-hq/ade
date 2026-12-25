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
  type Page,
} from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  projectName: string;
};

test.use({ viewport: { width: 1440, height: 900 } });
test.describe.configure({ timeout: 120_000 });

const BEHAVIOUR = "behaviour runs in Chromium alone";

/** The line above the page that says how the connection is. */
const line = (page: Page) => page.locator(".core-status[data-core]");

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

// A probe, never merged: what a window without its connection opens for the first time.
const TABS = ["Tasks", "Terminals", "Code", "Worktree", "CI", "Settings"];
const SECTIONS = [
  "Agents",
  "Overview",
  "Limits",
  "Resources",
  "Local models",
  "Settings",
];

for (const how of ["waiting", "page closed"] as const)
  for (const [kind, names] of [
    ["tab", TABS],
    ["section", SECTIONS],
  ] as const)
    test(`${how}: every ${kind}`, async ({
      browserName,
      page: first,
      request,
    }) => {
      test.skip(browserName !== "chromium", BEHAVIOUR);
      await pair(first, request);
      await request.post("/_phone-e2e/notification");
      const said: string[] = [];
      first.on("console", (message) => {
        if (/BOUNDARY/.test(message.text())) said.push(message.text());
      });
      first.on("pageerror", (error) =>
        said.push(`PAGEERROR ${error.message} ${error.stack ?? ""}`),
      );
      for (const name of names) {
        await first.reload();
        await openProject(first);
        await first.waitForTimeout(700);
        if (how === "waiting")
          await first.evaluate(async () => {
            // Another window's turn, without a second page to load each time.
            void navigator.locks.request(
              "ade.remote.connection.v1",
              { steal: true },
              () => new Promise(() => undefined),
            );
            await new Promise((done) => setTimeout(done, 300));
          });
        else
          await first.evaluate(() =>
            window.dispatchEvent(new PageTransitionEvent("pagehide")),
          );
        said.length = 0;
        const target =
          kind === "tab"
            ? first
                .getByRole("tablist")
                .first()
                .getByRole("tab", { name, exact: true })
            : first.getByRole("navigation").getByText(name, { exact: true });
        const clicked = await target
          .first()
          .click({ timeout: 3_000 })
          .then(
            () => "opened",
            (error: Error) =>
              `NOT CLICKED ${error.message.split("\n")[0] ?? ""}`,
          );
        await first.waitForTimeout(1_500);
        const broken = await first.locator(".load-error").count();
        const text = said.join("\n").split("\n").slice(0, 14);
        console.log(
          `TABS ${how} ${kind} ${name}: ${clicked}, ${broken ? "BROKEN" : "fine"}, line ${String(
            await line(first)
              .getAttribute("data-core", { timeout: 200 })
              .catch(() => "none"),
          )}\n${text.map((row) => `TABS      ${row}`).join("\n")}`,
        );
      }
    });
