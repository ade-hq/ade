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
  type WebSocket,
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

/**
 * The sockets that the page has neither closed nor lost, by their number. The
 * other side of a cut link never answers a farewell, and a browser holds such a
 * socket on after the page has closed it: Chromium for 60 s, WebKit for 5 s.
 */
const held = (page: Page) =>
  page.evaluate(() => [
    ...(Reflect.get(globalThis, "phoneSockets") as Set<number>),
  ]);

function countSockets(page: Page) {
  return page.addInitScript(() => {
    const sockets = new Set<number>();
    Reflect.set(globalThis, "phoneSockets", sockets);
    const Plain = globalThis.WebSocket;
    let opened = 0;
    globalThis.WebSocket = class extends Plain {
      readonly #number = (opened += 1);
      constructor(url: string | URL, protocols?: string | string[]) {
        super(url, protocols);
        sockets.add(this.#number);
        this.addEventListener("close", () => sockets.delete(this.#number));
      }
      override close(code?: number, reason?: string) {
        sockets.delete(this.#number);
        if (code === undefined) super.close();
        else super.close(code, reason);
      }
    };
  });
}

/** Pairs a phone whose way to the relay is the link, and opens the project. */
async function phone(page: Page, request: APIRequestContext, trip: number) {
  /** The sockets to the relay that are open, in the order they were opened. */
  const open: WebSocket[] = [];
  page.on("websocket", (socket) => {
    open.push(socket);
    socket.on("close", () => open.splice(open.indexOf(socket), 1));
  });
  await countSockets(page);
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

test("a connection that lives is kept after a return and after a double one", async ({
  page,
  request,
}) => {
  const open = await phone(page, request, 100);
  const [kept] = open;
  await page.getByRole("tab", { name: "Terminals" }).click();
  const terminals = page.locator(".project-terminals");
  await terminals.getByRole("button", { name: "New terminal" }).click();
  const screen = terminals.locator(".terminal-screen");
  await expect(screen).toHaveAttribute("data-attachment", "attached");
  // It is made 100 columns wide and then fitted to the phone.
  await expect(screen).not.toHaveAttribute("data-cols", "100");
  const size = await screen.getAttribute("data-cols");
  // Whatever the page says of its connection from here on, however briefly.
  await page.evaluate(() => {
    const said: string[] = [];
    Reflect.set(globalThis, "phoneSaid", said);
    new MutationObserver(() => {
      const status = document.querySelector(".core-status[data-core]");
      if (status) said.push(status.getAttribute("data-core") ?? "");
      for (const view of document.querySelectorAll(".terminal-screen"))
        if (view.getAttribute("data-attachment") === "detached")
          said.push("terminal detached");
    }).observe(document.body, {
      attributes: true,
      childList: true,
      subtree: true,
    });
  });

  for (const returns of [1, 2]) {
    for (let time = 0; time < returns; time += 1) {
      await hide(page);
      await show(page);
    }
    // Longer than the dial would need, and than the line waits.
    await page.waitForTimeout(3_000);
    expect(open, `after ${String(returns)} returns`).toEqual([kept]);
  }

  expect(await screen.getAttribute("data-cols")).toBe(size);
  // The relay delivers to the newest socket of the phone's key: this change
  // reaches the page only if that is the kept one again.
  const notice = await request.post("/_phone-e2e/notification");
  expect(notice.ok()).toBe(true);
  await expect(
    terminals
      .getByRole("tablist", { name: "Active terminal" })
      .getByRole("tab"),
  ).toHaveCount(2);
  expect(open).toEqual([kept]);
  expect(
    await page.evaluate(() => Reflect.get(globalThis, "phoneSaid") as string[]),
  ).toEqual([]);
});

test("a connection cut without a sign is replaced; until then a press is not lost sight of and its text stays", async ({
  page,
  request,
}, info) => {
  // The dial takes about five trips, so the 2 s of the line pass before it is up.
  await phone(page, request, 700);
  const [old] = await held(page);
  await page.getByRole("tab", { name: "Worktree", exact: true }).click();
  const panel = page.getByRole("tabpanel", { name: "Worktree", exact: true });
  await panel
    .getByRole("button", { name: "New worktree", exact: true })
    .click({ timeout: 20_000 });
  const form = panel.locator("form.wt-create");
  const task = form.getByLabel("Task folder", { exact: true });
  const create = form.getByRole("button", { name: "Create", exact: true });

  await test.step("a press on the dead link", async () => {
    await task.fill("typed-before-the-cut");
    await hide(page);
    await link(request, "cut=silent");
    await show(page);
    await create.click();
    await expect(line(page)).toHaveAttribute("data-core", "connecting", {
      timeout: 10_000,
    });
    await page.screenshot({ path: info.outputPath("return-connecting.png") });
    await expect(form).toContainText("It is not known whether adehq did this", {
      timeout: 20_000,
    });
    await expect(line(page)).toHaveCount(0, { timeout: 20_000 });
    await expect(task).toHaveValue("typed-before-the-cut");
    await page.screenshot({ path: info.outputPath("return-unknown.png") });
  });
  // The old connection says farewell first, which nobody answers, and then its
  // socket is closed.
  await expect
    .poll(async () => (await held(page)).length, { timeout: 20_000 })
    .toBe(1);
  expect(await held(page)).not.toContain(old);

  await test.step("a press while the line shows", async () => {
    await task.fill("typed-under-the-line");
    await hide(page);
    await link(request, "cut=silent");
    await show(page);
    await expect(line(page)).toHaveAttribute("data-core", "connecting", {
      timeout: 10_000,
    });
    await create.click();
    await expect(form).toContainText("No connection to the adehq core");
    await expect(line(page)).toHaveCount(0, { timeout: 20_000 });
    await expect(form).not.toContainText("No connection to the adehq core");
    await expect(task).toHaveValue("typed-under-the-line");
  });

  // Neither press was sent again by the page.
  await expect(
    panel.locator('li.core-worktree[data-task^="typed-"]'),
  ).toHaveCount(0);
  await create.click();
  await expect(
    panel.locator('li.core-worktree[data-task="typed-under-the-line"]'),
  ).toHaveCount(1, { timeout: 20_000 });
  await expect(
    panel.locator('li.core-worktree[data-task^="typed-"]'),
  ).toHaveCount(1);
});

test("a socket closed while the page was hidden leaves one working connection", async ({
  page,
  request,
}) => {
  const open = await phone(page, request, 100);
  const [old] = open;
  await page.getByRole("tab", { name: "Terminals" }).click();
  const terminals = page.locator(".project-terminals");
  await hide(page);
  await link(request, "cut=closed");
  await show(page);
  await expect
    .poll(() => open.length === 1 && open[0] !== old, { timeout: 20_000 })
    .toBe(true);
  await expect(line(page)).toHaveCount(0, { timeout: 20_000 });
  // A request and its events go through.
  await terminals.getByRole("button", { name: "New terminal" }).click();
  await expect(terminals.locator(".terminal-screen")).toHaveAttribute(
    "data-attachment",
    "attached",
    { timeout: 20_000 },
  );
  await expect.poll(() => open.length, { timeout: 20_000 }).toBe(1);
});

// ADE-771: what a page asks without a connection is refused in its own place. It
// was thrown, and the whole project gave way to "Could not load projects.".
for (const name of ["Terminals", "Settings"])
  test(`${name}, opened for the first time without a connection, says so and leaves the project`, async ({
    browserName,
    page,
    request,
  }) => {
    test.skip(browserName !== "chromium", "behaviour runs in Chromium alone");
    await phone(page, request, 0);
    // It makes a terminal, so that the tab has one to attach.
    const notice = await request.post("/_phone-e2e/notification");
    expect(notice.ok()).toBe(true);
    // The page closes its connection and dials no other.
    await page.evaluate(() =>
      window.dispatchEvent(new PageTransitionEvent("pagehide")),
    );
    await page.getByRole("tab", { name, exact: true }).click();
    const said = page
      .getByRole("tabpanel", { name, exact: true })
      .getByText("No connection to adehq: wait until it is back.", {
        exact: true,
      });
    await expect(said).toBeVisible();
    // The values read last are let go after 4 s, and the place still says it.
    await page.waitForTimeout(5_000);
    await expect(said).toBeVisible();
    await expect(page.locator(".load-error")).toHaveCount(0);
  });

test.describe("sections", () => {
  test.use({ viewport: { width: 1440, height: 900 } });
  test.describe.configure({ timeout: 240_000 });
  test("what every section shows without a connection", async ({
    browserName,
    page,
    request,
  }, info) => {
    test.skip(browserName !== "chromium", "behaviour runs in Chromium alone");
    await phone(page, request, 0);
    const problems: string[] = [];
    page.on("pageerror", (error) => problems.push(error.message));
    const nav = page.getByRole("navigation").first();
    console.log(`SEC nav: ${JSON.stringify(await nav.innerText())}`);
    for (const name of [
      "Overview",
      "Agents",
      "Limits",
      "Resources",
      "Local models",
      "Settings",
    ]) {
      await page.reload();
      await page.waitForTimeout(2_500);
      // A reload stays in the section it was in: go back to the projects first.
      await nav
        .getByText("Projects", { exact: true })
        .first()
        .click({ timeout: 3_000 })
        .catch(() => undefined);
      await page.reload();
      await page.waitForTimeout(3_000);
      problems.length = 0;
      await page.evaluate(() =>
        window.dispatchEvent(new PageTransitionEvent("pagehide")),
      );
      const clicked = await nav
        .getByText(name, { exact: true })
        .first()
        .click({ timeout: 3_000 })
        .then(
          () => "opened",
          () => "NOT CLICKED",
        );
      for (const after of [1_500, 5_000]) {
        await page.waitForTimeout(after);
        const broken = await page.locator(".load-error").count();
        const text = await page.locator("main").first().innerText();
        console.log(
          `SEC ${name} ${clicked} +${String(after)} ${broken ? "BROKEN" : "stands"} errors ${JSON.stringify(problems)} text ${JSON.stringify(text.slice(0, 900))}`,
        );
        await page.screenshot({
          path: info.outputPath(
            `${name.replace(" ", "-")}-${String(after)}.png`,
          ),
        });
      }
    }
  });
});
