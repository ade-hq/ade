// ADE-692: what a return names as not done stands in «Обзор», past the merge,
// until the person has seen the whole list (docs/contracts/strictness.md 6).
import { expect, test } from "@playwright/test";
import { addControlCore, controlRequests } from "./support/control-core";
import { mergedTask, partsLeftOut } from "./support/waiting-core";

test(
  "the parts of a merged task that are not done leave with the press under the whole list",
  { tag: "@chromium" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const setup = partsLeftOut();
    await addControlCore(page, {
      available: true,
      sessions: [],
      consents: [],
      ...setup,
    });
    await page.goto("/?section=overview");
    const kind = page.locator('.waiting-kind[data-kind="notDone"]');
    const row = kind.locator(`[data-waiting="${mergedTask}"]`);
    const seen = row.getByRole("button", { name: "Понятно", exact: true });
    await expect(row).toContainText("Выгрузка найденного в таблицу");
    await expect(row).toContainText("и ещё 2");
    await expect(seen).toHaveCount(0);

    await row.getByRole("button").first().click();
    await expect(row.getByRole("listitem")).toHaveText([
      "Фильтр по валюте: в базе нет индекса, поиск шёл бы около минуты",
      "Печать списка: её нет в макете",
    ]);
    await seen.click();
    await expect(kind).toHaveCount(0);
    // The page reads the approvals and the sessions by itself.
    expect(
      (await controlRequests(page)).filter(({ op }) => !op.endsWith(".list")),
    ).toEqual([
      {
        op: "task.not_done.seen",
        args: {
          task_id: mergedTask,
          at: setup.waiting.tasks[0]?.not_done?.at,
        },
      },
    ]);
  },
);
