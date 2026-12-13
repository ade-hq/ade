import { expect, test } from "@playwright/test";
import { modelName } from "../src/clients/model-name";
import { shot } from "./support/core-build";

for (const dataset of ["demo", "worst"]) {
  for (const viewport of [
    { width: 390, height: 844 },
    { width: 1440, height: 900 },
  ]) {
    test(`model ratings with ${dataset} data at ${String(viewport.width)}`, async ({
      page,
    }, info) => {
      await page.setViewportSize(viewport);
      await page.goto(
        `/?data=${dataset}&section=resources&view=models&model_outcomes=1`,
      );
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      const rating = page.getByRole("region", {
        name: "Рейтинг по первому ревью",
      });
      await expect(rating).toBeVisible();
      const table = rating.getByRole("table", {
        name: "Рейтинг по первому ревью",
      });
      const rows = table.locator("[data-rating]");
      await expect(rows.first()).toHaveAttribute("data-rating", "shown");
      await expect(
        rows.filter({ hasText: "Мало задач с ревью" }).first(),
      ).toBeVisible();
      await expect(
        rating.getByRole("combobox", { name: "Тип задач" }),
      ).toHaveAccessibleDescription(
        "Рейтинг сравнивает модели по задачам выбранного типа.",
      );
      const summary = rating.locator(".model-outcomes-summary summary");
      await expect(summary).toContainText("Смешанные 2 · Без модели 1");
      await summary.click();
      await expect(
        rating.getByText(/основную работу нельзя отнести к одной модели/),
      ).toBeVisible();
      await expect(
        rating.getByText(/задачи, для которых модель неизвестна/),
      ).toBeVisible();
      await summary.click();
      await expect(
        page.getByText(
          "≈ означает оценку по ценам API, «от» показывает минимум.",
        ),
      ).toBeVisible();
      if (viewport.width === 1440) {
        const headers = table.getByRole("columnheader");
        await expect(headers).toHaveCount(9);
        await expect(headers).toHaveText([
          "Модель",
          "Принято",
          "С ревью",
          "С первого ревью",
          "Возвращено",
          "Открыто снова",
          "Регрессии",
          "Токенов на задачу",
          /Рейтинг[\s\S]*Доля задач с ревью, принятых с первого раза[\s\S]*От 10 принятых задач/,
        ]);
        await expect(
          page.getByRole("columnheader", {
            name: "Часы с расходом",
            exact: true,
          }),
        ).toHaveAttribute("title", /Каждый час/);
      } else {
        await expect(
          rows.first().getByText("Токенов на задачу", { exact: true }),
        ).toBeVisible();
        await expect(
          rows.first().getByText("Рейтинг", { exact: true }),
        ).toBeVisible();
        await expect(
          rating.getByText(
            /Доля задач с ревью, принятых с первого раза\. От 10/,
          ),
        ).toBeVisible();
        const stacked = await rows.first().evaluate((row) => {
          const name = row.querySelector("th");
          const firstCount = row.querySelector("td");
          return (
            name !== null &&
            firstCount !== null &&
            firstCount.getBoundingClientRect().top >=
              name.getBoundingClientRect().bottom
          );
        });
        expect(stacked).toBe(true);
      }
      if (dataset === "demo") {
        const models: [client: string, id: string][] = [
          ["claude_code", "claude-opus-5-5"],
          ["claude_code", "claude-sonnet-5-5"],
          ["qwen_code", "qwen3-coder-plus"],
        ];
        if (viewport.width === 1440)
          models.push(["claude_code", "opus"], ["antigravity", "gemini-3-pro"]);
        for (const [client, id] of models) {
          const label = modelName(id);
          const name = page.locator(
            `[data-model="${client}:${id}"] .usage-name`,
          );
          await expect(name).toHaveText(label);
          await expect(name).toHaveAttribute(
            "title",
            label === id ? id : `${label}\n${id}`,
          );
        }
      }
      await page.evaluate(() => document.fonts.ready);
      if (dataset === "worst" && viewport.width === 1440) {
        const row = rows.first();
        await expect(row.locator(".model-outcome-score")).toHaveText(
          /^\d+\s*%$/,
        );
        const tokens = row.locator("td .usage-brief");
        await expect(tokens).toHaveAttribute("title", /^\d+(?:\s\d{3})+$/);
        await expect(tokens.locator('[aria-hidden="true"]')).toHaveText(
          /(?:млн|млрд|трлн)$/,
        );
        const tokensFit = await tokens.evaluate((element) => {
          const cell = element.closest("td")?.getBoundingClientRect();
          const text = element.querySelector('[aria-hidden="true"]');
          if (!cell || !text) return false;
          const bounds = text.getBoundingClientRect();
          return (
            text.getClientRects().length === 1 &&
            bounds.left >= cell.left &&
            bounds.right <= cell.right
          );
        });
        expect(tokensFit).toBe(true);
        const layout = await row.evaluate((element) => {
          const name = element.querySelector<HTMLElement>(".usage-name");
          const icon = element.querySelector(".client-mark");
          const score = element.querySelector(".model-outcome-score");
          if (!name || !icon || !score)
            throw new Error("Incomplete rating row");
          const middle = (node: Element) => {
            const { top, height } = node.getBoundingClientRect();
            return top + height / 2;
          };
          return {
            truncated:
              name.scrollWidth > name.clientWidth &&
              getComputedStyle(name).textOverflow === "ellipsis",
            fullNameOnHover: name.title === name.textContent,
            oneLine:
              Math.abs(middle(icon) - middle(name)) < 2 &&
              Math.abs(middle(score) - middle(name)) < 2,
          };
        });
        expect(layout).toEqual({
          truncated: true,
          fullNameOnHover: true,
          oneLine: true,
        });
      }
      const clipped = await rating.evaluate((section) => {
        const viewportWidth = document.documentElement.clientWidth;
        return Array.from(
          section.querySelectorAll(
            ".model-outcome-model, .model-outcome-table",
          ),
        ).some((element) => {
          const box = element.getBoundingClientRect();
          return (
            box.right > viewportWidth ||
            element.scrollWidth > element.clientWidth
          );
        });
      });
      expect(clipped).toBe(false);
      await shot(page, {
        path: info.outputPath(
          `${info.project.name}-${String(viewport.width)}-model-outcomes-${dataset}.png`,
        ),
        fullPage: true,
        animations: "disabled",
      });
    });
  }
}
