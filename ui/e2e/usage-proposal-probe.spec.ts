import { expect, test } from "@playwright/test";
import { shot } from "./support/core-build";

const labels = ["claude-1", "claude-2", "claude-6", "claude-3"];

test("compose Limits proposal frames from demo views", async ({
  page,
  context,
}, info) => {
  const source = await context.newPage();
  await source.setViewportSize({ width: 1440, height: 900 });
  await context.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const pastMonth = await source.evaluate(() => {
    const now = new Date();
    const previous = new Date(
      Date.UTC(now.getFullYear(), now.getMonth() - 1, 1),
    );
    return previous.toISOString().slice(0, 7);
  });

  async function readAmounts(period: string) {
    await source.goto(`/?section=resources&by=account&period=${period}`);
    const table = source.locator(".usage-spend-table");
    await expect(
      table.locator('[data-row="account:demo-account-claude-1"]'),
    ).toBeVisible();
    return table.locator("tbody tr[data-row]").evaluateAll((rows) =>
      rows.map((row) => ({
        id: row.getAttribute("data-row"),
        tokens: row.querySelector("td")?.textContent ?? "",
        price: row.querySelector("[data-price]")?.textContent ?? "",
      })),
    );
  }

  await source.goto("/?section=limits");
  const accounts = [];
  for (const label of labels) {
    const id = `demo-account-${label}`;
    const row = source.locator(`tr[data-account="${id}"]`);
    const button = row.locator("button[data-usage-row]");
    await expect(row).toBeVisible();
    const detail = row.locator("xpath=following-sibling::tr[1]");
    const expandable = (await button.count()) === 1;
    if (expandable) {
      await button.click();
      await expect(detail).toHaveClass("usage-detail-line");
    }
    accounts.push({
      id,
      label,
      stale: (await row.getAttribute("data-state")) === "stale",
      status: await row.evaluate(
        (element) =>
          element.querySelector("td[colspan]")?.textContent?.trim() ?? "",
      ),
      windows: expandable
        ? await detail.locator(".usage-windows > li").evaluateAll((nodes) =>
            nodes.map((node) => ({
              name:
                node.querySelector(".usage-window-name")?.textContent?.trim() ??
                "",
              value: node.querySelector(".usage-window-value")?.outerHTML ?? "",
              reset:
                node.querySelector(".usage-window-text")?.textContent?.trim() ??
                "",
              forecast: node.querySelector(".usage-forecast")?.outerHTML ?? "",
            })),
          )
        : [],
    });
  }
  expect(
    accounts.some((account) =>
      account.windows.some((window) => window.forecast),
    ),
  ).toBe(true);
  const weekAmounts = await readAmounts("7d");
  const monthAmounts = await readAmounts(pastMonth);
  expect(weekAmounts).not.toEqual(monthAmounts);
  expect(
    weekAmounts.some(({ id }) => id === "account:demo-account-claude-3"),
  ).toBe(false);
  await source.close();

  for (const width of [390, 800, 1200]) {
    const historical = width === 800;
    const period = historical ? pastMonth : "7d";
    const amounts = historical ? monthAmounts : weekAmounts;
    const rows = accounts.map((account) => ({
      ...account,
      amount: amounts.find(({ id }) => id === `account:${account.id}`),
    }));
    await page.setViewportSize({ width, height: 1600 });
    await page.goto(`/?section=resources&by=matrix&period=${period}`);
    const matrix = page.locator(".usage-matrix");
    await expect(matrix.locator("tfoot")).toBeVisible();
    await expect(matrix.locator(".usage-matrix-scroll")).toHaveJSProperty(
      "scrollLeft",
      0,
    );
    const matrixHtml = await matrix.evaluate((element) => element.outerHTML);
    const periodsHtml = await page
      .locator(".usage-spend-periods")
      .evaluate((element) => element.outerHTML);
    const coverageHtml = historical
      ? await page
          .locator(".usage-month-coverage")
          .evaluate((element) => element.outerHTML)
      : "";
    await page.goto(`/?section=limits&period=${period}`);
    await expect(page.locator(".usage [data-account]").first()).toBeVisible();
    await page.addStyleTag({
      content: `
        .proposal-section { display: grid; gap: var(--space-2); min-width: 0; margin-block: var(--space-3); }
        .proposal-section h3 { font-size: var(--text-md); }
        .proposal-accounts th, .proposal-accounts td { padding-block: var(--space-3); vertical-align: top; overflow-wrap: normal; }
        .proposal-accounts thead th:nth-child(1) { width: 18%; }
        .proposal-accounts thead th:nth-child(2) { width: 20%; }
        .proposal-accounts thead th:nth-child(4) { width: 20%; }
        .proposal-accounts td > span { display: block; }
        .proposal-accounts tbody th { font-weight: 600; }
        .proposal-accounts .usage-window-value { max-inline-size: 13rem; }
        .proposal-accounts .usage-forecast { margin-block-start: 0.125rem; }
        .proposal-accounts .proposal-window > strong { display: block; }
        .proposal-accounts .proposal-window + .proposal-window { margin-block-start: 0.375rem; }
        @media (max-width: 50rem) {
          .proposal-accounts, .proposal-accounts tbody { display: block; }
          .proposal-accounts thead { position: absolute; inline-size: 1px; block-size: 1px; overflow: hidden; clip-path: inset(50%); }
          .proposal-accounts tr { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); row-gap: 0.25rem; padding: var(--space-3) 0; border-block-end: 1px solid var(--glass-edge); }
          .proposal-accounts :is(th, td) { border: 0; padding: 0; }
          .proposal-accounts .proposal-spend { text-align: end; }
          .proposal-accounts .proposal-windows, .proposal-accounts .proposal-notes { grid-column: 1 / -1; }
          .proposal-accounts .proposal-notes:empty { display: none; }
          .proposal-accounts .proposal-windows { display: grid; gap: var(--space-2); grid-template-columns: repeat(auto-fit, minmax(min(100%, 15rem), 1fr)); }
          .proposal-accounts .proposal-window + .proposal-window { margin-block-start: 0; }
        }
      `,
    });
    await page.evaluate(
      ({ rows, matrixHtml, periodsHtml, coverageHtml }) => {
        const root = document.querySelector(".usage")!;
        const head = root.querySelector(".usage-head")!;
        const parse = (html: string) => {
          const template = document.createElement("template");
          template.innerHTML = html;
          return template.content;
        };
        const text = (tag: string, content: string, className = "") => {
          const node = document.createElement(tag);
          node.textContent = content;
          if (className) node.className = className;
          return node;
        };
        const hint = text(
          "p",
          "В расходе учитывается только работа через adehq.",
          "muted",
        );
        const accountSection = text("section", "", "proposal-section");
        const table = document.createElement("table");
        table.className = "usage-table proposal-accounts";
        table.setAttribute("aria-label", "Аккаунты");
        const headers = table.createTHead().insertRow();
        for (const name of [
          "Аккаунт",
          "Расход за период",
          "Текущие окна и прогноз",
          "Примечания",
        ]) {
          const header = text("th", name);
          header.setAttribute("scope", "col");
          headers.append(header);
        }
        const body = table.createTBody();
        for (const account of rows) {
          const row = body.insertRow();
          const name = text("th", account.label);
          name.setAttribute("scope", "row");
          row.append(name);
          const spend = row.insertCell();
          spend.className = "proposal-spend";
          if (account.amount) {
            const price = account.amount.price
              .split(", без цены ", 1)[0]!
              .replace(/^не меньше /, "от ");
            spend.append(
              text("span", `${account.amount.tokens} токенов`),
              text(
                "span",
                price === "нет цены" ? price : `${price} по ценам API`,
                "muted",
              ),
            );
          } else {
            spend.append(text("span", "Расход не записан", "muted"));
          }
          const windows = row.insertCell();
          windows.className = "proposal-windows";
          if (!account.windows.length)
            windows.append(text("span", "Окон нет", "muted"));
          for (const window of account.windows) {
            const item = text("div", "", "proposal-window");
            item.append(text("strong", window.name));
            item.insertAdjacentHTML("beforeend", window.value);
            if (window.reset)
              item.append(text("span", window.reset, "usage-window-text"));
            item.insertAdjacentHTML("beforeend", window.forecast);
            windows.append(item);
          }
          const notes = row.insertCell();
          notes.className = "proposal-notes muted";
          notes.textContent = account.stale
            ? "Показано последнее чтение. Данные устарели."
            : (account.status ?? "");
        }
        accountSection.append(text("h3", "Аккаунты"));
        if (coverageHtml) {
          accountSection.append(
            text("p", "Окна и прогноз по последним показаниям.", "muted"),
          );
        }
        accountSection.append(table);
        const projects = text("section", "", "proposal-section");
        projects.append(text("h3", "Проекты по аккаунтам"), parse(matrixHtml));
        root.replaceChildren(
          head,
          parse(periodsHtml),
          hint,
          parse(coverageHtml),
          accountSection,
          projects,
        );
      },
      { rows, matrixHtml, periodsHtml, coverageHtml },
    );

    await expect(
      page.locator(".usage-spend-periods .usage-choice button"),
    ).toHaveCount(4);
    await expect(page.locator(".proposal-accounts tbody tr")).toHaveCount(
      labels.length,
    );
    await expect(
      page.locator(".proposal-accounts [data-forecast]").first(),
    ).toBeVisible();
    await expect(page.locator(".usage-matrix tfoot")).toBeVisible();
    await expect(
      page
        .locator(".proposal-spend")
        .filter({ hasText: "Расход не записан" })
        .first(),
    ).toBeVisible();
    if (historical) {
      await expect(page.getByRole("combobox", { name: "Месяц" })).toBeVisible();
      await expect(page.locator(".usage-month-coverage")).toBeVisible();
    }
    await page.evaluate(() => document.fonts.ready);
    const box = (await page.locator(".usage").boundingBox())!;
    const height = Math.ceil(box.y + box.height + 24);
    await page.setViewportSize({ width, height });
    await shot(page, {
      path: info.outputPath(`limits-${width}.png`),
      animations: "disabled",
    });
  }
});
