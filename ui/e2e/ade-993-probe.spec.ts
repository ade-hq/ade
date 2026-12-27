import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { shot } from "./support/core-build";

const limits = (page: Page) => page.locator('.ov-grid > [data-block="limits"]');
const rows = (page: Page) => limits(page).locator(".ov-limit:visible");
const toggle = (page: Page) => limits(page).locator(".ov-limit-actions button");

async function scene(
  page: Page,
  installed: boolean,
  name: string,
  width: number,
  lang: string,
) {
  await page.setViewportSize({ width, height: 1800 });
  await page.addInitScript((locale) => {
    localStorage.setItem("ade.ui.language.v1", locale);
  }, lang);
  await page.goto(
    `/?project=demo-lotos&ade993_scene=${name}${installed ? "&ade993_installed" : ""}`,
  );
  await expect(rows(page).first()).toBeVisible();
  await expect(page.locator('.ov-grid > [data-block="deploy"]')).toHaveCount(
    installed ? 0 : 1,
  );
  await page.evaluate(() => document.fonts.ready);
}

function measure(page: Page) {
  return page.locator(".ov-grid").evaluate((grid) => {
    const box = (block: string) =>
      grid
        .querySelector(`[data-block="${block}"] > .ov-card`)
        ?.getBoundingClientRect();
    const ci = box("ci")!;
    const models = box("models")!;
    const expense = box("spend")!;
    const limits = box("limits")!;
    const ciTitle = grid.querySelector('[data-block="ci"] .ov-head h3')!;
    const limitsTitle = grid.querySelector(
      '[data-block="limits"] .ov-head h3',
    )!;
    const titleOffset =
      ciTitle.getBoundingClientRect().top -
      limitsTitle.getBoundingClientRect().top;
    const deploy = box("deploy");
    const beside = (card: DOMRect) =>
      Math.abs(card.left - ci.left) < 1 && card.right < limits.left;
    const heights = () =>
      ["ci", "worktree", "load"].map((block) => box(block)!.height);
    const shared = heights();
    const stripTracks = grid.getAttribute("data-limit-strip-tracks");
    grid.removeAttribute("data-limit-strip-tracks");
    const natural = heights();
    const naturalModelsHeight = box("models")!.height;
    const naturalStrip = box("limits")!.bottom - box("models")!.bottom;
    if (stripTracks !== null)
      grid.setAttribute("data-limit-strip-tracks", stripTracks);
    const last = beside(expense) ? expense : beside(models) ? models : deploy;
    return {
      count: grid.querySelectorAll(".ov-limit:not([hidden])").length,
      paneRem:
        grid.closest(".pane")!.getBoundingClientRect().width /
        Number.parseFloat(getComputedStyle(document.documentElement).fontSize),
      room: grid.querySelector(".ov-limits")?.getAttribute("data-spend-room"),
      naturalStrip,
      naturalModelsHeight,
      titleOffset,
      band: last ? limits.bottom - last.bottom : null,
      added: shared.map((height, index) => height - natural[index]!),
      modelsBeside: beside(models),
      modelsTop: models.top - ci.top,
      modelsHeight: models.height,
      spendBeside: beside(expense),
      spendTop: expense.top - ci.top,
      limitsHeight: limits.height,
    };
  });
}

async function frame(page: Page, info: TestInfo, name: string) {
  const sizes = await measure(page);
  console.log(
    "ADE993_FRAME " +
      JSON.stringify({ name, engine: info.project.name, ...sizes }),
  );
  await shot(page, {
    path: info.outputPath(`${info.project.name}-${name}.png`),
    animations: "disabled",
  });
  return sizes;
}

async function press(page: Page, opened: boolean) {
  const button = toggle(page);
  await button.focus();
  await button.press("Enter");
  await expect(button).toHaveAttribute("aria-expanded", String(opened));
  await expect(button).toBeFocused();
}

function expectShared(sizes: Awaited<ReturnType<typeof measure>>) {
  expect(sizes.modelsHeight).toBe(sizes.naturalModelsHeight);
  expect(Math.abs(sizes.band!), "shared columns end level").toBeLessThanOrEqual(
    1,
  );
  for (const added of sizes.added) {
    expect(
      Math.abs(added - Math.max(sizes.naturalStrip, 0) / 3),
      "each card gets one third",
    ).toBeLessThanOrEqual(1);
  }
}

test("ADE-993 folded strips and late note on the installed page", async ({
  page,
}, info) => {
  const width = 1200;
  await scene(page, true, "two-of-eight", width, "ru");
  await expect(rows(page)).toHaveCount(2);
  const before = await frame(
    page,
    info,
    "installed-ru-1200-two-of-eight-before-note",
  );
  expectShared(before);

  await page.evaluate(() =>
    window.dispatchEvent(new Event("ade993-late-limit-note")),
  );
  await expect(rows(page).getByText(/новых данных нет/)).toBeVisible();
  const after = await frame(
    page,
    info,
    "installed-ru-1200-two-of-eight-after-note",
  );
  expectShared(after);
  expect(after.modelsHeight).toBe(before.modelsHeight);
  expect(after.spendBeside).toBe(before.spendBeside);
  const modelMove = after.modelsTop - before.modelsTop;
  const limitsGrowth = after.limitsHeight - before.limitsHeight;
  console.log(
    "ADE993_LATE_NOTE " +
      JSON.stringify({
        engine: info.project.name,
        width,
        modelMove,
        limitsGrowth,
      }),
  );
  expect(limitsGrowth).toBeGreaterThan(0);
  expect(Math.abs(modelMove - limitsGrowth)).toBeLessThanOrEqual(1);

  await scene(page, true, "three-alone", width, "ru");
  await expect(rows(page)).toHaveCount(3);
  expectShared(await frame(page, info, "installed-ru-1200-three-alone-folded"));
});

for (const [surface, width, lang] of [
  ...["installed", "demo"].flatMap((surface) =>
    [1200, 1440].flatMap((width) =>
      ["ru", "en"].map((lang) => [surface, width, lang] as const),
    ),
  ),
  ["installed", 1024, "ru"],
  ["installed", 390, "ru"],
] as const) {
  const label = `${surface}-${lang}-${width}-two-of-eight`;
  test(`ADE-993 two of eight ${label}`, async ({ page }, info) => {
    await scene(page, surface === "installed", "two-of-eight", width, lang);
    await expect(rows(page)).toHaveCount(2);
    const folded = await frame(page, info, `${label}-folded`);
    if (surface === "installed" && width >= 1024) expectShared(folded);
    await press(page, true);
    await expect(rows(page)).toHaveCount(8);
    const opened = await frame(page, info, `${label}-opened`);
    if (width >= 1200) {
      expect(opened.modelsBeside, "opening puts Models beside the limits").toBe(
        true,
      );
      expect(opened.spendBeside, "opening puts Expense under Models").toBe(
        true,
      );
      expect(opened.modelsTop).toBeLessThan(opened.spendTop);
    }
    await press(page, false);
    await expect(rows(page)).toHaveCount(2);
    const closed = await measure(page);
    expect(closed.modelsBeside).toBe(folded.modelsBeside);
    expect(closed.spendBeside).toBe(folded.spendBeside);
    expect(closed.modelsHeight).toBe(folded.modelsHeight);
  });
}

for (const [width, name] of [
  [1440, "three-alone"],
  [1200, "three-with-idle"],
  [1440, "three-with-idle"],
  [1200, "four-alone"],
  [1440, "four-alone"],
  [1200, "three-notes"],
  [1440, "three-notes"],
] as const) {
  test(`ADE-993 inventory evidence ${name} at ${width}`, async ({
    page,
  }, info) => {
    await scene(page, true, name, width, "ru");
    const folded = await frame(
      page,
      info,
      `installed-ru-${width}-${name}-folded`,
    );
    if (folded.spendBeside) expect(folded.added).toEqual([0, 0, 0]);
    else expectShared(folded);
  });
}
