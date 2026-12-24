// ADE-450: the task page names a check that stands still and a run that GitHub
// holds for a person, and the overview lists both while only the owner can move
// them. The file sorts first, so a run that stops at its time limit still has
// its frames.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import { addControlCore } from "./support/control-core";
import {
  ciWaits,
  heldTask,
  stalledTask,
  stallUnanswered,
  watchedTask,
} from "./support/waiting-core";

const words = {
  ru: {
    kind: "Проверки ждут вас",
    stalledRow: "проверка не началась, ни автор, ни ПМ не запущены",
    heldRow: "прогон ждёт вашего одобрения",
    stalled: "Проверка gate не началась.",
    running: "Проверки идут.",
    held: "GitHub ждёт вашего одобрения, чтобы запустить deploy.",
    link: "Открыть на GitHub",
  },
  en: {
    kind: "Checks that need you",
    stalledRow:
      "a check has not started, neither the author nor the PM is running",
    heldRow: "a run waits for your approval",
    stalled: "The check gate has not started.",
    running: "Checks are running.",
    held: "GitHub holds deploy until you approve it",
    link: "Open on GitHub",
  },
};

/** The overview of a core with this CI. */
async function openOverview(
  page: Page,
  setup: ReturnType<typeof ciWaits>,
  language: "ru" | "en",
  width: number,
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await page.goto("/?section=overview");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

const row = (page: Page, id: string) => page.locator(`[data-waiting="${id}"]`);

for (const width of [390, 1440])
  for (const language of ["ru", "en"] as const) {
    const text = words[language];
    const at = `${language}-${String(width)}`;

    test(`CI that waits for the owner, ${at}`, async ({ page }, info) => {
      const frame = async (state: string, part?: Locator) => {
        await page.evaluate(async () => {
          await document.fonts.ready;
        });
        // Side by side the pane scrolls on its own, and a frame holds what it shows.
        await part?.evaluate((element) =>
          element.scrollIntoView({ block: "start" }),
        );
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(`ade-450-${state}-${at}.png`),
          animations: "disabled",
          fullPage: true,
        });
      };
      await openOverview(page, ciWaits(), language, width);
      const list = page.locator('.waiting-kind[data-kind="ci"]');
      await expect(list.getByRole("heading")).toContainText(text.kind);
      await expect(list.locator("[data-waiting]")).toHaveCount(2);
      await expect(row(page, stalledTask)).toContainText(text.stalledRow);
      await expect(row(page, heldTask)).toContainText(text.heldRow);
      await expect(page.locator('.waiting-page[aria-busy="true"]')).toHaveCount(
        0,
      );
      // The author of the red task runs and was told of it.
      await expect(row(page, watchedTask)).toHaveCount(0);
      await frame("list");

      for (const [state, id, said, run] of [
        ["stall", stalledTask, text.stalled, 41],
        ["approval", heldTask, text.held, 42],
      ] as const) {
        await row(page, id).getByRole("button").click();
        const standing = page.locator("[data-standing]");
        await expect(standing).toBeVisible();
        await expect(standing).toContainText(said);
        await expect(
          standing.getByRole("link", { name: text.link, exact: true }),
        ).toHaveAttribute(
          "href",
          `https://github.com/example/payments/actions/runs/${String(run)}`,
        );
        const checks = page.locator('[data-part="task-checks"]');
        // A stalled check and "running" would contradict each other.
        if (state === "stall")
          await expect(checks).not.toContainText(text.running);
        await frame(state, checks);
        await expect(standing).toBeInViewport({ ratio: 1 });
        await page.goto("/?section=overview");
      }
    });
  }

test(
  "a stall stays beside the word that GitHub does not answer",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await openOverview(page, stallUnanswered(), "en", 1440);
    await row(page, stalledTask).getByRole("button").click();
    const checks = page.locator('[data-part="task-checks"]');
    await expect(checks.locator("[data-standing]")).toContainText(
      words.en.stalled,
    );
    await expect(
      checks.getByText("GitHub is not answering now.", { exact: true }),
    ).toBeVisible();
  },
);
