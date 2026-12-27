import { test, type Page } from "@playwright/test";
import {
  addControlCore,
  singleProject,
  teamId,
  teamProject,
} from "./support/control-core";
import { addLateAnswers, publishEvent } from "./support/late-answer";

const look = (page: Page, label: string) =>
  page
    .evaluate(() => ({
      cards: [
        ...document.querySelectorAll<HTMLElement>(".project-list > li"),
      ].map((li) => ({
        same: (li as unknown as { seen?: boolean }).seen === true,
        opacity: getComputedStyle(li).opacity,
        plays: li
          .getAnimations()
          .map((one) => `${one.playState}@${String(one.currentTime)}`),
      })),
      focus:
        document.activeElement?.getAttribute("data-project-id") ??
        document.activeElement?.tagName,
      built: (window as unknown as { built?: number }).built,
    }))
    .then((seen) => console.log(`MEASURED ${label}: ${JSON.stringify(seen)}`));

const mark = (page: Page) =>
  page.evaluate(() => {
    for (const li of document.querySelectorAll(".project-list > li"))
      Object.assign(li, { seen: true });
    Object.assign(window, { built: 0 });
    new MutationObserver((changes) => {
      const own = window as unknown as { built: number };
      for (const change of changes)
        for (const node of change.addedNodes)
          if (
            node instanceof HTMLElement &&
            (node.matches(".project-list > li") ||
              node.querySelector(".project-list > li"))
          )
            own.built += 1;
    }).observe(document.body, { childList: true, subtree: true });
  });

async function opens(page: Page) {
  await page.setViewportSize({ width: 1200, height: 844 });
  await addLateAnswers(page);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
  });
  await page.goto(`/?project=${teamId}&tab=agents`);
  await page.locator(".project-list > li").nth(1).waitFor();
}

test("one event of a project", { tag: "@chromium" }, async ({ page }) => {
  await opens(page);
  await page.waitForTimeout(1_000);
  await mark(page);
  await page
    .locator(`.project-item[data-project-id="${singleProject.id}"]`)
    .focus();
  await look(page, "before the event");
  await publishEvent(page, "project.updated", 80, {
    project: {
      ...teamProject,
      summary: { ...teamProject.summary, terminals: { running: 2 } },
    },
  });
  await look(page, "right after it");
  await page.waitForTimeout(100);
  await look(page, "100 ms later");
  await page.waitForTimeout(500);
  await look(page, "600 ms later");
});

test("the clock of the frame", { tag: "@chromium" }, async ({ page }) => {
  await page.clock.install();
  await opens(page);
  await mark(page);
  await look(page, "loaded");
  await page.clock.pauseAt((await page.evaluate(() => Date.now())) + 60_000);
  await look(page, "after the jump of a minute");
  await page.clock.runFor(1_900);
  await look(page, "after 1.9 s");
  await page.clock.runFor(200);
  await look(page, "after 2.1 s");
  await page.screenshot({ path: test.info().outputPath("rail.png") });
  await look(page, "after the shot");
});
