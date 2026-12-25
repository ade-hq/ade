// ADE-72: one size owner per terminal when a phone and a desktop show it
// together, against a real core (ui/e2e-phone/core.mjs). Two browsers are
// paired to the core: one at 1440 px, which stands for the desktop window and
// runs the same interface, and one at 390 px, the phone. They attach to the
// same terminal. The core's trace of resizes is the list of `stream.resized`
// marks a view attachment of the harness receives (core.mjs, watchSizes).
//
// Three tests, each with its own terminal, so each can fail alone:
// 1. The device in use sets the PTY's size: the phone attaches without taking
//    it, types and takes it, the desktop types and takes it back, and a tap on
//    the phone's terminal, which still has focus, takes it again.
// 2. Attaching again in a focused page never takes the size.
// 3. The phone types and leaves the page: within 5 s the desktop's size is
//    back, because the phone closes its connection on pagehide.
//
// ADE-747: the phone comes back on a new connection while the core still holds
// the old one. It keeps the size beside a desktop that nobody touches, and when
// it leaves again the desktop's size is back within 5 s as well.
import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type APIRequestContext,
  type Browser,
  type BrowserContext,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  /** The link in front of the relay, which a test cuts. */
  relay: string;
  projectName: string;
};

test.describe.configure({ timeout: 300_000 });

type Seat = {
  context: BrowserContext;
  page: Page;
  terminals: Locator;
  screen: Locator;
};

/** Pairs a new browser of this width and opens the project's terminals. */
async function pair(
  browser: Browser,
  request: APIRequestContext,
  width: number,
  height: number,
  overLink = false,
): Promise<Seat> {
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const { link } = (await offer.json()) as { link: string };
  const context = await browser.newContext({
    viewport: { width, height },
    locale: "en-US",
    colorScheme: "dark",
  });
  const page = await context.newPage();
  if (overLink) {
    const offered = new URL(link);
    const fields = new URLSearchParams(offered.hash.slice(1));
    fields.set("r", new URL(fixture.relay).origin);
    offered.hash = fields.toString();
    await page.goto(offered.href);
  } else await page.goto(link);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 20_000 });
  // ADE-73: the project's terminals are on «Терминалы», not «Worktree».
  await page.getByRole("tab", { name: "Terminals" }).click();
  const terminals = page.locator(".project-terminals");
  return {
    context,
    page,
    terminals,
    screen: terminals.locator(".terminal-screen"),
  };
}

/** Waits until the terminal on this seat is attached. */
async function attached(seat: Seat) {
  const attach = seat.terminals.getByRole("button", {
    name: "Attach",
    exact: true,
  });
  const detach = seat.terminals.getByRole("button", {
    name: "Detach",
    exact: true,
  });
  // A terminal attaches by itself once it is shown. Press Attach only when it
  // has not, never while it is attaching.
  const attachedByItself = await detach
    .waitFor({ timeout: 8_000 })
    .then(() => true)
    .catch(() => false);
  if (!attachedByItself) await attach.click({ timeout: 10_000 });
  await expect(detach).toBeVisible({ timeout: 20_000 });
  await expect(seat.screen).toHaveAttribute("data-attachment", "attached");
}

async function type(seat: Seat, text: string) {
  await seat.terminals.locator("textarea.xterm-helper-textarea").focus();
  await seat.page.keyboard.type(text);
  await seat.page.keyboard.press("Enter");
}

const grid = async (seat: Seat) => ({
  cols: Number(await seat.screen.getAttribute("data-cols")),
  rows: Number(await seat.screen.getAttribute("data-rows")),
});

type Grid = { cols: number; rows: number };

/** The sizes the core gave the PTY, in order. */
async function marks(request: APIRequestContext): Promise<Grid[]> {
  const response = await request.post("/_phone-e2e/size/marks");
  expect(response.ok()).toBe(true);
  return (await response.json()) as Grid[];
}

/** Waits until the core has given the PTY no new size for 1.5 s. */
async function settled(request: APIRequestContext) {
  for (let turn = 0; turn < 20; turn++) {
    const before = (await marks(request)).length;
    await new Promise((done) => setTimeout(done, 1_500));
    if ((await marks(request)).length === before) return;
  }
  throw new Error("The core kept resizing the PTY");
}

/** No resize reaches the PTY during 5 s: the views do not fight. */
async function idle(request: APIRequestContext, seats: Seat[]) {
  await settled(request);
  const before = await marks(request);
  const sizes = await Promise.all(seats.map(grid));
  await new Promise((done) => setTimeout(done, 5_000));
  expect(await marks(request)).toEqual(before);
  expect(await Promise.all(seats.map(grid))).toEqual(sizes);
}

async function shots(desktop: Seat, phone: Seat, info: TestInfo, name: string) {
  // xterm draws nothing while it is out of view: bring both terminals into
  // view first, then wait for two frames.
  await phone.screen.scrollIntoViewIfNeeded();
  await desktop.screen.scrollIntoViewIfNeeded();
  for (const seat of [desktop, phone]) {
    await seat.page.evaluate(() => document.fonts.ready);
    await seat.page.evaluate(
      () =>
        new Promise((done) =>
          requestAnimationFrame(() => requestAnimationFrame(done)),
        ),
    );
  }
  await desktop.page.screenshot({
    path: info.outputPath(`${name}-1440.png`),
    animations: "disabled",
  });
  await phone.page.screenshot({
    path: info.outputPath(`${name}-390.png`),
    animations: "disabled",
  });
}

/** A desktop that created a terminal and owns its size, and a phone beside it. */
async function seats(
  browser: Browser,
  request: APIRequestContext,
  overLink = false,
) {
  // Every test has one terminal of its own; the phone attaches the one shown.
  expect((await request.post("/_phone-e2e/size/reset")).ok()).toBe(true);
  const desktop = await pair(browser, request, 1440, 900);
  await desktop.terminals.getByRole("button", { name: "New terminal" }).click();
  await attached(desktop);
  await type(desktop, "printf 'desktop-%s\\n' ade72a");
  await expect(desktop.screen).toHaveAttribute("data-size-owner", "true");
  expect((await request.post("/_phone-e2e/size/watch")).ok()).toBe(true);
  await settled(request);
  const wide = await grid(desktop);
  expect(wide.cols).toBeGreaterThan(60);
  const phone = await pair(browser, request, 390, 844, overLink);
  await attached(phone);
  await expect(phone.screen).toHaveAttribute("data-size-owner", "false");
  await expect.poll(() => grid(phone)).toEqual(wide);
  await settled(request);
  return { desktop, phone, wide };
}

/** The phone types: the PTY takes its size and the desktop follows. */
async function phoneTakesTheSize(
  request: APIRequestContext,
  { desktop, phone, wide }: { desktop: Seat; phone: Seat; wide: Grid },
  text: string,
) {
  await type(phone, text);
  await expect(phone.screen).toHaveAttribute("data-size-owner", "true");
  await expect(desktop.screen).toHaveAttribute("data-size-owner", "false");
  await expect
    .poll(async () => (await grid(phone)).cols)
    .toBeLessThan(wide.cols - 20);
  // The claim applies the size the phone wanted while it followed, and its
  // exact fit at the full font follows; read the size once that has settled.
  await settled(request);
  const narrow = await grid(phone);
  await expect.poll(() => grid(desktop)).toEqual(narrow);
  await expect.poll(async () => (await marks(request)).at(-1)).toEqual(narrow);
  return narrow;
}

test("the device in use sets the PTY's size and the other one follows without fighting", async ({
  browser,
  request,
}, info) => {
  const { desktop, phone, wide } = await seats(browser, request);
  try {
    // The phone attached and fitted its own box without taking the size.
    expect(await grid(desktop)).toEqual(wide);
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "true");
    await shots(desktop, phone, info, "desktop-owns");

    // The phone types: the PTY takes the phone's size, the desktop follows.
    const narrow = await phoneTakesTheSize(
      request,
      { desktop, phone, wide },
      "printf 'phone-%s\\n' ade72b",
    );
    await shots(desktop, phone, info, "phone-owns");

    // Idle: no resize in 5 s, from either side.
    await idle(request, [desktop, phone]);

    // The desktop types: the PTY returns to the desktop's size.
    await type(desktop, "printf 'desktop-%s\\n' ade72c");
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "true");
    await expect(phone.screen).toHaveAttribute("data-size-owner", "false");
    await expect.poll(() => grid(desktop)).toEqual(wide);
    await expect.poll(() => grid(phone)).toEqual(wide);
    await expect.poll(async () => (await marks(request)).at(-1)).toEqual(wide);
    await shots(desktop, phone, info, "desktop-owns-again");
    await idle(request, [desktop, phone]);

    // The phone's textarea still has focus, so a tap raises no focus event;
    // the tap itself takes the size.
    await phone.screen.click();
    await expect(phone.screen).toHaveAttribute("data-size-owner", "true");
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "false");
    await expect.poll(() => grid(desktop)).toEqual(narrow);
    await expect.poll(() => grid(phone)).toEqual(narrow);
    await idle(request, [desktop, phone]);
  } finally {
    await phone.context.close();
    await desktop.context.close();
  }
});

test("attaching again in a focused page does not take the size", async ({
  browser,
  request,
}) => {
  const { desktop, phone, wide } = await seats(browser, request);
  try {
    const owned = await marks(request);
    // The phone detaches and attaches again. Its page has focus, which must
    // not matter: only a tap, focus or input takes the size, never an attach.
    await phone.terminals
      .getByRole("button", { name: "Detach", exact: true })
      .click();
    await expect(phone.screen).toHaveAttribute("data-attachment", "detached");
    await phone.terminals
      .getByRole("button", { name: "Attach", exact: true })
      .click();
    await expect(phone.screen).toHaveAttribute("data-attachment", "attached");
    await expect(phone.screen).toHaveAttribute("data-size-owner", "false");
    await idle(request, [desktop, phone]);
    expect(await marks(request)).toEqual(owned);
    expect(await grid(desktop)).toEqual(wide);
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "true");
  } finally {
    await phone.context.close();
    await desktop.context.close();
  }
});

test("a reattached phone follows the resized desktop and claims its own grid in one resize", async ({
  browser,
  request,
}) => {
  const { desktop, phone, wide } = await seats(browser, request);
  try {
    await phone.terminals
      .getByRole("button", { name: "Detach", exact: true })
      .click();
    await expect(phone.screen).toHaveAttribute("data-attachment", "detached");

    await desktop.page.setViewportSize({ width: 1100, height: 760 });
    await expect
      .poll(async () => (await grid(desktop)).cols)
      .toBeLessThan(wide.cols);
    await expect
      .poll(async () => (await grid(desktop)).rows)
      .toBeLessThan(wide.rows);
    await settled(request);
    const resized = await grid(desktop);
    expect((await marks(request)).at(-1)).toEqual(resized);

    await phone.terminals
      .getByRole("button", { name: "Attach", exact: true })
      .click();
    await expect(phone.screen).toHaveAttribute("data-attachment", "attached");
    await expect(phone.screen).toHaveAttribute("data-size-owner", "false");
    await expect.poll(() => grid(phone)).toEqual(resized);
    const before = (await marks(request)).length;

    await phone.screen.click();
    await expect(phone.screen).toHaveAttribute("data-size-owner", "true");
    await expect
      .poll(async () => (await grid(phone)).cols)
      .toBeLessThan(resized.cols);
    await settled(request);
    const phoneGrid = await grid(phone);
    expect((await marks(request)).slice(before)).toEqual([phoneGrid]);
    await expect.poll(() => grid(desktop)).toEqual(phoneGrid);
  } finally {
    await phone.context.close();
    await desktop.context.close();
  }
});

test("the desktop's size is back within 5 s of the phone leaving the page", async ({
  browser,
  request,
}, info) => {
  const { desktop, phone, wide } = await seats(browser, request);
  try {
    const narrow = await phoneTakesTheSize(
      request,
      { desktop, phone, wide },
      "printf 'phone-%s\\n' ade72d",
    );
    expect(narrow.cols).toBeLessThan(wide.cols - 20);
    // Leaving the page closes the phone's connection at once.
    const leftAt = Date.now();
    await phone.page.goto("about:blank");
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "true", {
      timeout: 5_000,
    });
    console.log(
      `size owner passed on ${Date.now() - leftAt} ms after the phone left`,
    );
    await expect.poll(() => grid(desktop), { timeout: 5_000 }).toEqual(wide);
    await expect
      .poll(async () => (await marks(request)).at(-1), { timeout: 5_000 })
      .toEqual(wide);
    await desktop.screen.scrollIntoViewIfNeeded();
    await desktop.page.screenshot({
      path: info.outputPath("phone-closed-1440.png"),
      animations: "disabled",
    });
    await idle(request, [desktop]);
  } finally {
    await phone.context.close();
    await desktop.context.close();
  }
});

/** The phone is hidden, its link is cut, and it is seen again. */
async function comeBack(
  request: APIRequestContext,
  { page }: Seat,
  cut: "silent" | "closed",
) {
  await page.evaluate(() => {
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "hidden",
    });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect((await request.post(`/_phone-e2e/link?cut=${cut}`)).ok()).toBe(true);
  const dialled = page.waitForEvent("websocket", { timeout: 10_000 });
  await page.evaluate(() => {
    Reflect.deleteProperty(document, "visibilityState");
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await dialled;
}

const ONE_ENGINE = "WebKit sees every break that Chromium sees, and one more";

test("a phone that comes back keeps the size beside a desktop nobody touches", async ({
  browser,
  browserName,
  request,
}) => {
  test.skip(browserName !== "webkit", ONE_ENGINE);
  await request.post("/_phone-e2e/link?round-trip=100");
  const { desktop, phone, wide } = await seats(browser, request, true);
  try {
    const narrow = await phoneTakesTheSize(
      request,
      { desktop, phone, wide },
      "printf 'phone-%s\\n' ade747a",
    );
    let width = 390;
    for (const cut of ["silent", "closed"] as const) {
      const before = (await marks(request)).length;
      await comeBack(request, phone, cut);
      // Longer than the core keeps the old connection.
      await idle(request, [desktop, phone]);
      await expect(phone.screen).toHaveAttribute("data-attachment", "attached");
      await expect(phone.screen).toHaveAttribute("data-size-owner", "true");
      await expect(desktop.screen).toHaveAttribute("data-size-owner", "false");
      // Not even for a moment did the desktop's width come in between.
      for (const given of (await marks(request)).slice(before))
        expect(given.cols, `after a ${cut} cut`).toBeLessThanOrEqual(
          narrow.cols,
        );
      // Its size is the phone's to change, without a tap.
      const { cols } = await grid(phone);
      width -= 30;
      await phone.page.setViewportSize({ width, height: 844 });
      await expect
        .poll(async () => (await grid(phone)).cols)
        .toBeLessThan(cols);
      await settled(request);
      expect((await marks(request)).at(-1)).toEqual(await grid(phone));
    }
  } finally {
    await phone.context.close();
    await desktop.context.close();
  }
});

for (const cut of ["silent", "closed"] as const)
  test(`the desktop's size is back within 5 s of a phone that came back after a ${cut} cut and left`, async ({
    browser,
    browserName,
    request,
  }) => {
    test.skip(browserName !== "webkit", ONE_ENGINE);
    await request.post("/_phone-e2e/link?round-trip=100");
    const { desktop, phone, wide } = await seats(browser, request, true);
    try {
      await phoneTakesTheSize(
        request,
        { desktop, phone, wide },
        "printf 'phone-%s\\n' ade747b",
      );
      await comeBack(request, phone, cut);
      // The new connection is up after about 0.8 s, and the core still holds
      // the old one.
      await phone.page.waitForTimeout(1_500);
      const leftAt = Date.now();
      await phone.page.goto("about:blank");
      await expect(desktop.screen).toHaveAttribute("data-size-owner", "true", {
        timeout: 5_000,
      });
      await expect
        .poll(() => grid(desktop), {
          timeout: Math.max(1, leftAt + 5_000 - Date.now()),
        })
        .toEqual(wide);
      console.log(
        `size passed on ${Date.now() - leftAt} ms after the phone left (${cut})`,
      );
    } finally {
      await phone.context.close();
      await desktop.context.close();
    }
  });
