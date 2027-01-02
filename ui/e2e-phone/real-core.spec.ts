import { readFileSync } from "node:fs";
import { expect, test, type Page } from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  relay: string;
  offer: string;
  build: string;
  projectName: string;
};

async function openOffer(page: Page) {
  try {
    await page.goto(fixture.offer);
  } catch {
    throw new Error("The test browser could not open the pairing offer");
  }
}

test("pairs with the real core, receives terminal output, and returns to pairing after revoke", async ({
  page,
  browser,
  request,
}, info) => {
  const sockets: URL[] = [];
  page.on("websocket", (socket) => sockets.push(new URL(socket.url())));
  const buildPath = `/ui/${encodeURIComponent(fixture.build)}/app.js`;
  const built = page.waitForResponse(
    (response) =>
      new URL(response.url()).pathname === buildPath && response.ok(),
  );
  const project = page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) });
  const demoSwitch = page.locator("header .demo-switch");

  await page.setViewportSize({ width: 390, height: 844 });
  await openOffer(page);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await built;
  await expect(project).toBeVisible({ timeout: 20_000 });
  await expect.soft(demoSwitch, "paired header at 390px").toHaveCount(0);
  await page.screenshot({ path: info.outputPath("projects-phone.png") });
  await page.reload();
  await expect(project).toBeVisible({ timeout: 20_000 });
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect.soft(demoSwitch, "paired header at 1440px").toHaveCount(0);
  await page.screenshot({ path: info.outputPath("projects-desktop.png") });
  await page.setViewportSize({ width: 390, height: 844 });

  const menu = page.getByRole("button", { name: "Menu", exact: true });
  await menu.click();
  await page.getByRole("link", { name: "Settings", exact: true }).click();
  // ADE-73: the switch is in Settings' «General» section.
  await page.getByRole("link", { name: /^General/ }).click();
  const windowControls = page.locator(".window-controls");
  await expect(
    page.locator('.settings-section[data-settings="general"]'),
  ).toBeVisible();
  await expect(page.locator(".editor-setting")).toHaveCount(0);
  await expect(windowControls).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("ade-268-phone-390-general.png"),
    animations: "disabled",
    fullPage: true,
  });
  // ADE-73 review N2: the paired phone has neither developer tool, so
  // Settings offers no developer section.
  await expect(
    page.getByRole("switch", { name: "Developer section" }),
  ).toHaveCount(0);
  await expect(page.getByRole("link", { name: /^Developer/ })).toHaveCount(0);
  const closeBehavior = page.getByRole("group", {
    name: "When closing the window",
  });
  const keep = closeBehavior.getByRole("radio", {
    name: "Keep agents running",
  });
  const stop = closeBehavior.getByRole("radio", { name: "Stop all agents" });
  await expect(keep).toBeChecked();
  await expect(stop).toHaveAccessibleDescription(
    "The phone reconnects when you open adehq on the computer.",
  );
  await stop.check();
  await expect(stop).toBeEnabled();
  await page.reload();
  await expect(stop).toBeChecked({ timeout: 20_000 });
  await keep.check();
  await expect(keep).toBeEnabled();
  await page.getByRole("switch", { name: "Terminal screen reader" }).check();
  await menu.click();
  await page.getByRole("link", { name: "Projects", exact: true }).click();
  await project.click();
  const launchEditor = page.getByRole("button", { name: /^Open in IDE/ });
  await expect(launchEditor).toHaveCount(0);
  await page.getByRole("tab", { name: "Code", exact: true }).click();
  const code = page.getByRole("tabpanel", { name: "Code", exact: true });
  await expect(code).toBeVisible();
  await expect(launchEditor).toHaveCount(0);
  await expect(windowControls).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("ade-268-phone-390-code.png"),
    animations: "disabled",
  });
  // ADE-73: the terminals have their own tab.
  await page.getByRole("tab", { name: "Terminals" }).click();
  const terminals = page.locator(".project-terminals");
  await terminals.getByRole("button", { name: "New terminal" }).click();
  await expect(terminals.getByRole("button", { name: "Detach" })).toBeVisible();
  await terminals.locator("textarea.xterm-helper-textarea").focus();
  await page.keyboard.type("printf 'phone-%s\\n' ade43b");
  await page.keyboard.press("Enter");
  // The PTY echo contains the format string. Only the output contains phone-ade43b.
  await expect(terminals.locator(".xterm-accessibility-tree")).toContainText(
    "phone-ade43b",
  );
  await page.screenshot({ path: info.outputPath("terminal-phone.png") });

  await test.step("A notification link opens the named terminal without pairing again", async () => {
    // ADE-73: the terminals are tabs; the selected one names its terminal.
    const tabs = terminals.getByRole("tablist", { name: "Active terminal" });
    const active = tabs.getByRole("tab", { selected: true });
    const first = String(await active.getAttribute("data-terminal"));
    const notice = await request.post("/_phone-e2e/notification");
    expect(notice.ok()).toBe(true);
    const { link, terminal } = (await notice.json()) as {
      link: string;
      terminal: string;
    };
    await expect(tabs.getByRole("tab")).toHaveCount(2);
    await expect(active).toHaveAttribute("data-terminal", first);
    expect(terminal).not.toBe(first);

    await page.goto(link);
    await expect(active).toHaveAttribute("data-terminal", terminal, {
      timeout: 20_000,
    });
  });

  const revoked = await request.post("/_phone-e2e/revoke");
  expect(revoked.ok()).toBe(true);
  await expect(page.getByRole("alert")).toContainText(
    "This device was disconnected in adehq settings.",
  );
  await expect(page.getByLabel("Code from the adehq window")).toBeVisible();
  await page.screenshot({ path: info.outputPath("revoked-phone.png") });
  await page.reload();
  await expect(page.getByLabel("Code from the adehq window")).toBeVisible();

  const fresh = await browser.newContext({ locale: "en-US" });
  try {
    const clean = await fresh.newPage();
    await clean.goto(fixture.origin);
    await expect(
      clean.getByRole("heading", { name: "Pair this device" }),
    ).toBeVisible();
    await expect(clean.getByLabel("Code from the adehq window")).toHaveCount(0);
    await openOffer(clean);
    await expect(clean.getByRole("alert")).toContainText(
      "This link has expired or was already used.",
    );
    await expect(clean).toHaveURL(`${fixture.origin}/`);
  } finally {
    await fresh.close();
  }

  expect(sockets.length).toBeGreaterThan(0);
  for (const socket of sockets) {
    expect(socket.host).toBe(new URL(fixture.relay).host);
    expect(socket.search).toBe("");
    expect(socket.hash).toBe("");
  }
});

for (const [locale, text] of [
  [
    "en",
    {
      menu: "Menu",
      resources: "Resources",
      models: "Model ranking",
      limits: "Limits",
    },
  ],
  [
    "ru",
    {
      menu: "Меню",
      resources: "Ресурсы",
      models: "Рейтинг моделей",
      limits: "Лимиты",
    },
  ],
] as const) {
  test.describe(`paired phone usage in ${locale}`, () => {
    test.use({ locale });

    test("reads usage after the Dec 10 shell handshake", async ({
      page,
      request,
    }, info) => {
      const welcomes: string[][] = [];
      await page.exposeFunction("notePhoneWelcome", (features: string[]) => {
        welcomes.push(features);
      });
      // Reproduce the Dec 10 shell's first session hello on the wire. The
      // wasm transport and the real core still perform pairing and negotiate
      // both sessions. Subsequent hellos pass through as sent by the app.
      await page.route("**/ade_phone.js", async (route) => {
        const response = await route.fetch();
        await route.fulfill({
          response,
          body: `${await response.text()}
const sendFrame = PhoneStream.prototype.send_frame;
const receiveFrame = PhoneStream.prototype.receive_frame;
const decoder = new TextDecoder();
let discovery = true;
PhoneStream.prototype.send_frame = function (body, limit) {
  if (discovery && body[0] === 0) {
    const frame = JSON.parse(decoder.decode(body.subarray(1)));
    if (frame.t === "hello" && frame.auth?.scheme === "remote-session") {
      discovery = false;
      frame.features = ["agents", "accounts", "sandbox"];
      const payload = new TextEncoder().encode(JSON.stringify(frame));
      body = new Uint8Array(payload.length + 1);
      body.set(payload, 1);
    }
  }
  return sendFrame.call(this, body, limit);
};
PhoneStream.prototype.receive_frame = async function (limit) {
  const body = await receiveFrame.call(this, limit);
  if (body[0] === 0) {
    const frame = JSON.parse(decoder.decode(body.subarray(1)));
    if (frame.t === "welcome" && frame.principal.kind === "phone")
      await globalThis.notePhoneWelcome(frame.features);
  }
  return body;
};`,
        });
      });

      await page.setViewportSize({ width: 390, height: 844 });
      const offer = await request.post("/_phone-e2e/offer");
      expect(offer.ok()).toBe(true);
      const { link } = (await offer.json()) as { link: string };
      try {
        await page.goto(link);
      } catch {
        throw new Error("The test browser could not open the pairing offer");
      }
      const menu = page.getByRole("button", { name: text.menu, exact: true });
      await menu.click({ timeout: 20_000 });
      await page.getByRole("link", { name: text.limits, exact: true }).click();
      expect(welcomes[0], "the shell welcome lacks usage").toBeDefined();
      expect(welcomes[0]).not.toContain("usage");
      const spend = page.locator(".usage-period-ledger .usage-answer");
      await expect(
        spend,
        "paired phone renders the usage.spend reply",
      ).toBeVisible();
      expect(welcomes[1], "the app negotiated usage").toContain("usage");
      await page.screenshot({
        path: info.outputPath(`phone-usage-${locale}-390.png`),
      });
      await menu.click();
      await page
        .getByRole("link", { name: text.resources, exact: true })
        .click();
      await expect(
        page.locator('[data-usage="models"] .usage-answer'),
        "paired phone renders the usage.models reply",
      ).toBeVisible();
      await menu.click();
      await page.getByRole("link", { name: text.limits, exact: true }).click();
      await expect(
        page.locator('[data-usage="limits"] > .usage-answer'),
        "paired phone renders the usage.limits reply",
      ).toBeVisible();

      // The phone runner runs WebKit last and Playwright clears this suite's
      // output directory when each browser starts.
      if (locale === "en" && info.project.name === "webkit") {
        await menu.click();
        await page
          .getByRole("link", { name: text.limits, exact: true })
          .click();
        await expect(spend).toBeVisible();
        for (const width of [1024, 1200, 1440]) {
          await page.setViewportSize({ width, height: 900 });
          if (width === 1024) {
            await page.screenshot({
              path: info.outputPath("phone-usage-en-1024.png"),
            });
            await menu.click();
            await expect(page.locator("dialog.drawer[open]")).toBeVisible();
          } else {
            await expect(page.locator(".workspace > .sections")).toBeVisible();
          }
          await page.screenshot({
            path: info.outputPath(
              `phone-usage-en-${width}${width === 1024 ? "-drawer" : ""}.png`,
            ),
            animations: "disabled",
          });
          if (width === 1024) await page.keyboard.press("Escape");
        }
      }
    });
  });
}

test("an update of adehq while the phone is away: the new version opens by itself and the typed text stays (ADE-677)", async ({
  page,
  request,
  browserName,
}, info) => {
  test.skip(browserName !== "chromium", "one browser goes through an update");
  const before = "before-the-update";
  const current = `/ui/${encodeURIComponent(fixture.build)}/`;
  let updated = false;
  // Until the update the core names another build, whose folder has the same
  // files. The page notes what each of its connections sends.
  await page.route(`**/ui/${before}/**`, async (route) => {
    const url = route.request().url().replace(`/ui/${before}/`, current);
    await route.fulfill({ response: await route.fetch({ url }) });
  });
  await page.route("**/ade_phone.js", async (route) => {
    const response = await route.fetch();
    await route.fulfill({
      response,
      body: `${await response.text()}
const sendFrame = PhoneStream.prototype.send_frame;
const receiveFrame = PhoneStream.prototype.receive_frame;
const decoder = new TextDecoder();
const connections = new Map();
globalThis.phoneFrames = [];
PhoneStream.prototype.send_frame = function (body, limit) {
  if (!connections.has(this)) {
    connections.set(this, []);
    globalThis.phoneFrames.push(connections.get(this));
  }
  if (body[0] === 0) {
    const frame = JSON.parse(decoder.decode(body.subarray(1)));
    connections.get(this).push(frame.op ?? frame.t);
  }
  return sendFrame.call(this, body, limit);
};
PhoneStream.prototype.receive_frame = async function (limit) {
  const body = await receiveFrame.call(this, limit);
  if (${String(updated)} || body[0] !== 0) return body;
  const frame = JSON.parse(decoder.decode(body.subarray(1)));
  if (frame.t !== "welcome" || frame.principal.kind !== "phone") return body;
  frame.core.build = ${JSON.stringify(before)};
  const payload = new TextEncoder().encode(JSON.stringify(frame));
  const renamed = new Uint8Array(payload.length + 1);
  renamed.set(payload, 1);
  return renamed;
};`,
    });
  });
  const sent = () =>
    page.evaluate(() => Reflect.get(globalThis, "phoneFrames") as string[][]);

  await page.setViewportSize({ width: 390, height: 844 });
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const { link } = (await offer.json()) as { link: string };
  try {
    await page.goto(link);
  } catch {
    throw new Error("The test browser could not open the pairing offer");
  }
  await expect(
    page
      .locator("#projects .project-item")
      .filter({ has: page.getByText(fixture.projectName, { exact: true }) }),
  ).toBeVisible({ timeout: 20_000 });

  const sockets: string[] = [];
  page.on("websocket", (socket) => sockets.push(socket.url()));
  await page.goto("/?new=name");
  const title = page.getByRole("textbox", {
    name: "Project name",
    exact: true,
  });
  await title.fill("Typed before the update", { timeout: 20_000 });
  expect(sockets.length, "a second load connects once").toBe(1);

  // The phone throws the page away, adehq is updated, the person comes back.
  updated = true;
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(`**${current}app.js`, async (route) => {
    await held;
    await route.continue();
  });
  const handover = page.waitForRequest(
    (asked) => new URL(asked.url()).pathname === `${current}app.js`,
  );
  await page.reload({ waitUntil: "commit" });
  await handover;
  // A read of the old version that was answered in time is given back.
  const reads = ["core.status", "events.subscribe", "events.unsubscribe"];
  const [old, ...none] = await sent();
  expect(none).toEqual([]);
  expect(old?.[0]).toBe("hello");
  expect(
    old?.slice(1).filter((op) => !reads.includes(op)),
    "the old version only said hello and read",
  ).toEqual([]);
  await expect(page.locator(".phone-pairing [role='status']")).toBeVisible();
  await expect(title).toHaveCount(0);
  await page.screenshot({ path: info.outputPath("update-waiting.png") });

  release();
  await expect(title).toHaveValue("Typed before the update", {
    timeout: 20_000,
  });
  await page.screenshot({ path: info.outputPath("update-done.png") });
  const frames = await sent();
  expect(frames).toHaveLength(2);
  expect(frames[0], "nothing more of the old version").toEqual(old);
  expect(sockets.length, "one connection of each version").toBe(3);
});

test(
  "a paired phone changes both internal document language settings",
  {
    annotation: {
      type: "why-engines",
      description:
        "The paired owner edits both settings through the phone dropdown in the Chromium and iPhone WebKit views.",
    },
  },
  async ({ page, request }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const offer = await request.post("/_phone-e2e/offer");
    expect(offer.ok()).toBe(true);
    const { link } = (await offer.json()) as { link: string };
    try {
      await page.goto(link);
    } catch {
      throw new Error("The test browser could not open the pairing offer");
    }
    const project = page.locator("#projects .project-item").filter({
      has: page.getByText(fixture.projectName, { exact: true }),
    });
    const menu = page.getByRole("button", { name: "Menu", exact: true });
    const language = page.getByRole("combobox", {
      name: "Internal document language",
      exact: true,
    });
    const frame = async (
      picker: typeof language,
      width: number,
      name: string,
      inherited: boolean,
    ) => {
      await page.setViewportSize({ width, height: 844 });
      await picker.scrollIntoViewIfNeeded();
      if (inherited) {
        const value = picker.locator(".dropdown-value");
        await expect
          .poll(() =>
            value.evaluate((label) => label.scrollWidth <= label.clientWidth),
          )
          .toBe(true);
      }
      await page.screenshot({
        path: info.outputPath(`ade-1152-${name}.png`),
        animations: "disabled",
      });
    };
    const frames = async (
      view: "general" | "project",
      stage: "before" | "saved",
    ) => {
      if (info.project.name !== "webkit") return;
      // Capture the product's responsive layouts during this same settings case.
      for (const width of [390, 1024, 1200, 1440]) {
        await frame(
          language,
          width,
          `${view}-${width}-${stage}`,
          view === "project" && stage === "before",
        );
      }
      await page.setViewportSize({ width: 390, height: 844 });
    };
    const choose = async (name: string) => {
      await language.click();
      await page.getByRole("option", { name, exact: true }).click();
      await expect(language).toHaveText(name);
    };
    await expect(project).toBeVisible({ timeout: 20_000 });
    await menu.click();
    await page.getByRole("link", { name: "Settings", exact: true }).click();
    await page.getByRole("link", { name: /^General/ }).click();
    await expect(language).toHaveText("English");
    await frames("general", "before");
    await choose("Russian");
    await frames("general", "saved");
    await page.reload();
    await expect(language).toHaveText("Russian");
    await menu.click();
    await page.getByRole("link", { name: "Projects", exact: true }).click();
    await project.click();
    await page.getByRole("tab", { name: "Settings", exact: true }).click();
    await expect(language).toHaveText("As for all projects (Russian)");
    const projectSettingsUrl = page.url();
    await frames("project", "before");
    await choose("English");
    await frames("project", "saved");
    await page.reload();
    await expect(language).toHaveText("English");
    await choose("As for all projects (Russian)");
    await menu.click();
    await page.getByRole("link", { name: "Settings", exact: true }).click();
    await page.getByRole("link", { name: /^General/ }).click();
    await expect(language).toHaveText("Russian");
    await choose("English");

    if (info.project.name === "webkit") {
      await page.evaluate(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      await page.goto(projectSettingsUrl);
      const russianLanguage = page.getByRole("combobox", {
        name: "Язык внутренних документов",
        exact: true,
      });
      await expect(russianLanguage).toHaveText(
        "Как у всех проектов (английский)",
      );
      for (const width of [390, 1440]) {
        await frame(
          russianLanguage,
          width,
          `project-${width}-inherit-ru`,
          true,
        );
      }
    }
  },
);
