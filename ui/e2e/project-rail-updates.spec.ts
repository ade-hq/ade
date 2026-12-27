import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import {
  addControlCore,
  project,
  publishProject,
  singleId,
  teamId,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nothingWaits } from "./support/waiting-core";

test.use({
  viewport: { width: 1200, height: 900 },
  reducedMotion: "no-preference",
});

test("project updates keep the rail cards and keyboard focus", async ({
  page,
}, info) => {
  const first = project(teamId, "amber", "Amber", "team");
  const neighbor = project(singleId, "zinc", "Zinc", "single");
  const renamed = {
    ...first,
    name: "Amber Tools",
    summary: {
      ...first.summary,
      worktrees: {
        ...first.summary.worktrees,
        total: 4,
        sibling: 2,
        external: 1,
      },
    },
  };
  const setup = nothingWaits();
  setup.waiting.projects = [first, neighbor];
  setup.waiting.terminals = [];
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "en"),
  );
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    roles: [],
    ...setup,
  });
  await page.goto("/");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();

  const rail = page.getByRole("list", { name: en.projects.listLabel });
  const link = (name: string) => rail.getByRole("link", { name, exact: true });
  await expect(rail.getByRole("listitem")).toHaveCount(2);
  await rail.evaluate(async (list) => {
    await Promise.all(
      list
        .getAnimations({ subtree: true })
        .filter(
          (animation) =>
            animation instanceof CSSAnimation &&
            animation.animationName === "appear",
        )
        .map((animation) => animation.finished),
    );
  });
  await link(first.name).focus();
  await expect(link(first.name)).toBeFocused();

  const observed = await rail.evaluateHandle((list, name) => {
    const original = [...list.children];
    const appeared: string[] = [];
    list.addEventListener("animationstart", (event) => {
      const card = event.target;
      if (
        !(event instanceof AnimationEvent) ||
        event.animationName !== "appear" ||
        !(card instanceof HTMLLIElement) ||
        card.parentElement !== list
      )
        return;
      const id =
        card.querySelector<HTMLElement>("[data-project-id]")?.dataset.projectId;
      if (id) appeared.push(id);
    });
    const update = new Promise((resolve) => {
      const observer = new MutationObserver(() => {
        if (!list.textContent?.includes(name)) return;
        observer.disconnect();
        resolve({
          sameCards: [...list.children].map(
            (card, index) => card === original[index],
          ),
          opacity: [...list.children].map(
            (card) => getComputedStyle(card).opacity,
          ),
        });
      });
      observer.observe(list, {
        childList: true,
        characterData: true,
        subtree: true,
      });
    });
    return { update, appeared };
  }, renamed.name);

  await publishProject(page, renamed);
  await expect(link(renamed.name)).toBeVisible();
  expect(await observed.evaluate(({ update }) => update)).toEqual({
    sameCards: [true, true],
    opacity: ["1", "1"],
  });
  await expect(link(renamed.name)).toBeFocused();
  await expect(link(renamed.name).locator(".project-item-figure")).toHaveText([
    "3",
    "0",
  ]);

  const added = project(
    "01a254bc-f780-7056-8056-5eed00000001",
    "nova",
    "Nova",
    "team",
  );
  await publishProject(page, added);
  await expect(link(added.name)).toBeVisible();
  await expect
    .poll(() => observed.evaluate(({ appeared }) => appeared))
    .toEqual([added.id]);
  await expect(link(renamed.name)).toBeFocused();

  for (const width of [390, 1024, 1200, 1440]) {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await shot(page, {
      path: info.outputPath(`project-rail-${width}.png`),
      animations: "disabled",
    });
  }
});
