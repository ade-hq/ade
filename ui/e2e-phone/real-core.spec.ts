import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  offer: string;
  projectName: string;
};

test("the time of 30 folders", async ({ page }) => {
  test.setTimeout(180_000);
  await page.setViewportSize({ width: 1200, height: 900 });
  await page.goto(fixture.offer);
  const project = page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) });
  await expect(project).toBeVisible({ timeout: 30_000 });
  await project.click();
  const tab = page.locator('[id$="-tab-worktree"]');
  await expect(tab).toBeVisible({ timeout: 20_000 });
  for (let round = 1; round <= 3; round += 1) {
    if (round > 1) {
      await page.reload();
      await expect(tab).toBeVisible({ timeout: 30_000 });
    }
    const other = page.locator('[id$="-tab-tasks"]');
    await other.click();
    await page.waitForTimeout(2_000);
    const seen = await page.evaluate(async () => {
      const start = performance.now();
      const at: Record<string, number> = {};
      document.querySelector<HTMLElement>('[id$="-tab-worktree"]')!.click();
      const said = () =>
        [...document.querySelectorAll(".wt-row-unsaved")]
          .map((each) => (each.textContent ?? "").trim())
          .filter(Boolean);
      while (performance.now() - start < 60_000) {
        const rows = document.querySelectorAll(".wt-row").length;
        const count = said().length;
        const now = Math.round(performance.now() - start);
        if (rows > 0) at.rows ??= now;
        if (rows >= 30) at.rows30 ??= now;
        if (count >= 1) at.first ??= now;
        if (count >= 15) at.half ??= now;
        if (
          [...document.querySelectorAll(".wt-row-why")].every((each) =>
            (each.textContent ?? "").trim(),
          )
        )
          at.reasons ??= now;
        if (count >= 30) {
          at.all = now;
          if (at.reasons !== undefined) break;
        }
        await new Promise((go) => requestAnimationFrame(go));
      }
      return {
        at,
        rows: document.querySelectorAll(".wt-row").length,
        said: said().sort().join(" | "),
      };
    });
    console.log(`TIME ${JSON.stringify({ round, ...seen })}`);
    expect(seen.rows).toBe(30);
    expect(seen.at.all).toBeDefined();
    expect(seen.said).not.toContain("not read");
  }
  await page.screenshot({ path: "artifacts/phone/thirty.png" });
  // A phone: the row in the middle is pressed as soon as it is there.
  await page.setViewportSize({ width: 390, height: 844 });
  for (let round = 1; round <= 3; round += 1) {
    await page.reload();
    await expect(tab).toBeAttached({ timeout: 30_000 });
    await page
      .locator('[id$="-tab-tasks"]')
      .evaluate((each: HTMLElement) => each.click());
    await page.waitForTimeout(2_000);
    const seen = await page.evaluate(async () => {
      const start = performance.now();
      const time = () => Math.round(performance.now() - start);
      const next = () => new Promise((go) => requestAnimationFrame(go));
      document.querySelector<HTMLElement>('[id$="-tab-worktree"]')!.click();
      const all = () => [...document.querySelectorAll<HTMLElement>(".wt-row")];
      while (all().length < 30 && time() < 30_000) await next();
      const rows = time();
      const row = all()[15]!;
      row.scrollIntoView({ block: "center" });
      await next();
      const heights = () =>
        all()
          .map((each) => each.offsetHeight)
          .join(" ");
      const before = {
        top: row.getBoundingClientRect().top,
        heights: heights(),
      };
      const reasonsAlready = [
        ...document.querySelectorAll(".wt-row-why"),
      ].filter((each) => (each.textContent ?? "").trim()).length;
      row.click();
      const moves: string[] = [];
      let last = before.top;
      let reasons: number | undefined;
      while (time() < rows + 8_000) {
        await next();
        const top = row.getBoundingClientRect().top;
        if (Math.abs(top - last) > 0.5)
          moves.push(`${String(time())}ms ${String(Math.round(top - last))}px`);
        last = top;
        if (
          [...document.querySelectorAll(".wt-row-why")].every((each) =>
            (each.textContent ?? "").trim(),
          )
        )
          reasons ??= time();
      }
      return {
        rows,
        reasonsAlready,
        reasons,
        moves,
        before: before.heights,
        after: heights(),
        why: [
          ...new Set(
            [...document.querySelectorAll(".wt-row-why")].map(
              (each) => each.textContent,
            ),
          ),
        ].join(" | "),
      };
    });
    console.log(`PHONE ${JSON.stringify({ round, ...seen })}`);
  }
  await page.screenshot({ path: "artifacts/phone/thirty-390.png" });
});
