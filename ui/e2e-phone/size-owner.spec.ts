// ADE-72: one size owner per terminal when a phone and a desktop show it
// together, against a real core (ui/e2e-phone/core.mjs). Two browsers are
// paired to the core: one at 1440 px, which stands for the desktop window and
// runs the same interface, and one at 390 px, the phone. They attach to the
// same terminal. The core's trace of resizes is the list of `stream.resized`
// marks a view attachment of the harness receives (core.mjs, watchSizes).
//
// 1. The desktop creates the terminal and owns its size.
// 2. The phone attaches, in a focused page: attaching must not take the size.
// 3. The phone types: the PTY takes the phone's size.
// 4. Nothing resizes during 5 s of idle.
// 5. The desktop types: the PTY returns to the desktop's size.
// 6. A tap on the phone's terminal, which still has focus, takes the size.
// 7. The desktop types again; the phone detaches and attaches again in a
//    focused page, and the desktop keeps the size.
// 8. The phone types, then leaves the page: within 5 s the desktop's size is
//    back (the phone closes its connection on pagehide).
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
  await page.goto(link);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 20_000 });
  await page.getByRole("tab", { name: "Worktree" }).click();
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
  // xterm draws nothing while it is out of view: bring the phone's terminal
  // into view first, then wait for two frames.
  await phone.screen.scrollIntoViewIfNeeded();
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

test("the device in use sets the PTY's size and the other one follows without fighting", async ({
  browser,
  request,
}, info) => {
  // 1. The desktop creates the terminal and owns its size.
  const desktop = await pair(browser, request, 1440, 900);
  await desktop.terminals.getByRole("button", { name: "New terminal" }).click();
  await attached(desktop);
  await type(desktop, "printf 'desktop-%s\\n' ade72a");
  await expect(desktop.screen).toHaveAttribute("data-size-owner", "true");
  expect((await request.post("/_phone-e2e/size/watch")).ok()).toBe(true);
  await settled(request);
  const wide = await grid(desktop);
  expect(wide.cols).toBeGreaterThan(60);
  const before = await marks(request);

  // 2. The phone attaches. It fits to its own box and still does not resize
  // the PTY: the desktop's size stays, and the phone draws it smaller.
  const phone = await pair(browser, request, 390, 844);
  try {
    await attached(phone);
    await expect(phone.screen).toHaveAttribute("data-size-owner", "false");
    await expect.poll(() => grid(phone)).toEqual(wide);
    await settled(request);
    expect(await grid(desktop)).toEqual(wide);
    expect(await marks(request)).toEqual(before);
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "true");
    await shots(desktop, phone, info, "desktop-owns");

    // 3. The phone types: the PTY takes the phone's size, the desktop follows.
    await type(phone, "printf 'phone-%s\\n' ade72b");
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
    await expect
      .poll(async () => (await marks(request)).at(-1))
      .toEqual(narrow);
    await shots(desktop, phone, info, "phone-owns");

    // 4. Idle: no resize in 5 s, from either side.
    await idle(request, [desktop, phone]);

    // 5. The desktop types: the PTY returns to the desktop's size.
    await type(desktop, "printf 'desktop-%s\\n' ade72c");
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "true");
    await expect(phone.screen).toHaveAttribute("data-size-owner", "false");
    await expect.poll(() => grid(desktop)).toEqual(wide);
    await expect.poll(() => grid(phone)).toEqual(wide);
    await expect.poll(async () => (await marks(request)).at(-1)).toEqual(wide);
    await shots(desktop, phone, info, "desktop-owns-again");
    await idle(request, [desktop, phone]);

    // 6. The phone's textarea still has focus, so a tap raises no focus event;
    // the tap itself takes the size.
    await phone.screen.click();
    await expect(phone.screen).toHaveAttribute("data-size-owner", "true");
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "false");
    await expect.poll(() => grid(desktop)).toEqual(narrow);
    await expect.poll(() => grid(phone)).toEqual(narrow);
    await settled(request);

    // 7. The desktop types again. The phone then attaches again with its page
    // focused: only a tap, focus or input takes the size, never an attach.
    await type(desktop, "printf 'desktop-%s\\n' ade72e");
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "true");
    await expect.poll(() => grid(phone)).toEqual(wide);
    await settled(request);
    const owned = await marks(request);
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
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "true");

    // 8. The phone types and leaves the page: its connection closes at once,
    // and the desktop's size is back within 5 s.
    await type(phone, "printf 'phone-%s\\n' ade72d");
    await expect(phone.screen).toHaveAttribute("data-size-owner", "true");
    await expect.poll(() => grid(desktop)).toEqual(narrow);
    const leftAt = Date.now();
    await phone.page.goto("about:blank");
    await expect(desktop.screen).toHaveAttribute("data-size-owner", "true", {
      timeout: 5_000,
    });
    console.log(
      `size owner passed on ${Date.now() - leftAt} ms after the phone left`,
    );
  } finally {
    await phone.context.close();
  }
  await expect.poll(() => grid(desktop)).toEqual(wide);
  await expect.poll(async () => (await marks(request)).at(-1)).toEqual(wide);
  await desktop.page.screenshot({
    path: info.outputPath("phone-closed-1440.png"),
    animations: "disabled",
  });
  await idle(request, [desktop]);
  await desktop.context.close();
});
