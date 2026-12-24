// A probe for two frames, never merged (ADE-671): the line of a request that a
// lost connection cut, where the page does not show what became of it. The core
// is the bridge of `control-core.ts`: no real core, client or account.
import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import { breakable, line } from "./support/connection";
import {
  addControlCore,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import {
  addLateAnswers,
  answerIsLate,
  holdAnswers,
} from "./support/late-answer";

for (const [language, strings, name, task] of [
  ["ru", ru, "Верстальщик", "Собрать страницу оплаты по макету."],
  ["en", en, "Layout developer", "Build the checkout page from the mockup."],
] as const)
  test.describe(`a cut start, ${language}-390`, () => {
    test.use({ viewport: { width: 390, height: 844 } });

    test("the form keeps the line after the connection is back", async ({
      page,
      browserName,
    }, info) => {
      test.skip(browserName !== "chromium", "one engine draws the frames");
      await addLateAnswers(page);
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await addControlCore(page, {
        available: true,
        approvals: [],
        sessions: [],
        consents: [],
        ownerPages: true,
        launches: ["started"],
        terminals: terminals.filter(({ id }) => id === workerTerminal),
      });
      await page.addInitScript(breakable);
      await page.goto(`/?project=${teamId}&tab=agents`);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();

      const text = strings.team.roleForm;
      const panel = page.locator('[role="tabpanel"]:visible');
      await panel
        .getByRole("button", { name: text.title, exact: true })
        .click();
      const form = panel.getByRole("form", { name: text.title });
      await form.getByRole("textbox", { name: text.name }).fill(name);
      await form.getByLabel(text.instruction, { exact: true }).fill(task);
      const start = form.locator('button[type="submit"]');
      await expect(start).toBeEnabled();

      await holdAnswers(page, "agent.start");
      await start.click();
      await answerIsLate(page);
      // A connection that cannot be opened again is said by the red strip.
      const lost = page.locator('[data-core="failed"]');
      const said = panel.getByText(String(strings.core.errors.request_cut));
      await line(page, false);
      await expect(lost).toBeVisible({ timeout: 10_000 });
      await expect(said).toBeVisible();
      // One step, so no try of the page's own takes the button away before it.
      await page.evaluate(() => {
        (window as unknown as { ADE_LINE: (on: boolean) => void }).ADE_LINE(
          true,
        );
        document
          .querySelector<HTMLButtonElement>('[data-core="failed"] button')
          ?.click();
      });
      await expect(lost).toHaveCount(0, { timeout: 10_000 });

      await expect(said).toBeVisible();
      await expect(start).toBeEnabled();
      await said.evaluate((element) =>
        element.scrollIntoView({ block: "center", behavior: "instant" }),
      );
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(page, {
        path: info.outputPath(`ade-671-cut-start-${language}-390.png`),
        animations: "disabled",
      });
    });
  });
