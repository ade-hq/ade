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

/** Presses the tab with the mouse, moves the tabs down, releases, and says how many clicks it got. */
async function pressMoved(page: Page, name: string) {
  const tab = page.getByRole("tab", { name, exact: true });
  await tab.scrollIntoViewIfNeeded();
  const clicks = await tab.evaluateHandle((element) => {
    const counted = { clicks: 0 };
    element.addEventListener("click", () => (counted.clicks += 1));
    return counted;
  });
  const box = await tab.boundingBox();
  if (!box) throw new Error("Nothing to press");
  const at = { x: box.x + box.width / 2, y: box.y + box.height / 2 };
  await page.mouse.move(at.x, at.y);
  await page.mouse.down();
  const under = await tab.evaluate((element, { x, y }) => {
    const row = element.closest<HTMLElement>(".project-tabs-frame")!;
    row.style.marginBlockStart = "80px";
    return element.contains(document.elementFromPoint(x, y));
  }, at);
  expect(under, "the tab is under the pointer still").toBe(false);
  await page.mouse.up();
  await expect(tab).toHaveAttribute("aria-selected", "true");
  await tab.evaluate((element) => {
    const row = element.closest<HTMLElement>(".project-tabs-frame")!;
    row.style.marginBlockStart = "";
  });
  return clicks.evaluate((counted) => counted.clicks);
}

// ADE-765: this page starts the app from an entry of its own (ui/src/phone/app.tsx).
test("a press counts once when the page moves under it, also after the app is mounted again", async ({
  page,
  request,
}) => {
  await phone(page, request, 100);
  expect(await pressMoved(page, "Terminals")).toBe(1);

  // The address of the same computer, opened in this page: no reload.
  const workspace = page.locator(".workspace");
  await workspace.evaluate((element) => (element.dataset.first = ""));
  await page.evaluate(() => {
    Reflect.set(globalThis, "phoneSamePage", true);
    const saved = JSON.parse(localStorage.getItem("ade.remote.core.v1")!) as {
      endpoint: string;
      relay: string;
    };
    location.hash = new URLSearchParams({
      v: "1",
      n: saved.endpoint,
      r: saved.relay,
    }).toString();
  });
  await expect(page.locator(".workspace[data-first]")).toHaveCount(0);
  await expect(workspace).toBeVisible({ timeout: 40_000 });
  expect(
    await page.evaluate(() => Reflect.has(globalThis, "phoneSamePage")),
  ).toBe(true);
  expect(await pressMoved(page, "Worktree")).toBe(1);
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
    // A page that fell comes back by itself after 4 s: any moment of it counts.
    await page.evaluate(() => {
      Reflect.set(globalThis, "phoneFell", false);
      new MutationObserver(() => {
        if (document.querySelector(".load-error"))
          Reflect.set(globalThis, "phoneFell", true);
      }).observe(document.body, { childList: true, subtree: true });
    });
    // The page closes its connection and dials no other.
    await page.evaluate(() =>
      window.dispatchEvent(new PageTransitionEvent("pagehide")),
    );
    await page.getByRole("tab", { name, exact: true }).click();
    const panel = page.getByRole("tabpanel", { name, exact: true });
    const places =
      name === "Settings"
        ? [
            "When usage reaches the limit",
            "Accounts this project works on",
          ].map((title) =>
            panel.getByRole("region", { name: title, exact: true }),
          )
        : [panel];
    const offline = "No connection to adehq: wait until it is back.";
    for (const place of places) {
      await expect(place.getByText(offline, { exact: true })).toBeVisible();
    }
    // The values read last are let go after 4 s, and the place still says it.
    await page.waitForTimeout(5_000);
    const noticeAfterExpiry = panel.getByText(offline, { exact: true });
    if (name === "Settings") await expect(noticeAfterExpiry).toHaveCount(1);
    await expect(noticeAfterExpiry).toBeVisible();
    expect(
      await page.evaluate(
        () => Reflect.get(globalThis, "phoneFell") as boolean,
      ),
    ).toBe(false);
  });

test("ADE-1181 the phone keeps both project Settings drafts across a suspension", async ({
  page,
  request,
}) => {
  await phone(page, request, 0);
  const settings = page.getByRole("tab", { name: "Settings", exact: true });
  await settings.click();
  const panel = page.getByRole("tabpanel", { name: "Settings", exact: true });
  const policy = panel.locator("#project-limit-policy");
  const plan = panel.locator("#project-account-plan");
  const percent = policy.getByRole("textbox", {
    name: "Used (%)",
    exact: true,
  });
  const inherited = policy.getByRole("radio", {
    name: /^Use the common setting/,
  });
  const switchToAll = plan.getByRole("button", {
    name: "Switch to all subscriptions",
    exact: true,
  });
  const all = plan.getByRole("radio", { name: /^All connected subscriptions/ });
  const limitSave = policy.getByRole("button", { name: "Save", exact: true });
  const planSave = plan.getByRole("button", { name: "Save", exact: true });
  const draftNotice =
    "No connection to adehq. Your unsaved changes are still here. You can save them once it is back.";
  const offline = panel.getByText(draftNotice, { exact: true });
  const plainOffline = panel.getByText(
    "No connection to adehq: wait until it is back.",
    { exact: true },
  );

  // The return fixture registers this project with no default plan or subscriptions.
  await expect(inherited).toBeChecked();
  const storedPercent = await percent.inputValue();
  await policy
    .getByRole("radio", { name: "Set for this project", exact: true })
    .check();
  await percent.fill("73");
  await switchToAll.click();
  await expect(all).toBeChecked();
  await expect(limitSave).toBeEnabled();
  await expect(planSave).toBeEnabled();

  await page.evaluate(() =>
    window.dispatchEvent(new PageTransitionEvent("pagehide")),
  );
  for (const section of [policy, plan]) {
    await expect(section.getByText(draftNotice, { exact: true })).toBeVisible();
  }
  await expect(plainOffline).toHaveCount(0);
  // The same page stays mounted and its timers run while the phone session is suspended.
  await page.waitForTimeout(5_000);
  const expired = { timeout: 1_500 };
  await expect
    .soft(percent, "threshold draft after expiry")
    .toHaveValue("73", expired);
  await expect.soft(all, "plan draft after expiry").toBeChecked(expired);
  await expect.soft(limitSave, "offline threshold Save").toBeDisabled(expired);
  await expect.soft(planSave, "offline plan Save").toBeDisabled(expired);
  for (const section of [policy, plan]) {
    await expect(section.getByText(draftNotice, { exact: true })).toBeVisible();
  }
  await expect(plainOffline).toHaveCount(0);
  await expect(page.locator(".load-error")).toHaveCount(0);

  await page.evaluate(() =>
    window.dispatchEvent(
      new PageTransitionEvent("pageshow", { persisted: true }),
    ),
  );
  await expect(line(page)).toHaveCount(0, { timeout: 20_000 });
  await expect(offline).toHaveCount(0);
  await expect
    .soft(percent, "threshold draft after reconnect")
    .toHaveValue("73");
  await expect.soft(all, "plan draft after reconnect").toBeChecked();
  await expect.soft(limitSave, "threshold Save after fresh read").toBeEnabled();
  await expect.soft(planSave, "plan Save after fresh read").toBeEnabled();
  await expect(page.locator(".load-error")).toHaveCount(0);

  // A fresh read after the reconnect must still show the original saved settings.
  await page.reload();
  await expect(settings).toBeVisible({ timeout: 20_000 });
  if ((await settings.getAttribute("aria-selected")) !== "true")
    await settings.click();
  await expect(inherited).toBeChecked();
  await expect(percent).toHaveValue(storedPercent);
  await expect(switchToAll).toBeVisible();
});
