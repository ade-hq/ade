// ADE-26: the second device of the desktop e2e's LAN run. The desktop window
// (ui/e2e/desktop/real-core.js) turns browser access on and writes the address
// and a one-time code to artifacts/desktop-e2e/lan/pairing; this browser pairs
// with them at phone size, works with the real core's projects and a terminal,
// opens a demo dataset in a second window of the same device, then waits while
// the window disconnects it and checks that the core refuses it in both. Each
// side tells the other how its part went through a note.
import { mkdir, readFile, rename, writeFile } from "node:fs/promises";
import { expect, test, type Page, type TestInfo } from "@playwright/test";

const notes = new URL("../../artifacts/desktop-e2e/lan/", import.meta.url);
const device = "Телефон e2e";

async function waitFor(name: string, timeoutMs: number): Promise<string> {
  const end = Date.now() + timeoutMs;
  for (;;) {
    try {
      return await readFile(new URL(name, notes), "utf8");
    } catch {
      if (Date.now() > end) throw new Error(`no note ${name} in time`);
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }
}

async function note(name: string, text: string) {
  await mkdir(notes, { recursive: true });
  const temporary = new URL(`.${name}.tmp`, notes);
  await writeFile(temporary, text);
  await rename(temporary, new URL(name, notes));
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
  await page.screenshot({
    path: info.outputPath(`${name}.png`),
    animations: "disabled",
  });
}

/** What the core answers a `hello` with this token, outside the interface. */
function helloWith(page: Page, token: string): Promise<unknown> {
  return page.evaluate(
    (proof) =>
      new Promise((resolve, reject) => {
        const url = new URL("/core", location.href);
        url.protocol = "ws:";
        const socket = new WebSocket(url, "ade-core.1");
        const timer = setTimeout(() => reject(new Error("no answer")), 10_000);
        socket.onopen = () =>
          socket.send(
            JSON.stringify({
              t: "hello",
              protocol: { versions: [1] },
              client: { name: "ade-e2e", version: "1" },
              features: [],
              auth: { scheme: "phone-session", proof },
            }),
          );
        socket.onmessage = (event) => {
          clearTimeout(timer);
          resolve(JSON.parse(String(event.data)));
        };
        socket.onerror = () => reject(new Error("WebSocket error"));
      }),
    token,
  );
}

test("a second browser pairs, works with real data and is refused after revoke", async ({
  browser,
  page,
}, info) => {
  const exceptions: string[] = [];
  page.on("pageerror", (error) => exceptions.push(error.message));
  let stage = "paired";
  try {
    // The browser starts beside the desktop e2e's first window runs; the code comes in the last.
    const { url, code } = JSON.parse(await waitFor("pairing", 180_000)) as {
      url: string;
      code: string;
    };
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.goto(url);
    await expect(
      page.getByRole("heading", { name: "adehq в браузере" }),
    ).toBeVisible();
    await capture(page, info, "pairing-1440");
    await page.setViewportSize({ width: 390, height: 844 });
    await capture(page, info, "pairing-390");

    await page.getByLabel("Код из окна adehq").fill(code);
    await page.getByLabel("Название этого устройства").fill(device);
    await page.getByRole("button", { name: "Подключить" }).click();

    // The real core's projects, as the desktop runs registered them.
    await expect(page.locator("#projects .project-item-name")).toHaveText([
      "alpha",
      "beta",
    ]);
    const token = await page.evaluate(() =>
      localStorage.getItem("ade.lan.device.v1"),
    );
    expect(token).toMatch(/^[A-Za-z0-9+/]{43}=$/);
    await capture(page, info, "projects-390");

    // Observe the terminal output through xterm's accessibility tree.
    const menu = page.getByRole("button", { name: "Меню", exact: true });
    await menu.click();
    await page.getByRole("link", { name: "Настройки", exact: true }).click();
    // ADE-73: the switch is in Настройки's «Общие» section.
    await page.getByRole("link", { name: /^Общие/ }).click();
    await page
      .getByRole("switch", { name: "Экранный диктор в терминале" })
      .check();
    await menu.click();
    await page.getByRole("link", { name: "Проекты", exact: true }).click();

    await page
      .locator("#projects .project-item")
      .filter({
        has: page.locator(".project-item-name", { hasText: /^alpha$/ }),
      })
      .click();
    await expect(page.locator("#project-title")).toHaveText("alpha");
    // ADE-73: the terminals have their own tab.
    await page.getByRole("tab", { name: "Терминалы" }).click();
    const terminals = page.locator(".project-terminals");
    // ADE-73: the terminals are tabs; each names its terminal.
    const choices = terminals.getByRole("tablist", {
      name: "Активный терминал",
    });
    // count() does not wait: count once the panel is drawn, with the terminals the core reported.
    await expect(
      terminals.getByRole("heading", { name: "Терминалы проекта" }),
    ).toBeVisible();
    const before = await choices.getByRole("tab").count();
    const listed = () =>
      choices
        .getByRole("tab")
        .evaluateAll((tabs) =>
          tabs.map((tab) => tab.getAttribute("data-terminal")),
        );
    const earlier = await listed();
    await terminals.getByRole("button", { name: "Новый терминал" }).click();
    await expect(choices.getByRole("tab")).toHaveCount(before + 1);
    // A terminal the desktop runs left may be attached already: type only once the panel has
    // switched to the new one and attached it.
    const created = (await listed()).find((id) => !earlier.includes(id));
    await expect(choices.getByRole("tab", { selected: true })).toHaveAttribute(
      "data-terminal",
      created ?? "",
    );
    await expect(
      terminals.getByRole("button", { name: "Отключить" }),
    ).toBeVisible();
    const input = terminals.locator("textarea.xterm-helper-textarea");
    await input.focus();
    await page.keyboard.type("printf 'lan-%s\\n' ade26");
    await page.keyboard.press("Enter");
    await expect(terminals.locator(".xterm-accessibility-tree")).toContainText(
      "lan-ade26",
    );
    await capture(page, info, "terminal-390");

    // A second window of this device with the same token on a demo dataset:
    // it keeps no connection to the core, so only its next load can learn of
    // the revoke.
    const other = await browser.newContext({
      colorScheme: "dark",
      locale: "ru-RU",
      viewport: { width: 390, height: 844 },
    });
    const demo = await other.newPage();
    demo.on("pageerror", (error) => exceptions.push(error.message));
    await demo.goto(url);
    await demo.evaluate(
      (saved) => localStorage.setItem("ade.lan.device.v1", saved),
      token ?? "",
    );
    // ADE-73: the demo data switch is in Настройки, «Для разработчика».
    await demo.goto(
      new URL(
        "/?data=demo&section=settings&settings=developer",
        url,
      ).toString(),
    );
    await expect(
      demo
        .getByRole("group", { name: "Демо-данные" })
        .getByRole("button", { name: "Демо", exact: true }),
    ).toHaveAttribute("aria-pressed", "true");
    expect(exceptions).toEqual([]);
    await note("paired", "ok");

    stage = "refused";
    await waitFor("revoked", 60_000);
    // The live connection ends with `capability_revoked`, and the page goes
    // back to pairing with the reason.
    await expect(page.getByRole("alert")).toContainText(
      "Это устройство отключили в настройках adehq.",
    );
    expect(
      await page.evaluate(() => localStorage.getItem("ade.lan.device.v1")),
    ).toBeNull();
    await capture(page, info, "pairing-revoked-390");
    expect(await helloWith(page, token ?? "")).toMatchObject({
      t: "bye",
      code: "unauthenticated",
    });
    // The demo window asks the core about its token as it loads, before it
    // shows anything, and lands on pairing with the reason.
    await demo.reload();
    await expect(
      demo.getByRole("heading", { name: "adehq в браузере" }),
    ).toBeVisible();
    await expect(demo.getByRole("alert")).toContainText(
      "Это устройство отключили в настройках adehq.",
    );
    expect(
      await demo.evaluate(() => localStorage.getItem("ade.lan.device.v1")),
    ).toBeNull();
    await capture(demo, info, "demo-revoked-390");
    expect(exceptions).toEqual([]);
    await other.close();
    await note("refused", "ok");
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    await note(stage, `fail: ${message.split("\n")[0]}`);
    throw error;
  }
});
