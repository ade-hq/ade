// ADE-167 (CT-7): approvals on a real core that offers role control, started
// by ui/e2e-phone/core.mjs in a delegated scope of the runner's systemd user
// manager. Two runs of `ade session open` outside any role tab each wait for
// the owner, for `cli_write` and `cli_session` both (control.md 5.1; all that
// apply, 5.2). On the paired phone the owner approves one in «Ждёт вас» and
// denies the other; the first run opens its session and exits 0, the second
// ends with exit 6 and `approval_invalid` (7.2). Screens at 390 and 1440 px.
import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type APIRequestContext,
  type Page,
} from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  projectName: string;
};

test.use({ locale: "ru-RU" });
test.describe.configure({ timeout: 90_000 });

async function ask(request: APIRequestContext, name: string) {
  const asked = await request.post("/_phone-e2e/control/ask", {
    data: { name },
  });
  expect(asked.ok(), `ade session open ${name} waits for the owner`).toBe(true);
}

async function outcome(request: APIRequestContext, name: string) {
  const ended = await request.post("/_phone-e2e/control/outcome", {
    data: { name },
  });
  expect(ended.ok()).toBe(true);
  return (await ended.json()) as { code: number | null; output: string };
}

/** Pairs anew and opens the fixture project. */
async function openProject(page: Page, request: APIRequestContext) {
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const { link } = (await offer.json()) as { link: string };
  await page.goto(link);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 20_000 });
}

for (const [width, height] of [
  [390, 844],
  [1440, 900],
] as const) {
  test(`the owner approves one request and denies another at ${width}px`, async ({
    page,
    request,
  }, info) => {
    const approved = `approve-${width}`;
    const denied = `deny-${width}`;
    await ask(request, approved);
    await ask(request, denied);

    await page.setViewportSize({ width, height });
    await openProject(page, request);
    const card = page.getByRole("region", { name: "Ждёт вас" });
    const items = card.locator(".approval");
    await expect(items).toHaveCount(2, { timeout: 20_000 });
    const item = (name: string) =>
      items.filter({ has: page.getByText(name, { exact: true }) });

    await item(approved).locator(".approval-row").click();
    // «Почему спрашивает» names both reasons in one sentence.
    await expect(item(approved)).toContainText(
      "Запрос из командной строки без сеанса, доступ из командной строки на неделю",
    );
    await page.evaluate(() => document.fonts.ready);
    await card.screenshot({
      path: info.outputPath(`control-real-core-${width}.png`),
      animations: "disabled",
    });
    await item(approved).getByRole("button", { name: "Разрешить" }).click();
    await expect(item(approved)).toHaveCount(0);

    await item(denied).locator(".approval-row").click();
    await item(denied).getByRole("button", { name: "Отклонить" }).click();
    await expect(items).toHaveCount(0);

    const opened = await outcome(request, approved);
    expect(opened.code, opened.output).toBe(0);
    expect(opened.output).toContain(approved);
    const refused = await outcome(request, denied);
    expect(refused.code, refused.output).toBe(6);
    expect(refused.output).toContain("denied");
  });
}
