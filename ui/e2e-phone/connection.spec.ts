import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  endpoint: string;
  relay: string;
  secret: string;
  build: string;
};

test("pairs a phone and loads the same UI after reconnect", async ({
  page,
  browser,
}, info) => {
  const sockets: URL[] = [];
  page.on("websocket", (socket) => sockets.push(new URL(socket.url())));
  const buildPath = `/ui/${encodeURIComponent(fixture.build)}/app.js`;
  const built = page.waitForResponse(
    (response) =>
      new URL(response.url()).pathname === buildPath && response.ok(),
  );
  const offer = new URL("/", fixture.origin);
  offer.hash = new URLSearchParams({
    v: "1",
    n: fixture.endpoint,
    r: fixture.relay.replace(/\/$/, ""),
    c: fixture.secret,
  }).toString();

  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(offer.href);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await built;
  const project = page
    .getByText("Relay projects fixture", { exact: true })
    .first();
  await expect(project).toBeVisible({ timeout: 20_000 });
  await page.screenshot({ path: info.outputPath("paired-phone.png") });

  // ADE-677: the app of the build the page knows makes the only connection.
  const beforeReload = sockets.length;
  await page.reload();
  await expect(project).toBeVisible({ timeout: 20_000 });
  expect(sockets.length).toBe(beforeReload + 1);

  const bundle = `**${buildPath}`;
  await page.route(bundle, (route) => route.fulfill({ status: 404 }));
  await page.reload();
  await expect(page.getByRole("alert")).toHaveText(
    "This phone page and your copy of adehq use different versions. Update adehq on your computer.",
    { timeout: 20_000 },
  );
  await page.unroute(bundle);
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(project).toBeVisible({ timeout: 20_000 });

  const beforeResume = sockets.length;
  await page.evaluate(() => {
    Object.defineProperty(document, "visibilityState", {
      configurable: true,
      value: "hidden",
    });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  // ADE-676: a connection that lives is kept, so this one is cut meanwhile.
  const cut = await page.request.post("/_phone-e2e/link?cut=silent");
  expect(cut.ok()).toBe(true);
  await page.evaluate(() => {
    Reflect.deleteProperty(document, "visibilityState");
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await expect.poll(() => sockets.length).toBeGreaterThan(beforeResume);
  await expect(
    page.getByText("Relay projects after resync", { exact: true }).first(),
    "An expired cursor must recover with a fresh snapshot",
  ).toBeVisible({ timeout: 8_000 });
  const broken = info.project.name === "webkit" ? 1 : 0;
  expect(sockets.length).toBe(beforeResume + 1 + broken);
  expect(sockets.length).toBeGreaterThan(0);
  for (const socket of sockets) {
    expect(socket.host).toBe(new URL(fixture.relay).host);
    expect(socket.search).toBe("");
    expect(socket.hash).toBe("");
  }

  const fresh = await browser.newContext({
    locale: "en-US",
    viewport: { width: 1280, height: 900 },
  });
  try {
    const clean = await fresh.newPage();
    await clean.goto(fixture.origin);
    await expect(
      clean.getByRole("heading", { name: "Pair this device" }),
    ).toBeVisible();
    await expect(
      clean.getByRole("button", { name: "Scan QR code" }),
    ).toBeVisible();
    await expect(clean.getByLabel("Pairing link")).toBeVisible();
    await expect(clean.getByLabel("Code from the adehq window")).toHaveCount(0);
    await clean.screenshot({ path: info.outputPath("pairing-desktop.png") });
    await clean.setViewportSize({ width: 390, height: 844 });
    await clean.screenshot({ path: info.outputPath("pairing-phone.png") });

    // A link that identifies the computer enables the six-digit fallback.
    offer.hash = new URLSearchParams({
      v: "1",
      n: fixture.endpoint,
      r: fixture.relay.replace(/\/$/, ""),
    }).toString();
    await clean.getByLabel("Pairing link").fill(offer.href);
    await clean.getByRole("button", { name: "Open pairing link" }).click();
    await expect(clean.getByLabel("Code from the adehq window")).toBeVisible();
  } finally {
    await fresh.close();
  }
});
