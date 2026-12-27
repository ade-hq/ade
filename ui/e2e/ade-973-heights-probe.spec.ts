import { test } from "@playwright/test";

const widths = [1024, 1200, 1400, 1440];
const values = [3, 4, 5];
const px = (n: number) => n.toFixed(2);

test("ADE-973 measure the folded Overview columns", async ({
  browser,
}, info) => {
  test.setTimeout(180_000);
  console.log(
    "| Engine | Language | Viewport px | Working | Idle | Pane rem | Natural limits px | Left without Expense px | Left with closed Expense px | spendRoom | Actually packed | Resets |",
  );
  console.log(
    "| --- | --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | --- | --- | --- |",
  );
  for (const locale of ["ru", "en"]) {
    for (const width of locale === "ru" ? widths : [1200]) {
      for (const working of values) {
        for (const idle of [false, true]) {
          const page = await browser.newPage({
            viewport: { width, height: 1100 },
          });
          const columns = [
            info.project.name,
            locale,
            width,
            working,
            idle ? "yes" : "no",
          ];
          try {
            await page.addInitScript(
              (language) =>
                localStorage.setItem("ade.ui.language.v1", language),
              locale,
            );
            const query = new URLSearchParams({
              project: "demo-lotos",
              ade973_height_working: String(working),
              ade973_height_idle: idle ? "1" : "0",
            });
            await page.goto(`/?${query}`);
            await page.locator(".ov-spend a").waitFor({ timeout: 5000 });
            await page.evaluate(() => document.fonts.ready);
            const measurement = await page.locator(".ov-grid").evaluate(
              (grid, scene) => {
                const cell = (id: string) =>
                  grid.querySelector<HTMLElement>(
                    `:scope > .ov-cell[data-block="${id}"]`,
                  );
                const card = (id: string) =>
                  cell(id)?.querySelector<HTMLElement>(":scope > .ov-card");
                const pane = grid.closest(".pane");
                const limitsCell = cell("limits");
                const limits = card("limits");
                const ci = card("ci");
                const models = card("models");
                const expense = card("spend");
                if (
                  !pane ||
                  !limitsCell ||
                  !limits ||
                  !ci ||
                  !models ||
                  !expense
                )
                  return { unavailable: "Overview cards missing" };

                const visibleRows = Array.from(
                  limits.querySelectorAll(".ov-limit:not([hidden])"),
                );
                const allRows = limits.querySelectorAll(".ov-limit").length;
                const hasToggle = Boolean(
                  limits.querySelector(".ov-limit-actions .ov-show-all"),
                );
                const resets = visibleRows.flatMap((row) =>
                  Array.from(
                    row.querySelectorAll(".ov-limit-ring:has(.ov-limit-reset)"),
                  ),
                );
                if (
                  visibleRows.length !== scene.working ||
                  allRows !== scene.working + Number(scene.idle) ||
                  hasToggle !== scene.idle ||
                  resets.length !== 2 * scene.working
                )
                  return {
                    unavailable: `fixture rendered ${visibleRows.length}/${allRows} rows, ${resets.length} reset labels, toggle ${hasToggle}`,
                  };

                const limitHeight = () => limits.getBoundingClientRect().height;
                const leftHeight = (last: HTMLElement) =>
                  last.getBoundingClientRect().bottom -
                  ci.getBoundingClientRect().top;
                const sameColumn = (
                  first: HTMLElement,
                  second: HTMLElement,
                ) => {
                  const a = first.getBoundingClientRect();
                  const b = second.getBoundingClientRect();
                  return (
                    Math.abs(a.x - b.x) < 1 && Math.abs(a.width - b.width) < 1
                  );
                };
                limitsCell.style.alignSelf = "start";
                const paneRem =
                  pane.getBoundingClientRect().width /
                  Number.parseFloat(
                    getComputedStyle(document.documentElement).fontSize,
                  );
                const natural = limitHeight();
                const room = limits.getAttribute("data-spend-room");
                const packed = sameColumn(ci, expense);
                const resetPositions = new Set(
                  resets.map((ring) =>
                    getComputedStyle(ring).gridTemplateAreas.includes(
                      '"reset reset"',
                    )
                      ? "under"
                      : "beside",
                  ),
                );
                if (!sameColumn(ci, models))
                  return { unavailable: "Models is outside the left column" };

                // Measure both closed layouts using the product's grid rules.
                limits.removeAttribute("data-spend-room");
                const withoutExpense = leftHeight(models);
                limits.setAttribute("data-spend-room", "wide");
                const withExpense = sameColumn(ci, expense)
                  ? leftHeight(expense)
                  : null;

                return {
                  paneRem,
                  natural,
                  withoutExpense,
                  withExpense,
                  room,
                  packed,
                  resets: [...resetPositions].join(" / "),
                };
              },
              { working, idle },
            );
            if ("unavailable" in measurement) {
              columns.push(
                "—",
                "—",
                "—",
                "—",
                "—",
                "—",
                `unavailable: ${measurement.unavailable}`,
              );
            } else {
              columns.push(
                px(measurement.paneRem),
                px(measurement.natural),
                px(measurement.withoutExpense),
                measurement.withExpense === null
                  ? "unavailable"
                  : px(measurement.withExpense),
                measurement.room ?? "none",
                measurement.packed ? "yes" : "no",
                measurement.resets,
              );
            }
          } catch (error) {
            const message = String(error)
              .replace(/\n.*/s, "")
              .replaceAll("|", "/");
            columns.push(
              "—",
              "—",
              "—",
              "—",
              "—",
              "—",
              `unavailable: ${message}`,
            );
          } finally {
            await page.close();
          }
          console.log(`| ${columns.join(" | ")} |`);
        }
      }
    }
  }
});
