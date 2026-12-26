import { expect, test } from "@playwright/test";
import { addControlCore, teamId, workerTerminal } from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  releaseAnswers,
} from "./support/late-answer";

test.use({ viewport: { width: 390, height: 844 } });

test("@webkit the next permission menu releases space after a settled answer without a hint", async ({
  page,
}) => {
  const op = "agent.client_prompts";
  await addLateAnswers(page, op);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const header = page.locator(".project-terminals .role-tab-header");
  const more = "Ещё действия";
  const toggle = header.getByRole("button", { name: more, exact: true });
  const menu = header.getByRole("group", { name: more, exact: true });
  const choice = menu.getByRole("button", {
    name: "Доступ к компьютеру",
    exact: true,
  });
  const row = menu.locator(".role-tab-action").filter({
    has: page.getByRole("button", { name: "Доступ к компьютеру", exact: true }),
  });
  const height = () =>
    row.evaluate((element) => element.getBoundingClientRect().height);

  await toggle.click();
  await answerIsLate(page);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  const pendingHeight = await height();
  const defaultDescription = await choice.getAttribute("aria-describedby");
  expect(defaultDescription).toBeTruthy();
  await answerWith(page, op, { prompts: "does_not_ask" });
  await releaseAnswers(page);
  await expect(choice).toHaveAccessibleDescription(/разрешений/);
  await answerWith(page, op, { prompts: "asks" });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(choice).toHaveAccessibleDescription(/^Как у (клиента|агента)$/);
  expect(await height()).toBe(pendingHeight);

  await toggle.click();
  await expect(menu).toBeHidden();
  await toggle.click();
  await expect.poll(height).toBeLessThan(pendingHeight);
});
