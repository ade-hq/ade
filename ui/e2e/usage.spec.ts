// ADE-133 (S4-L3): «Лимиты», «Ресурсы» and the three overview cards on them
// (docs/contracts/usage.md 6). The first part draws the demo and worst-case
// data of the built page: the phone's first screen, every fold, every state
// and its text, no number where the wire has none. The second part counts what
// the views ask a core for; that core is a bridge in the page, so no real
// core, client or account is involved. The same views on a real core are in
// desktop/real-core.js.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_account_plan_result,
  Common_AdapterRole,
  Common_Project,
  Common_Terminal,
  Common_usage_limits_result,
  Common_usage_models_result,
  Common_usage_spend_result,
  Common_UsageLimitWindow,
  Common_UsageLimitsProject,
  Common_UsageMatrixAmount,
  Common_UsageMatrixColumn,
  Common_UsageNoneWhy,
} from "../src/ipc/wire.generated";
import { calendarMonths } from "../src/usage/address";

const sizes = [
  { width: 390, height: 844 },
  { width: 1440, height: 900 },
] as const;

const gateway = "worst-payments-gateway";

async function open(page: Page, query: string) {
  await page.goto(`/?${query}`);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await expect(page.locator(".usage")).toBeVisible();
}

async function capture(page: Page, info: TestInfo, name: string) {
  await page.evaluate(async () => {
    await document.fonts.ready;
    // In a full page shot the sticky bar covers rows unless it is at the top.
    window.scrollTo(0, 0);
  });
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(
      `${info.project.name}-${String(width)}-usage-${name}.png`,
    ),
    fullPage: true,
    animations: "disabled",
  });
}

/** One screen of the page with `target` at its end; the wide page scrolls inside
 * the shell, so a full page shot of it stops at the first screen. */
async function captureAt(target: Locator, info: TestInfo, name: string) {
  const page = target.page();
  await page.evaluate(() => document.fonts.ready);
  await target.evaluate((element) => element.scrollIntoView({ block: "end" }));
  await expectColumns(page);
  const width = page.viewportSize()?.width ?? 0;
  await shot(page, {
    path: info.outputPath(
      `${info.project.name}-${String(width)}-usage-${name}.png`,
    ),
    animations: "disabled",
  });
}

const fold = (page: Page, name: string) =>
  page.locator(`[data-fold="${name}"]`).first();
const accountRow = (page: Page, label: string) =>
  page.locator(`[data-account="demo-account-${label}"]`);
const opener = (row: Locator) => row.locator("[data-usage-row]").first();
const spendRows = (page: Page) =>
  page.locator(".usage-list > ul > [data-row], tbody > [data-row]");
const pressed = (page: Page, group: string) =>
  page
    .getByRole("group", { name: group, exact: true })
    .locator('[aria-pressed="true"]');

/** The part of each closed row's name that is on screen, without its «…». */
const visibleNames = (page: Page) =>
  page
    .locator(
      ".usage-item > .usage-row .usage-name, .limits-mobile-row .usage-name",
    )
    .evaluateAll((names) =>
      names.map((name) => {
        const { right } = name.getBoundingClientRect();
        const cut = name.scrollWidth > name.clientWidth;
        // «…» is no wider than the letters are high.
        const edge =
          right -
          (cut ? Number.parseFloat(getComputedStyle(name).fontSize) : 0);
        const text = document.createTreeWalker(
          name.querySelector(".usage-cut") ?? name,
          NodeFilter.SHOW_TEXT,
        );
        let said = "";
        for (let node = text.nextNode(); node; node = text.nextNode())
          for (let at = 0; at < (node as Text).data.length; at++) {
            const letter = document.createRange();
            letter.setStart(node, at);
            letter.setEnd(node, at + 1);
            if (letter.getBoundingClientRect().right <= edge + 0.5)
              said += (node as Text).data[at] ?? "";
          }
        return said;
      }),
    );

/** Every price on screen that is cut or leaves the page, by its text. */
const cutPrices = (page: Page) =>
  page.locator("[data-price]").evaluateAll((prices) =>
    prices
      .filter((price) => price.getClientRects().length > 0)
      .filter((price) => {
        const { left, right } = price.getBoundingClientRect();
        return (
          price.scrollWidth > price.clientWidth ||
          left < 0 ||
          right > document.documentElement.clientWidth
        );
      })
      .map((price) => price.textContent),
  );

/** A phone's row is one line. Spend names the price source in the legend. */
async function expectPriceLines(page: Page) {
  const spend = (await page.locator('.usage[data-usage="spend"]').count()) > 0;
  const rows = await page.locator(".usage-spend").evaluateAll((items) =>
    items.map((item) => {
      const price = item.querySelector("[data-price]");
      const middles = [".usage-name", "[data-price]"].map((part) => {
        const box = item.querySelector(part)?.getBoundingClientRect();
        return box ? (box.top + box.bottom) / 2 : Number.NaN;
      });
      return {
        price: price?.querySelector("[aria-hidden]")?.textContent ?? "",
        apart: Math.abs((middles[0] ?? 0) - (middles[1] ?? 0)),
      };
    }),
  );
  expect(rows.length).toBeGreaterThan(0);
  for (const { price, apart } of rows) {
    expect(price).toMatch(
      spend ? /^((≈|от|≥) .*\$|нет цены)$/ : /^((≈|от|≥) .*\$ API|нет цены)$/,
    );
    expect(apart).toBeLessThan(4);
  }
}

/** The closed summary shows a total and one line of complete model names. */
async function expectSpendSummary(
  summary: Locator,
  total: string,
  names: readonly string[],
  minimum: number,
  locale: "ru" | "en",
) {
  await expect(summary.locator(".ov-spend-token-total")).toHaveText(total);
  const preview = summary.locator(".ov-spend-model-preview");
  const allowed: string[] = [];
  for (let shown = minimum; shown <= names.length; shown++) {
    const parts = names.slice(0, shown);
    const remaining = names.length - shown;
    if (remaining > 0)
      parts.push(locale === "ru" ? `ещё ${remaining}` : `${remaining} more`);
    allowed.push(parts.join(" · "));
  }
  await expect(async () => {
    expect(allowed).toContain(await preview.innerText());
  }).toPass({ timeout: 5_000 });
  await expectWholeForecastWords(summary);
  expect(
    await preview.evaluate((line) => {
      const label = line.lastElementChild!;
      const range = document.createRange();
      range.selectNodeContents(label);
      return range.getClientRects().length;
    }),
  ).toBe(1);
  expect(
    await summary.evaluate((line) => line.scrollWidth > line.clientWidth),
  ).toBe(false);
}

test.describe("the phone's first screen with the worst case set", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  for (const { name, query, rows } of [
    { name: "limits", query: "section=limits", rows: "[data-account]" },
    {
      name: "limits-scope",
      query: `section=limits&scope=${gateway}`,
      rows: "[data-account]",
    },
    ...["project", "account", "model", "role"].map((by) => ({
      name: `spend-${by}`,
      query: `section=resources&by=${by}`,
      rows: "[data-row]",
    })),
    {
      name: "spend-scope",
      query: `section=resources&scope=${gateway}&by=account`,
      rows: "[data-row]",
    },
    {
      name: "models",
      query: "section=resources&view=models",
      rows: "[data-model]",
    },
    {
      name: "models-scope",
      query: `section=resources&view=models&scope=${gateway}`,
      rows: "[data-model]",
    },
  ])
    test(`${name} needs no scroll`, async ({ page }, info) => {
      await open(page, `${query}&data=worst`);
      await expect(page.locator(rows)).toHaveCount(5);
      await capture(page, info, `first-${name}`);
      const names = await visibleNames(page);
      expect(names).toHaveLength(5);
      expect(new Set(names).size, names.join(" | ")).toBe(5);
      expect(await cutPrices(page)).toEqual([]);
      if (!name.startsWith("limits")) await expectPriceLines(page);
      const size = await page.evaluate(() => {
        const element = document.scrollingElement as Element;
        return {
          scroll: element.scrollHeight,
          client: element.clientHeight,
          across: element.scrollWidth,
        };
      });
      console.log(`${info.project.name} ${name} ${JSON.stringify(size)}`);
      if (name.startsWith("limits")) {
        for (const row of (await page.locator(rows).all()).slice(0, 3)) {
          await expect(row).toBeInViewport({ ratio: 1 });
        }
        await expect(fold(page, "accounts")).toBeVisible();
      } else expect(size.scroll).toBeLessThanOrEqual(size.client);
      expect(size.across).toBeLessThanOrEqual(390);
    });
});

test.describe("every fold opens all it names", () => {
  test.use({ viewport: { width: 390, height: 844 } });
  test.setTimeout(90_000);

  test("«Лимиты»: 64 accounts, in a scope too", async ({ page }) => {
    await open(page, "section=limits&data=worst");
    await page.getByRole("button", { name: "Ещё 59 аккаунтов" }).click();
    await expect(page.locator("[data-account]")).toHaveCount(64);
    await expect(fold(page, "accounts")).toHaveCount(0);
    // Focus goes to the first account the tap added.
    await expect(opener(page.locator("[data-account]").nth(5))).toBeFocused();

    await open(page, `section=limits&data=worst&scope=${gateway}`);
    await fold(page, "accounts").click();
    await page.getByRole("button", { name: /^Другие аккаунты · \d+$/ }).click();
    await expect(page.locator("[data-account]")).toHaveCount(64);
  });

  test(
    "«Расход»: the under-cap set's 40 rows",
    { tag: "@nightly-webkit" },
    async ({ page }, info) => {
      await open(page, "section=limits&by=project&data=worst");
      await page.getByRole("button", { name: "Остальные · 35" }).click();
      await expect(spendRows(page)).toHaveCount(40);
      await expect(page.locator('[data-fold="rest"], [data-rest]')).toHaveCount(
        0,
      );
      await capture(page, info, "rest-40");
    },
  );

  test("«Расход»: 1,000 rows and a rest that does not open", async ({
    page,
  }, info) => {
    await open(page, "section=resources&data=worst&by=role");
    await page.getByRole("button", { name: /^Остальные · 996$/ }).click();
    await expect(spendRows(page)).toHaveCount(1000, { timeout: 30_000 });
    const rest = page.locator("[data-rest]");
    await expect(rest).toHaveAttribute("data-rest", "1");
    await expect(rest).toContainText("Остальные · 1");
    await expect(rest).toContainText("Сузьте период или выберите проект");
    await expect(rest.getByRole("button")).toHaveCount(0);
    await expect(fold(page, "rest")).toHaveCount(0);
    await captureAt(rest, info, "rest-1000");
  });

  test(
    "«Расход»: the unallocated rows and the coverage",
    { tag: "@nightly-webkit" },
    async ({ page }, info) => {
      await open(page, "section=resources&data=worst&by=account");
      await page.getByRole("button", { name: /^Без привязки · / }).click();
      // One row per client whose sessions had no account.
      await expect(page.locator("[data-unallocated] [data-row]")).toHaveCount(
        4,
      );
      await page.getByRole("button", { name: /^Не записано: / }).click();
      await expect(page.locator(".usage-coverage li")).toHaveCount(4);
      await capture(page, info, "unallocated-coverage");
    },
  );

  test(
    "«Рейтинг моделей»: every model and every kind",
    { tag: "@nightly-webkit" },
    async ({ page }, info) => {
      await open(page, "section=resources&view=models&data=worst");
      await page.getByRole("button", { name: /^Ещё 39 моделей$/ }).click();
      // 40 models, and one row per client whose model is not known.
      await expect(page.locator("[data-model]")).toHaveCount(44);
      await opener(page.locator("[data-model]").first()).click();
      const kinds = page.locator('[data-breakdown="kinds"]');
      await expect(kinds.locator("li")).toHaveCount(5);
      await kinds.getByRole("button", { name: "Ещё 7" }).click();
      await expect(kinds.locator("li")).toHaveCount(12);
      await capture(page, info, "models-all");
    },
  );
});

test.describe("tables at 1440x900", () => {
  test.use({ viewport: { width: 1440, height: 900 } });
  test.setTimeout(90_000);

  for (const { name, query, rows } of [
    { name: "limits", query: "section=limits", rows: 64 },
    {
      name: "limits-scope",
      query: `section=limits&scope=${gateway}`,
      rows: 64,
    },
    { name: "project", query: "section=limits&by=project", rows: 40 },
    { name: "account", query: "section=resources&by=account", rows: null },
    { name: "model", query: "section=resources&by=model", rows: null },
    { name: "role", query: "section=resources&by=role", rows: 1000 },
    { name: "models", query: "section=resources&view=models", rows: 44 },
  ])
    test(`no text overflows its cell: ${name}`, async ({ page }, info) => {
      await open(page, `${query}&data=worst`);
      const lines = page
        .locator(".usage-table")
        .first()
        .locator("tr.usage-line");
      await expect(lines.first()).toBeVisible();
      if (rows !== null) await expect(lines).toHaveCount(rows);
      if (name === "role")
        await expect(page.locator("tr[data-rest]")).toContainText(
          "Сузьте период или выберите проект",
        );
      await opener(lines.first()).click();
      await expect(page.locator(".usage-detail")).toBeVisible();
      const over = await page.evaluate(() => {
        const found: string[] = [];
        for (const cell of document.querySelectorAll(
          ".usage-table :is(th, td)",
        )) {
          const { right } = cell.getBoundingClientRect();
          const wide = [...cell.querySelectorAll("*")].some(
            (element) =>
              !element.closest(".visually-hidden") &&
              element.getBoundingClientRect().right > right + 1,
          );
          if (wide || cell.scrollWidth > cell.clientWidth + 1)
            found.push(cell.textContent.slice(0, 80));
        }
        return found;
      });
      expect(over).toEqual([]);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(1440);
      if (name === "role")
        await captureAt(page.locator("tr[data-rest]"), info, "rest-1000");
      else await capture(page, info, `table-${name}`);
    });
});

/** What each demo account says in place of a bar, or beside one. */
const readings: {
  label: string;
  row: string | RegExp;
  detail?: (string | RegExp)[];
  bars: "some" | "none";
}[] = [
  {
    label: "claude-1",
    row: /\d{2}:\d{2}/,
    detail: [
      "процент не сообщается",
      "Источник: строка состояния Claude Code",
      /Потолок adehq 80\s%: израсходовано 62\s%/,
      "в списке проекта, работает сейчас, расход за 30 д",
      /Занято 34\s% лимита \(5 ч\) из 50\s%, отведённых проекту\. Работа вне adehq тоже считается\./,
      // No limit, so no share: the relations are the last words of the project.
      /Гранит\s*расход за 30\u00a0д\s*Расход аккаунта делится между проектами/,
      "Лимит считает всё, что потратил аккаунт, в том числе вне adehq.",
    ],
    bars: "some",
  },
  {
    label: "claude-2",
    row: /\d{2}:\d{2}/,
    detail: [
      /не позже /,
      "Прочитаны не все лимиты",
      "Неделя (отдельный лимит)",
      "сохранён у роли",
    ],
    bars: "some",
  },
  {
    label: "claude-3",
    row: "Аккаунт не вошёл: лимиты появятся после входа",
    bars: "none",
  },
  {
    label: "claude-4",
    row: "Новые агенты не запускаются",
    detail: [
      "Проверка приостановлена. Запустите сессию или обновите Claude Code.",
      /Потолок adehq 0\s%: роли на этом аккаунте не запускаются/,
    ],
    bars: "none",
  },
  {
    label: "claude-5",
    row: "Лимит неизвестен",
    detail: ["Без запущенной сессии лимитов нет. Запустите сессию."],
    bars: "none",
  },
  {
    label: "claude-6",
    row: /12\s%/,
    bars: "some",
  },
  {
    label: "claude-7",
    row: /лимит сброшен .+, новых данных нет/,
    detail: [
      // The limit that was set, not what was used of it.
      /Предел проекта 50\s%: лимит сброшен, новых данных нет/,
    ],
    bars: "none",
  },
  { label: "codex-1", row: /\d{2}:\d{2}/, bars: "some" },
  { label: "codex-2", row: /\d{2}:\d{2}/, bars: "some" },
  {
    label: "codex-3",
    row: "Лимит неизвестен",
    detail: [
      /Проверка .+ через Codex: лимиты не получены/,
      "adehq не хранит, почему: чтение не удалось, ответ вне допустимых пределов или в нём не было лимитов",
    ],
    bars: "none",
  },
  {
    label: "codex-4",
    row: "Лимит неизвестен",
    detail: ["Ожидается первое чтение лимитов"],
    bars: "none",
  },
  {
    label: "codex-5",
    row: "Кончился до",
    detail: [
      /Потолок adehq 90\s%: лимит исчерпан, до /,
      /Предел проекта 30\s% исчерпан: израсходовано 41\s%/,
    ],
    bars: "some",
  },
  {
    label: "qwen-1",
    row: "Лимит неизвестен",
    detail: ["Qwen Code сообщает лимит, только когда квота исчерпана"],
    bars: "none",
  },
  {
    label: "qwen-2",
    row: "Квота исчерпана",
    detail: [
      "Источник: ошибка квоты Qwen Code",
      /Потолок adehq 95\s%: квота исчерпана, время сброса неизвестно/,
      "расход проекта не посчитать: у квоты Qwen Code неизвестно начало периода",
    ],
    bars: "none",
  },
  { label: "gemini-1", row: /\d{2}:\d{2}/, bars: "some" },
  {
    label: "gemini-2",
    row: "Лимит неизвестен",
    detail: [
      /Проверка .+ через agy usage: лимиты не получены/,
      "Antigravity не найден или устарел, папка аккаунта не подходит, запуск не удался или отчёт неполный. adehq не может определить причину точнее.",
    ],
    bars: "none",
  },
];

/** Why «Обновить» would read nothing, beside the button that stays off. */
const readBars: Record<string, string> = {
  "claude-3": "Сначала войдите в этот аккаунт",
  "claude-5": "Сначала запустите сессию на этом аккаунте",
  "qwen-1": "Qwen Code не отдаёт лимит по запросу",
  "qwen-2": "Qwen Code не отдаёт лимит по запросу",
};

for (const viewport of sizes) {
  const at = `${String(viewport.width)}x${String(viewport.height)}`;
  const phone = viewport.width === 390;

  test.describe(`the states at ${at}`, () => {
    test.use({ viewport });
    test.setTimeout(120_000);

    test("«Лимиты»: every reading, window and basis", async ({
      page,
    }, info) => {
      await open(page, "section=limits");
      await capture(page, info, "limits");
      if (phone) await fold(page, "accounts").click();
      await expect(page.locator("[data-account]")).toHaveCount(readings.length);
      const bases = new Set<string>();
      for (const { label, row, detail, bars } of readings) {
        const line = accountRow(page, label);
        await expect(line, label).toContainText(row);
        await expect(line, label).not.toContainText(/Прочитано|устарело/);
        if (label === "claude-6")
          await expect(line, label).toContainText(
            /лимит сброшен .+, новых данных нет/,
          );
        if (label === "codex-5")
          await expect(line, label).toContainText(
            /лимит сброшен не позже .+, новых данных нет/,
          );
        await opener(line).click();
        const opened = page.locator(".usage-account-detail");
        await expect(opened).toHaveCount(1);
        await expect(opened, label).not.toContainText(/Прочитано|устарело/);
        if (label === "qwen-2")
          await expect(opened).toContainText("время сброса неизвестно");
        for (const said of detail ?? [])
          await expect(opened, label).toContainText(said);
        const read = opened.getByRole("button", {
          name: `Обновить лимиты: ${label}`,
        });
        const bar = readBars[label];
        if (bar === undefined) await expect(read, label).toBeEnabled();
        else {
          await expect(read, label).toBeDisabled();
          await expect(read, label).toHaveAccessibleDescription(bar);
        }
        // No bar and no percent of use where the vendor gave none.
        if (bars === "none") {
          await expect(line.locator(".ov-bar"), label).toHaveCount(0);
          await expect(opened.locator(".ov-bar"), label).toHaveCount(0);
          await expect(opened, label).not.toContainText(/сейчас \d/);
          await expect(line.locator(".usage-percent"), label).toHaveCount(0);
        } else await expect(line.locator(".ov-bar").first()).toBeVisible();
        for (const basis of await opened
          .locator("[data-basis]")
          .evaluateAll((items) =>
            items.map((item) => item.getAttribute("data-basis") ?? ""),
          ))
          bases.add(basis);
        await capture(page, info, `limits-${label}`);
      }
      expect([...bases].sort()).toEqual([
        "no_current_window",
        "observed",
        "reached",
        "unknown",
        "zero_limit",
      ]);
    });

    test("«Лимиты» of a project, then of all projects", async ({
      page,
    }, info) => {
      await open(page, "section=limits&scope=demo-lotos");
      await expect(page.locator(".usage-scope")).toContainText("Лотос");
      if (phone) {
        await expect(page.locator("[data-account]")).toHaveCount(5);
        await capture(page, info, "limits-scope");
        await fold(page, "others").click();
      } else await capture(page, info, "limits-scope");
      await expect(page.locator("[data-account]")).toHaveCount(readings.length);
      await page.getByRole("link", { name: "Все проекты" }).click();
      await expect(page).not.toHaveURL(/scope=/);
      await expect(page.locator(".usage-scope")).toHaveCount(0);
    });

    test("«Расход» by each dimension with a row open", async ({
      page,
    }, info) => {
      const prices = new Set<string>();
      for (const [by, label] of [
        ["project", "По проектам"],
        ["account", "По аккаунтам"],
        ["model", "По моделям"],
        ["role", "По ролям"],
      ] as const) {
        await open(page, "section=limits&by=project");
        await page
          .getByRole("group", { name: "Разбивка" })
          .getByRole("button", { name: label, exact: true })
          .click();
        await expect(spendRows(page).first()).toHaveAttribute(
          "data-row",
          new RegExp(`^${by}:`),
        );
        const rest = fold(page, "rest");
        if (await rest.count()) await rest.click();
        await expect(rest).toHaveCount(0);
        if (phone)
          for (const name of ["unallocated", "coverage"]) {
            const line = fold(page, name);
            if (await line.count()) await line.click();
          }
        for (const said of await page
          .locator("[data-row]")
          .evaluateAll((items) => items.map((item) => item.textContent)))
          for (const form of ["≈ ", "от ", "не меньше ", "нет цены"])
            if (said.includes(form)) prices.add(form);
        // Both coverage lines: a client not recorded yet, and one that is.
        const coverage = page.locator(".usage-coverage");
        await expect(coverage).toContainText(
          /Codex: \d+ из \d+ запус\S+ без записанного расхода/,
        );
        await expect(coverage).toContainText(
          /Claude Code: \d+ из \d+ запус\S+ без записанного расхода/,
        );
        await opener(spendRows(page).first()).click();
        const detail = page.locator(".usage-detail", {
          has: page.locator("[data-breakdown]"),
        });
        await expect(detail).toContainText(/Сессий с расходом: \d/);
        await expect(detail.locator(".usage-part").first()).toBeVisible();
        if (by === "account")
          await expect(detail).toContainText(
            "Списания: провайдер не даёт adehq их читать",
          );
        await capture(page, info, `spend-${by}`);
        expect(await cutPrices(page)).toEqual([]);
        if (phone) await expectPriceLines(page);
        if (!phone) await captureAt(coverage, info, `spend-${by}-end`);
      }
      expect([...prices].sort()).toEqual(
        ["≈ ", "от ", "не меньше ", "нет цены"].sort(),
      );
    });

    test("a price that is not there is words, not zero", async ({ page }) => {
      await open(page, "section=resources&by=model");
      const row = page.locator('[data-row="model:qwen_code:qwen3-coder-plus"]');
      await expect(row).toContainText("нет цены");
      await expect(row).not.toContainText("$");
      await opener(row).click();
      await expect(page.locator(".usage-price")).toContainText(
        "Цена есть только у моделей с одной публичной ценой у создателя модели",
      );
      await expect(page.locator(".usage-price")).not.toContainText("$");
    });

    test("«Рейтинг моделей» without a rating, and one open", async ({
      page,
    }, info) => {
      await open(page, "section=resources&view=models");
      const text =
        "Рейтинга пока нет: adehq ещё не ведёт задачи и не знает, какие из них закрыла модель.";
      await expect(page.locator(".usage-no-rating")).toContainText(text);
      await capture(page, info, "models");
      if (phone) await fold(page, "no-rating").click();
      const rows = page.locator("[data-model]");
      // Sessions order the list; no row has a place number.
      for (const said of await rows.evaluateAll((items) =>
        items.map(
          (item) => item.querySelector(".usage-name")?.textContent ?? "",
        ),
      ))
        expect(said).not.toMatch(/^\s*(\d+[.)]?|#\d+)\s/);
      await opener(rows.first()).click();
      const detail = page.locator(".usage-detail", {
        has: page.locator('[data-breakdown="kinds"]'),
      });
      await expect(detail).toContainText(/Сессий с расходом: \d+/);
      await expect(detail).toContainText(/Часов с расходом: \d+/);
      await expect(detail).toContainText(
        "Каждый час, когда adehq записала расход токенов, считается один раз.",
      );
      await expect(detail).toContainText("По ролям");
      // Each role has the model's own measures: the four token kinds, and the
      // site and date of the prices behind its equivalent.
      const roles = detail.locator(".usage-part");
      expect(await roles.count()).toBeGreaterThan(1);
      for (const role of await roles.all()) {
        await expect(role.locator(".usage-kinds dt")).toHaveText([
          "Вход",
          "Запись в кэш",
          "Чтение кэша",
          "Выход",
        ]);
        await expect(role).toContainText(/\d сесси/);
        await expect(role).toContainText(
          /Часов с расходом: \d+ · Ролей: \d+ · Проектов: \d+/,
        );
        await expect(role.locator(".usage-price")).toContainText(
          /\$ по ценам API/,
        );
        await expect(role.locator(".usage-price")).toContainText(
          /цены API: \S+, с \d/,
        );
      }
      await capture(page, info, "models-open");
      expect(await cutPrices(page)).toEqual([]);
      if (phone) await expectPriceLines(page);
    });

    test("«Нагрузка» is available beside the model ranking", async ({
      page,
    }, info) => {
      await open(page, "section=resources&view=models");
      await page
        .getByRole("group", { name: "Что показать" })
        .getByRole("button", { name: "Нагрузка", exact: true })
        .click();
      await expect(page).toHaveURL(/[?&]view=load(&|$)/);
      // The demo has no machine to read, so no meter is drawn.
      await expect(page.locator(".usage-load")).toContainText("нет данных");
      await expect(page.locator(".usage-load .ov-bar")).toHaveCount(0);
      await expect(page.getByRole("group", { name: "Период" })).toHaveCount(0);
      await capture(page, info, "load");
    });

    test("the overview's Usage and Limits cards and their scoped links", async ({
      page,
    }, info) => {
      // «Агенты», hidden beside it, has a limits card of its own.
      const limits = page.getByRole("region", { name: "Лимиты проекта" });
      const overview = async () => {
        await page.goto("/?project=demo-lotos");
        await expect(limits).toBeVisible();
      };
      const toggle = async (area: string) => {
        const hit = page.locator(`.ov-${area} .ov-disclosure-hit`);
        // Beside the row's own link, which lies over the button.
        await hit.click({ position: { x: 20, y: 20 } });
        await expect(hit).toHaveAttribute("aria-expanded", "true");
      };
      await overview();
      await expect(limits.locator("[data-account]:visible")).toHaveCount(3);
      await expect(
        limits.getByRole("button", { name: "Показать все (4)" }),
      ).toBeVisible();
      await expect(
        limits
          .locator('[data-account="demo-account-codex-1"] .ov-limit-window')
          .filter({ hasText: "Неделя" }),
      ).toContainText(/30\s%/);
      const spend = page.locator(".ov-spend");
      await expect(spend).toHaveCount(1);
      await expect(page.locator('[data-block="models"]')).toHaveCount(0);
      await expectSpendSummary(
        spend.locator(".ov-row-summary"),
        "2,7 млн токенов",
        ["Claude Opus 5.5", "Claude Sonnet 5.5", "Gemini 3 Pro"],
        1,
        "ru",
      );
      await toggle("spend");
      await expect(spend.locator(".ov-spend-model")).toHaveCount(3);
      await expect(
        spend.getByRole("link", { name: "Весь расход" }),
      ).toHaveCount(1);
      await capture(page, info, "overview-cards");
      if (!phone)
        await captureAt(page.locator(".ov-spend"), info, "overview-cards-end");

      await page.getByRole("link", { name: "Весь расход" }).click();
      await expect(page).toHaveURL(/section=limits/);
      await expect(page).toHaveURL(/scope=demo-lotos/);
      await expect(page.locator(".usage-scope")).toContainText("Лотос");
      await page
        .getByRole("link", { name: "Расход по моделям, ролям и видам задач" })
        .click();
      // A scope has nothing to split by project.
      await expect(
        page
          .getByRole("group", { name: "Разбивка" })
          .getByRole("button", { name: "По проектам" }),
      ).toHaveCount(0);
      await page.goto("/?section=resources&view=models&scope=demo-lotos");
      await expect(pressed(page, "Что показать")).toHaveText("Рейтинг моделей");
      await overview();
      await page.getByRole("link", { name: "Все лимиты" }).click();
      await expect(page).toHaveURL(/section=limits/);
      await expect(page.locator(".usage-scope")).toContainText("Лотос");
    });

    test("a spent window says «исчерпан» with its reset where it can be seen", async ({
      page,
    }) => {
      // «Гранит» draws on codex-5, whose week is spent and resets in 31 h.
      // A countdown alone, with the words left to a screen reader, reads
      // like a busy window that is still open (ADE-206 review B1).
      await page.goto("/?project=demo-granit");
      const card = page.getByRole("region", { name: "Лимиты проекта" });
      await card.getByRole("button", { name: "Показать все (3)" }).click();
      const week = card
        .locator('[data-account="demo-account-codex-5"] .ov-limit-window')
        .filter({ hasText: "Неделя" });
      await expect(week).toHaveCount(1);
      await expect(
        week
          .getByText(/^исчерпан, сброс \S/)
          .and(page.locator(":not(.visually-hidden)")),
      ).toBeVisible();
    });

    test("a full ring's «100 %» keeps clear of the ring", async ({ page }) => {
      // At the ring's usual size «100 %» was as wide as the ring's inside
      // and ran into the stroke (ADE-206). Its box must leave a pixel clear
      // on each side of the inner circle.
      const fixture = overviewFixture();
      const codex = fixture.limits.accounts[1]!;
      if (codex.reading.state !== "fresh")
        throw new Error("Missing Codex reading");
      codex.reading.windows[1] = overviewWindow("week", 0);
      await addCoreBridge(page, coreBridge, fixture);
      await page.goto(`/?project=${projectId}`);
      const card = page.getByRole("region", { name: "Лимиты проекта" });
      const dial = card
        .locator(`[data-account="${codexId}"] .ov-limit-window`)
        .filter({ hasText: "Неделя" })
        .locator(".ov-limit-dial");
      await expect(dial.locator(".ov-limit-value")).toHaveText(/^100\s%$/);
      const fit = await dial.evaluate((element) => {
        const svg = element.querySelector("svg");
        const track =
          element.querySelector<SVGCircleElement>(".ov-limit-track");
        const value = element.querySelector(".ov-limit-value");
        if (!svg || !track || !value) return null;
        const scale =
          svg.getBoundingClientRect().width / svg.viewBox.baseVal.width;
        const stroke = Number.parseFloat(getComputedStyle(track).strokeWidth);
        return {
          inner: (2 * track.r.baseVal.value - stroke) * scale,
          value: value.getBoundingClientRect().width,
        };
      });
      if (!fit) throw new Error("the week ring has no dial");
      expect(
        fit.value,
        `«100 %» inside the ring's ${String(fit.inner)} px inner circle`,
      ).toBeLessThanOrEqual(fit.inner - 2);
    });

    test("the keyboard reaches and opens a row with a visible ring", async ({
      page,
    }) => {
      await open(page, "section=resources&by=role");
      await page
        .getByRole("group", { name: "Разбивка" })
        .getByRole("button", { name: "По ролям", exact: true })
        .focus();
      await page.keyboard.press("Tab");
      const first = opener(spendRows(page).first());
      await expect(first).toBeFocused();
      const ring = await first.evaluate((element) => {
        const { outlineStyle, outlineWidth } = getComputedStyle(element);
        return { style: outlineStyle, width: Number.parseFloat(outlineWidth) };
      });
      expect(ring.style).toBe("solid");
      expect(ring.width).toBeGreaterThanOrEqual(2);
      await page.keyboard.press("Enter");
      await expect(first).toHaveAttribute("aria-expanded", "true");
      await expect(first).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(first).toHaveAttribute("aria-expanded", "false");
      if (!phone) return;
      // The button that opened the rest is gone; focus is on what it added.
      await fold(page, "rest").focus();
      await page.keyboard.press("Enter");
      await expect(opener(spendRows(page).nth(5))).toBeFocused();
    });
  });
}

// ADE-183 review B2: on a desktop the four client groups are section labels
// over their accounts; one view tall enough for all of them, to compare with
// the owner's four-group screen.
test("«Лимиты»: four client groups and all their accounts in one view at 1440", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 2195 });
  await open(page, "section=limits");
  const table = page.locator(".usage-limits-table");
  const rows = table.locator("[data-account]");
  await expect(rows).toHaveCount(readings.length);
  await expect(table.locator(".usage-group-line")).toHaveCount(0);
  expect([
    ...new Set(await rows.locator(".limits-client").allTextContents()),
  ]).toEqual(["Claude Code", "Codex", "Qwen Code", "Antigravity"]);
  for (const item of await rows.all())
    await expect(item).toBeInViewport({ ratio: 1 });
  await capture(page, info, "limits-groups");
});

// ------------------------------------------------- what the views ask for

const projectId = "01a254bc-f780-7001-8001-133000000001";
const codexId = "01a254bc-f780-7004-8004-133000000002";
const qwenId = "01a254bc-f780-7004-8004-133000000003";
const epoch = "01a254bc-f780-7000-8000-133000000000";
const now = new Date().toISOString();

const project: Common_Project = {
  id: projectId,
  key: "fixture",
  name: "Рабочий проект",
  path: "/projects/fixture",
  canonical_path: "/projects/fixture",
  common_dir: "/projects/fixture/.git",
  default_branch: "main",
  agent_mode: "team",
  state: "ok",
  summary: {
    worktrees: {
      total: 0,
      sibling: 0,
      external: 0,
      missing: 0,
      possible_survivors: 0,
    },
    terminals: { running: 0 },
  },
  added_at: now,
};

const account = (
  id: string,
  client: Common_Account["client"],
  label: string,
): Common_Account => ({
  id,
  client,
  label,
  kind: "subscription",
  overage: "none",
  home: {
    path: `/fixture/${label}`,
    canonical_path: `/fixture/${label}`,
    location: "ade",
    origin: "created",
    state: "ok",
  },
  is_default: true,
  sign_in: {
    state: "configured",
    source: "credential_present",
    method: null,
    identity: null,
    plan: null,
    expires_at: null,
    checked_at: now,
  },
  limits: null,
  projection: "none",
  created_at: now,
  updated_at: now,
});

const limits: Common_usage_limits_result = {
  as_of: now,
  fresh_ms: 600_000,
  next_change_at: null,
  accounts: [
    {
      account_id: codexId,
      client: "codex",
      label: "Codex рабочий",
      kind: "subscription",
      is_default: true,
      sign_in: "configured",
      reading: { state: "none", why: "no_reading" },
      projects: [],
    },
    {
      account_id: qwenId,
      client: "qwen_code",
      label: "Qwen рабочий",
      kind: "subscription",
      is_default: true,
      sign_in: "configured",
      reading: { state: "none", why: "quota_only" },
      projects: [],
    },
  ],
};

const measures = {
  tokens: {
    input_tokens: 1200,
    cache_write_tokens: 0,
    cache_read_tokens: 0,
    output_tokens: 34,
    reasoning_tokens: 0,
  },
  counted_tokens: 1234,
  sessions: 1,
  equivalent: {
    state: "none" as const,
    amount_micros: 0,
    currency: "USD" as const,
    unpriced_tokens: 1234,
    lower_bound: false,
  },
};
const period = {
  as_of: now,
  from: new Date(Date.parse(now) - 7 * 24 * 3_600_000).toISOString(),
  to: new Date(Date.parse(now) + 3_600_000).toISOString(),
};
const coverage = { model_filter_ignored: false, clients: [] };

const spend: Omit<Common_usage_spend_result, "by" | "period"> = {
  ...period,
  total: measures,
  rows: [
    {
      ...measures,
      key: { kind: "model", client: "claude_code", model: "claude-fake" },
      rate_ids: [],
    },
  ],
  unallocated: [],
  coverage,
  rates: [],
};
const models: Omit<Common_usage_models_result, "period"> = {
  ...period,
  models: [],
  coverage,
  outcomes: { state: "unavailable", reason: "no_task_journal" },
  rates: [],
};

type Setup = {
  holdUsage?: boolean;
  holdPlanReply?: boolean;
  holdLimitRead?: boolean;
  refuseLimitRead?: string;
  holdPlanRead?: boolean;
  accountPlan?: Common_account_plan_result;
  project: Common_Project;
  roles?: Common_AdapterRole[];
  terminals?: Common_Terminal[];
  accounts: Common_Account[];
  limits: Common_usage_limits_result;
  spend: typeof spend;
  models: typeof models;
  features: string[];
  /** The error code `usage.spend` answers with instead of a result. */
  spendError: string | null;
  /** What `usage.spend` answers for 24 hours instead. */
  day: Partial<typeof spend>;
  month?: typeof spend;
  epoch: string;
  now: string;
} & FixtureBuild;

type Asked = { op: string; args: Record<string, unknown> };
type Bridge = {
  releasePlanReply: () => void;
  disconnect: () => void;
  asked: Asked[];
  replaceLimits: (
    accounts: Common_usage_limits_result["accounts"],
    publish?: boolean,
  ) => void;
  releaseLimitRead: () => void;
  refusePlanRead: () => void;
  /** While true, the answers to `usage.*` wait for `release`. */
  holding: boolean;
  release: () => void;
  releaseLatestFirst: () => void;
  /** The operation whose next request is refused. */
  failing: string | null;
  emit: (topic: string, name: string, data: object) => void;
  limitsProjects: (
    accountIds: string[],
    projects: Common_UsageLimitsProject[],
  ) => void;
  qwenReading: (
    reading: Common_usage_limits_result["accounts"][number]["reading"],
    why?: Common_usage_limits_result["accounts"][number]["qwen_console_why"],
  ) => void;
  /** The core stored another answer for the account, and says so. */
  accountReading: (
    accountId: string,
    reading: Common_usage_limits_result["accounts"][number]["reading"],
  ) => void;
};

/** The core's side of the desktop bridge, in the page before the app loads. */
function coreBridge(setup: Setup) {
  const core = {
    version: "0.1.0",
    instance_id: setup.epoch,
    boot: "fixture",
    state: "ready",
    started_at: setup.now,
    build: setup.build,
  };
  const status = {
    core,
    store: {
      state: "ok",
      schema_version: 4,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: setup.now },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const frames = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1048576,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  const subscriptions = new Map<number, string[]>();
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let ev = 1;
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  const reply = (id: number, result: object) =>
    send({ t: "res", id, ev, ok: true, result });
  const refuse = (id: number, code: string) =>
    send({
      t: "res",
      id,
      ev,
      ok: false,
      error: {
        code,
        message: code,
        retryable: false,
        admitted: false,
        details: {},
      },
    });
  let held: (() => void)[] = [];
  let heldLimitRead: (() => void) | undefined;
  let heldPlanReads: (() => void)[] = [];
  let disconnected = false;
  let planReply: (() => void) | undefined;
  const bridge: Bridge = {
    releasePlanReply() {
      setup.holdPlanReply = false;
      planReply?.();
      planReply = undefined;
    },
    disconnect() {
      disconnected = true;
      const reason = encoder.encode(JSON.stringify({ reason: "closed" }));
      const message = new Uint8Array(reason.length + 1);
      message[0] = 0xff;
      message.set(reason, 1);
      channel?.({ index: index++, message });
    },
    asked: [],
    releaseLimitRead() {
      heldLimitRead?.();
      heldLimitRead = undefined;
    },
    refusePlanRead() {
      setup.holdPlanRead = false;
      const pending = heldPlanReads;
      heldPlanReads = [];
      for (const refuse of pending) refuse();
    },
    replaceLimits(accounts, publish = true) {
      setup.limits.accounts = accounts;
      if (!publish) return;
      const hour = `${setup.limits.as_of.slice(0, 13)}:00:00.000Z`;
      bridge.emit("usage", "usage.changed", {
        first_hour: hour,
        last_hour: hour,
        account_ids: accounts.map(({ account_id }) => account_id),
      });
    },
    holding: false,
    release() {
      bridge.holding = false;
      const answers = held;
      held = [];
      for (const give of answers) give();
    },
    releaseLatestFirst() {
      held.reverse();
      bridge.release();
    },
    failing: null,
    emit(topic, name, data) {
      ev += 1;
      for (const [sub, topics] of subscriptions)
        if (topics.includes(topic)) send({ t: "evt", sub, ev, name, data });
    },
    limitsProjects(accountIds, projects) {
      for (const row of setup.limits.accounts) {
        if (accountIds.includes(row.account_id)) row.projects = projects;
      }
      const hour = `${setup.limits.as_of.slice(0, 13)}:00:00.000Z`;
      bridge.emit("usage", "usage.changed", {
        first_hour: hour,
        last_hour: hour,
        account_ids: accountIds,
      });
    },
    qwenReading(reading, why) {
      const row = setup.limits.accounts.find(
        (item) => item.client === "qwen_code",
      );
      if (!row) throw new Error("Missing Qwen fixture");
      row.reading = reading;
      if (why === undefined) delete row.qwen_console_why;
      else row.qwen_console_why = why;
      bridge.emit("accounts", "account.updated", {
        account: setup.accounts.find(({ id }) => id === row.account_id),
      });
    },
    accountReading(accountId, reading) {
      const row = setup.limits.accounts.find(
        (item) => item.account_id === accountId,
      );
      if (!row) throw new Error("Missing account fixture");
      row.reading = reading;
      bridge.emit("accounts", "account.updated", {
        account: setup.accounts.find(({ id }) => id === accountId),
      });
    },
  };
  if (setup.holdUsage) bridge.holding = true;
  type Frame = { t: string; id: number; op: string } & Pick<Asked, "args">;
  const receive = (frame: Frame) => {
    const { op, args } = frame;
    if (
      op.startsWith("usage.") ||
      op === "account.read_limits" ||
      op === "account.plan.get"
    )
      bridge.asked.push({ op, args });
    if (bridge.holding && op.startsWith("usage."))
      held.push(() => {
        answer(frame);
      });
    else answer(frame);
  };
  const answer = ({ id, op, args }: Frame) => {
    if (bridge.failing === op) {
      bridge.failing = null;
      return refuse(id, "internal");
    }
    switch (op) {
      case "core.status":
        return reply(id, { ...status, limits: frames });
      case "events.subscribe": {
        const sub = subscriptions.size + 1;
        subscriptions.set(sub, (args.topics as string[] | undefined) ?? []);
        return reply(id, {
          sub,
          cursor: { epoch: setup.epoch, ev },
          snapshot: {
            core: status,
            projects: [setup.project],
            terminals: setup.terminals ?? [],
            operations: [],
            worktrees: [],
            accounts: setup.accounts,
            ...(setup.roles ? { roles: setup.roles } : {}),
          },
        });
      }
      case "events.unsubscribe":
        subscriptions.set(args.sub as number, []);
        return reply(id, {});
      case "terminal.list":
        return reply(id, { terminals: setup.terminals ?? [] });
      case "worktree.list":
        return reply(id, { worktrees: [] });
      case "role.list":
        return setup.roles
          ? reply(id, { roles: setup.roles })
          : refuse(id, "unsupported");
      case "task.list":
        return reply(id, { tasks: [], next: null });
      case "mail.list":
        return reply(id, { messages: [], next: null });
      case "account.list":
        return reply(id, { accounts: setup.accounts });
      case "account.detect":
        return reply(id, { clients: [], candidates: [] });
      case "account.client_icons":
        return reply(id, { icons: [] });
      case "account.plan.get":
        if (setup.holdPlanReply && setup.accountPlan) {
          const saved = setup.accountPlan;
          planReply = () => reply(id, saved);
          return;
        }
        if (setup.holdPlanRead) {
          heldPlanReads.push(() => refuse(id, "internal"));
          return;
        }
        return setup.accountPlan
          ? reply(id, setup.accountPlan)
          : refuse(id, "unsupported");
      case "account.read_limits": {
        if (setup.refuseLimitRead === args.account_id)
          return refuse(id, "internal");
        if (setup.holdLimitRead) {
          heldLimitRead = () =>
            reply(id, { account_id: args.account_id, limits: null });
          return;
        }
        // The read brought no windows: the reading is `empty` from now on.
        const item = setup.limits.accounts.find(
          (known) => known.account_id === args.account_id,
        );
        if (
          item?.client === "codex" &&
          item.reading.state === "none" &&
          item.reading.why === "no_reading"
        )
          item.reading = {
            state: "empty",
            source: "codex_app_server",
            read_at: setup.now,
            why: "codex_no_windows",
          };
        bridge.emit("accounts", "account.updated", {
          account: setup.accounts.find((known) => known.id === args.account_id),
        });
        return reply(id, { account_id: args.account_id, limits: null });
      }
      case "usage.limits":
        return reply(id, setup.limits);
      case "usage.limits.watch":
        return reply(id, {});
      case "usage.spend":
        return setup.spendError
          ? refuse(id, setup.spendError)
          : reply(id, {
              ...setup.spend,
              ...(args.period === "24h" ? setup.day : {}),
              ...(args.period === "30d" ? setup.month : {}),
              by: args.by,
              period: args.period,
            });
      case "usage.models":
        return reply(id, { ...setup.models, period: args.period });
      default:
        return refuse(id, "unsupported");
    }
  };
  Object.assign(window, {
    isTauri: true,
    ADE_BRIDGE: bridge,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = callbacks.size + 1;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "core_open":
            if (disconnected) throw new Error("core unreachable");
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "window_limits_visible":
            return true;
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "open_qwen_console":
            bridge.asked.push({ op: command, args: args as Asked["args"] });
            return null;
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as Frame;
            if (frame.t === "hello")
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: setup.features,
                limits: frames,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            else if (frame.t === "req") receive(frame);
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

async function openCore(
  page: Page,
  query: string,
  setup: Partial<Omit<Setup, keyof FixtureBuild>> = {},
) {
  await addCoreBridge(page, coreBridge, {
    project,
    accounts: [
      account(codexId, "codex", "Codex рабочий"),
      account(qwenId, "qwen_code", "Qwen рабочий"),
    ],
    limits,
    spend,
    models,
    features: ["agents", "accounts", "usage"],
    spendError: null,
    day: {},
    epoch,
    now,
    ...setup,
  });
  await open(page, query);
}

const paidTotals: Common_usage_spend_result["total"] = {
  ...measures,
  equivalent: {
    ...measures.equivalent,
    state: "priced",
    amount_micros: 1_250_000,
    unpriced_tokens: 0,
  },
};
const paidUsage: typeof spend = {
  ...spend,
  total: paidTotals,
  rows: [
    {
      ...paidTotals,
      key: { kind: "model", client: "claude_code", model: "claude-fake" },
      rate_ids: [],
    },
  ],
};

const localAndPaidUsage: typeof spend = {
  ...paidUsage,
  local: [
    {
      client: "open_code2",
      engine: "Ollama Fork",
      model: "ollama/qwen3-coder",
      tokens: {
        input_tokens: 10_000,
        output_tokens: 2_000,
        cache_read_tokens: 4_000,
        cache_write_tokens: 0,
        reasoning_tokens: null,
      },
      counted_tokens: 12_000,
      sessions: 1,
    },
  ],
};

test.describe("local model usage in Spending", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test(
    "puts local usage beside the priced rows",
    { tag: "@chromium" },
    async ({ page }) => {
      await openCore(page, "section=resources&by=model", {
        spend: localAndPaidUsage,
      });
      const local = page.getByRole("region", { name: "Локальные модели" });
      await expect(local).toContainText("Ollama Fork");
      await expect(local).toContainText("ollama/qwen3-coder");
      await expect(local).toContainText("Стоимость не считается");
      await expect(local.locator("[data-price]")).toHaveCount(0);
      await expect(page.locator(".usage-spend-table tbody")).toContainText(
        "claude-fake",
      );
      await expect(page.locator(".usage-spend-table tbody")).not.toContainText(
        "ollama/qwen3-coder",
      );
      await expect(page.locator(".usage-total [data-price]")).toContainText(
        "$",
      );
    },
  );

  test(
    "keeps the existing priced view when there is no local usage",
    {
      tag: "@chromium",
    },
    async ({ page }) => {
      await openCore(page, "section=resources&by=model", { spend: paidUsage });
      await expect(page.locator(".usage-spend-table tbody")).toContainText(
        "claude-fake",
      );
      await expect(page.locator(".usage-total [data-price]")).toContainText(
        "$",
      );
      await expect(page.locator("[data-local-usage]")).toHaveCount(0);
    },
  );
});

test.describe("calendar month choices from the core", () => {
  test.use({ timezoneId: "Asia/Tokyo" });

  test("starts the picker in the core month when the viewer is already in the next month", async ({
    page,
  }) => {
    const instant = new Date("2026-11-30T20:00:00Z");
    await page.clock.setFixedTime(instant);
    await openCore(page, "section=resources", {
      spend: {
        ...spend,
        as_of: instant.toISOString(),
        to: "2026-11-30T21:00:00Z",
        calendar: {
          months: ["2026-11", "2026-10"],
          refresh_at: "2026-12-01T00:00:00Z",
        },
      },
    });
    await page
      .getByRole("group", { name: "Период" })
      .getByRole("button", { name: "Месяц" })
      .click();
    await expect(page).toHaveURL(/[?&]period=2026-11(&|$)/);
    await page.getByRole("combobox", { name: "Месяц" }).click();
    const months = page
      .getByRole("listbox", { name: "Месяц" })
      .getByRole("option");
    await expect(months).toHaveCount(2);
    await expect(months.first()).toContainText("ноябрь");
  });
});

function overviewWindow(
  kind: "five_hour" | "week",
  percent: number,
): Common_UsageLimitWindow {
  const minutes = kind === "five_hour" ? 300 : 10_080;
  const reset = new Date(Date.parse(now) + minutes * 30_000).toISOString();
  return {
    name: kind === "five_hour" ? "five_hour" : "seven_day",
    class: kind,
    used_percent: percent,
    reached: percent === 100,
    resets_at: reset,
    window_minutes: minutes,
    ends_at: reset,
    ends_by: "reset",
    state: "current",
  };
}

function overviewFixture(): Omit<Setup, keyof FixtureBuild> {
  const claudeId = "01a254bc-f780-7004-8004-133000000004";
  const terminalId = "01a254bc-f780-7002-8002-133000000005";
  const role = (
    suffix: string,
    key: string,
    title: string,
    client: Common_AdapterRole["client"],
  ): Common_AdapterRole => ({
    id: `01a254bc-f780-7003-8003-13300000000${suffix}`,
    project_id: projectId,
    key,
    title,
    client,
    model: null,
    effort: null,
    worktree_id: null,
    terminal_id: null,
    session: null,
    history: [],
    state: "never_started",
    created_at: now,
    updated_at: now,
    removed_at: null,
  });
  const pm = role("6", "pm", "ПМ", "claude_code");
  const accounts = [
    account(claudeId, "claude_code", "Claude Code 1"),
    account(codexId, "codex", "Codex 2"),
  ];
  return {
    project: { ...project, name: "Sample Game" },
    roles: [
      { ...pm, terminal_id: terminalId, state: "ended" },
      role("7", "dev", "Разработка", "codex"),
      role("8", "review", "Ревью", "claude_code"),
    ],
    terminals: [
      {
        id: terminalId,
        project_id: projectId,
        worktree_id: null,
        cwd: project.path,
        shell: { program: "claude", args: [] },
        title: pm.title,
        title_user: pm.title,
        title_program: null,
        size: { cols: 80, rows: 24 },
        state: "exited",
        generation: 1,
        process: null,
        exit: null,
        survivors: "none",
        output_epoch: epoch,
        seq_head: 0,
        attached: 0,
        position: 0,
        created_at: now,
        accounts: [
          { client: "claude_code", account_id: claudeId, resolved_by: "role" },
        ],
        agent: {
          role_id: pm.id,
          client: pm.client,
          session_mode: "new",
          model: null,
          effort: null,
          session: {
            client: pm.client,
            id: null,
            bound_by: null,
            verification: "unverified",
            resumable: false,
          },
          state: "ended",
          state_since: now,
          idle_confirmed_at: null,
          limit: null,
          last_error: null,
          usage: null,
          notes: [],
        },
      },
    ],
    accounts,
    limits: {
      ...limits,
      accounts: accounts.map(({ id, client, label }) => {
        const claude = client === "claude_code";
        return {
          account_id: id,
          client,
          label,
          kind: "subscription",
          is_default: true,
          sign_in: "configured",
          place: "saved",
          projects: [],
          reading: {
            state: "fresh",
            source: claude ? "claude_statusline" : "codex_app_server",
            read_at: now,
            completeness: "complete",
            headline: "seven_day",
            windows: claude
              ? [overviewWindow("week", 100)]
              : [overviewWindow("five_hour", 42), overviewWindow("week", 75)],
          },
        };
      }),
    },
    spend: { ...spend, rows: [] },
    models,
    features: ["agents", "accounts", "usage", "tasks"],
    spendError: null,
    day: {},
    epoch,
    now,
  };
}

for (const viewport of [...sizes, { width: 1980, height: 788 }]) {
  test.describe(`Overview limits at ${String(viewport.width)}px`, () => {
    test.use({ viewport });

    test("shows the PM's week and both development windows on first open", async ({
      page,
    }, info) => {
      await addCoreBridge(page, coreBridge, overviewFixture());
      await page.goto(`/?project=${projectId}`);
      const card = page.getByRole("region", { name: "Лимиты проекта" });
      const claude = card.locator("[data-account]").filter({
        hasText: "Claude Code 1",
      });
      const codex = card
        .locator("[data-account]")
        .filter({ hasText: "Codex 2" });
      await expect(claude.locator(".ov-limit-window")).toHaveCount(1);
      await expect(claude).toContainText(/Неделя.*исчерпан.*сброс/);
      await expect(codex.locator(".ov-limit-window")).toHaveCount(2);
      for (const [period, remaining] of [
        ["5 ч", 58],
        ["Неделя", 25],
      ] as const) {
        const ring = codex.getByRole("img", {
          name: new RegExp(`^${period}, осталось ${remaining}\\s%, сброс `),
        });
        const value = ring.locator(".ov-limit-value");
        await expect(value).toHaveText(new RegExp(`^${remaining}\\s%$`));
        await expect(value).toBeVisible();
        const countdown = ring.locator(".ov-limit-reset");
        await expect(countdown).toHaveText(/\d/);
        await expect(countdown).toBeVisible();
      }
      await expect(card).not.toContainText("такого лимита нет");

      await expect(page.locator(".ov-pm")).toContainText("Остановлен");
      const waiting = page.locator(".ov-waiting");
      const team = page.locator(".team-row");
      await expect(waiting).toContainText("Ничего не ждёт");
      await expect(team).toContainText("3 агента");
      if (viewport.width >= 1440) {
        // The left element's lower edge. ADE-206: beside the limits it is
        // the CI column, CI and the rows moved up under it in its columns.
        const teamBottom = async () => {
          const box = await team.boundingBox();
          return box ? box.y + box.height : null;
        };
        const ciColumnBottom = () =>
          page.evaluate(() => {
            const cells = [
              ...document.querySelectorAll<HTMLElement>(".ov-grid > .ov-cell"),
            ].map((cell) => ({
              block: cell.dataset.block,
              box: cell.getBoundingClientRect(),
            }));
            const ciCell = cells.find((cell) => cell.block === "ci")?.box;
            if (!ciCell) return null;
            return Math.max(
              ...cells
                .filter(
                  ({ box }) =>
                    Math.abs(box.left - ciCell.left) <= 1 &&
                    Math.abs(box.width - ciCell.width) <= 1 &&
                    box.top >= ciCell.top,
                )
                .map(({ box }) => box.bottom),
            );
          });
        for (const [leftBottom, right, row] of [
          [teamBottom, waiting, "Team and waiting"],
          [
            ciColumnBottom,
            card,
            "The CI column (CI and the rows under it) and project limits",
          ],
        ] as const) {
          await expect
            .poll(
              async () => {
                const [bottom, rightBox] = await Promise.all([
                  leftBottom(),
                  right.boundingBox(),
                ]);
                if (bottom === null || !rightBox) return Infinity;
                return Math.abs(bottom - rightBox.y - rightBox.height);
              },
              { message: `${row} end at the same height` },
            )
            .toBeLessThanOrEqual(1);
        }
      }
      await capture(page, info, "overview-limits");
    });
  });
}

const asked = (page: Page, op: string) =>
  page.evaluate(
    (name) =>
      (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.asked
        .filter((request) => request.op === name)
        .map((request) => request.args),
    op,
  );
const setHeld = (page: Page, on: boolean) =>
  page.evaluate((value) => {
    const bridge = (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE;
    if (value) bridge.holding = true;
    else bridge.release();
  }, on);
const emit = (page: Page, topic: string, name: string, data: object) =>
  page.evaluate(
    ([where, what, body]) => {
      (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.emit(
        where,
        what,
        body,
      );
    },
    [topic, name, data] as const,
  );

async function qwenWindowRow(page: Page) {
  const qwen = limits.accounts.find(({ client }) => client === "qwen_code");
  if (!qwen) throw new Error("Missing Qwen fixture");
  await openCore(page, "section=limits", {
    limits: {
      ...limits,
      accounts: [
        { ...qwen, reading: { state: "none", why: "qwen_console_closed" } },
      ],
    },
  });
  const row = page.locator(`[data-account="${qwenId}"]`);
  await expect(row).toContainText("чтобы обновлялись лимиты");
  await expect(row).toContainText("выделенный рабочий стол Qwen");
  await expect(row).toContainText("Оно вернётся, если нужно войти снова.");
  return row;
}

for (const width of [1024, 1200]) {
  test.describe(`the Qwen row at ${width}px`, () => {
    test.use({ viewport: { width, height: 900 } });
    test("explains where its signed-in window goes", async ({ page }, info) => {
      const row = await qwenWindowRow(page);
      if (width === 1200) {
        await expect(page.locator(".sections .sections-nav")).toBeVisible();
      }
      await expect(row).toBeInViewport();
      await capture(page, info, "ade-202-qwen-window");
    });
  });
}

for (const viewport of sizes) {
  const phone = viewport.width === 390;
  const limit = phone ? 5 : 1000;

  test.describe(`the requests at ${String(viewport.width)}px`, () => {
    test.use({ viewport });

    test("the Qwen row explains where its signed-in window goes", async ({
      page,
    }, info) => {
      await qwenWindowRow(page);
      await capture(page, info, "ade-202-qwen-window");
    });

    test("Qwen's console action and monthly reading", async ({
      page,
    }, info) => {
      const qwen = limits.accounts.find(({ client }) => client === "qwen_code");
      if (!qwen) throw new Error("Missing Qwen fixture");
      await openCore(page, "section=limits", {
        limits: {
          ...limits,
          accounts: [
            { ...qwen, reading: { state: "none", why: "qwen_console_closed" } },
          ],
        },
      });
      const row = page.locator(`[data-account="${qwenId}"]`);
      await expect(row).toContainText("Окно Qwen закрыто");
      await expect(row).toContainText("оставьте окно открытым");
      const openWindow = row.getByRole("button", { name: "Открыть окно Qwen" });
      await expect(openWindow).toBeVisible();
      await capture(page, info, "ade-176-qwen-closed");
      await openWindow.click();
      expect(await asked(page, "open_qwen_console")).toEqual([
        { accountId: qwenId, title: "Qwen: Qwen рабочий" },
      ]);

      const setReading = (...args: Parameters<Bridge["qwenReading"]>) =>
        page.evaluate((next) => {
          (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.qwenReading(
            ...next,
          );
        }, args);
      await setReading({ state: "none", why: "qwen_console_sign_in" });
      await expect(row).toContainText("Войдите в Qwen");
      await expect(openWindow).toBeVisible();
      await setReading(
        {
          state: "fresh",
          source: "qwen_quota_error",
          read_at: now,
          completeness: "complete",
          headline: "quota",
          windows: [
            {
              name: "quota",
              class: "other",
              state: "current",
              used_percent: null,
              reached: true,
              resets_at: null,
              window_minutes: null,
              ends_at: null,
              ends_by: "none",
            },
          ],
        },
        "qwen_console_closed",
      );
      await expect(row).toContainText("Окно Qwen закрыто");
      await expect(row).toContainText(/квота исчерпана/i);
      await expect(openWindow).toBeVisible();
      await openWindow.click();
      expect(await asked(page, "open_qwen_console")).toHaveLength(2);
      await capture(page, info, "ade-176-qwen-quota-error");
      const reset = new Date(Date.parse(now) + 86_400_000).toISOString();
      await setReading({
        state: "fresh",
        source: "qwen_console",
        read_at: now,
        completeness: "complete",
        headline: "month",
        windows: [
          {
            name: "month",
            class: "other",
            state: "current",
            used_percent: 42.5,
            reached: false,
            resets_at: reset,
            window_minutes: null,
            ends_at: reset,
            ends_by: "reset",
          },
        ],
      });
      await expect(row).not.toContainText("Месяц");
      await opener(row).click();
      const detail = page.locator(".usage-account-detail");
      await expect(detail.locator('[data-window="month"]')).toContainText(
        "Месяц",
      );
      await expect(
        detail.locator('[data-window="month"] .usage-percent'),
      ).toHaveText(/57\s?%/);
      await expect(detail).not.toContainText("Прочитано");
      await capture(page, info, "ade-176-qwen-month");
    });

    test(
      "ADE-1146 renews visible limits and keeps the last numbers during failed reads",
      {
        annotation: [
          {
            type: "why-widths",
            description:
              "The account list and table mount their own visible rows.",
          },
          {
            type: "why-engines",
            description:
              "Desktop Chromium and phone WebKit both release the lease on pagehide.",
          },
        ],
      },
      async ({ page }) => {
        const base = limits.accounts[0]!;
        const read = {
          ...base,
          reading: {
            state: "stale",
            source: "codex_app_server",
            read_at: now,
            completeness: "complete",
            headline: "seven_day",
            windows: [
              {
                name: "seven_day",
                class: "week",
                used_percent: 27,
                reached: false,
                window_minutes: 10080,
                resets_at: null,
                ends_at: null,
                ends_by: "none",
                state: "current",
              },
            ],
          },
        } satisfies Common_usage_limits_result["accounts"][number];
        await openCore(page, "section=limits", {
          limits: { ...limits, visible_refresh: true, accounts: [read] },
        });
        const rows = page.locator(`[data-account="${codexId}"]`);
        const row = rows.first();
        await expect
          .poll(() => asked(page, "usage.limits.watch"))
          .toEqual([{ account_ids: [codexId] }]);
        expect(await asked(page, "account.read_limits")).toEqual([]);
        await expect(row.locator(".usage-percent")).toHaveText(/73\s?%/);
        await expect(row.getByText("устарело", { exact: true })).toHaveCount(0);
        await opener(row).click();
        await expect(
          page.getByRole("button", { name: "Обновить лимиты: Codex рабочий" }),
        ).toHaveCount(0);
        await opener(row).click();
        const update = async (
          account: Common_usage_limits_result["accounts"][number],
        ) => {
          await page.evaluate((account) => {
            const bridge = (window as unknown as { ADE_BRIDGE: Bridge })
              .ADE_BRIDGE;
            bridge.replaceLimits([account], false);
          }, account);
          await emit(page, "usage", "usage.limits.updated", {
            account_id: codexId,
          });
        };
        const failure = row.getByText(/Не удаётся узнать лимит/);
        await update({ ...read, renewal: { state: "working" } });
        await expect(failure).toHaveCount(0);
        await expect(row).not.toContainText(
          "Не спрашиваем, пока агент работает",
        );
        await expect(row.locator(".usage-percent")).toHaveText(/73\s?%/);
        await update({
          ...read,
          renewal: { state: "failed", since: now, why: "codex_no_windows" },
        });
        await expect(failure).toBeVisible();
        await expect(row).toContainText(
          "Codex не вернул данные о лимитах. Проверьте вход в Codex.",
        );
        await expect(row.locator(".usage-percent")).toHaveText(/73\s?%/);
        await update({
          ...read,
          reading: {
            ...read.reading,
            state: "fresh",
            windows: read.reading.windows.map((window) => ({
              ...window,
              used_percent: 30,
            })),
          },
        });
        await expect(row.locator(".usage-percent")).toHaveText(/70\s?%/);
        await expect(failure).toHaveCount(0);
        await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
        await expect
          .poll(async () => (await asked(page, "usage.limits.watch")).at(-1))
          .toEqual({ account_ids: [] });
      },
    );

    for (const [client, why] of [
      ["claude_code", "claude_auth_unverified"],
      ["antigravity", "signed_out"],
    ] as const) {
      test(`ADE-1146 opens the ${client} account in place after renewal fails`, async ({
        page,
      }) => {
        const account = {
          ...limits.accounts[0]!,
          client,
          label: client,
          renewal: { state: "failed", since: now, why },
        } satisfies LimitsRow;
        await openCore(page, "section=limits", {
          limits: { ...limits, visible_refresh: true, accounts: [account] },
        });
        const row = page
          .locator(`[data-account="${account.account_id}"]`)
          .first();
        await expect(row).toContainText("Не удаётся узнать лимит");
        const link = row.getByRole("link", { name: "Войти", exact: true });
        const original = await page.evaluateHandle(() => document);
        await link.click();
        await expect(page).toHaveURL(/section=settings.*settings=accounts/);
        expect(new URL(page.url()).hash).toBe(`#account-${account.account_id}`);
        expect(await original.evaluate((doc) => doc === document)).toBe(true);
      });
    }

    test("«Лимиты» reads an account without a reading once, and no Qwen Code", async ({
      page,
    }) => {
      await openCore(page, "section=limits");
      const codex = page.locator(`[data-account="${codexId}"]`);
      // The old core's reason and retry stay available in the opened row.
      await expect(codex).toContainText("Лимит неизвестен");
      await opener(codex).click();
      const detail = page.locator(".usage-account-detail");
      await expect(detail).toContainText(
        "Codex не вернул данные о лимитах. Проверьте вход в Codex и нажмите «Обновить».",
      );
      const qwen = page.locator(`[data-account="${qwenId}"]`);
      await expect(qwen).toContainText("Лимит неизвестен");
      expect(await asked(page, "account.read_limits")).toEqual([
        { account_id: codexId },
      ]);
      // The reading it left is `empty`; only a tap or a new visit reads again.
      const known = (await asked(page, "usage.limits")).length;
      await emit(page, "projects", "project.updated", { project });
      await expect
        .poll(async () => (await asked(page, "usage.limits")).length)
        .toBe(known + 1);
      expect(await asked(page, "account.read_limits")).toHaveLength(1);

      await page
        .getByRole("button", { name: "Обновить лимиты: Codex рабочий" })
        .click();
      await expect
        .poll(() => asked(page, "account.read_limits"))
        .toEqual([{ account_id: codexId }, { account_id: codexId }]);
      await opener(qwen).click();
      await expect(detail).toContainText("Qwen рабочий");
      await expect(detail).toContainText(
        "Qwen Code сообщает лимит, только когда квота исчерпана",
      );
      const read = page.getByRole("button", {
        name: "Обновить лимиты: Qwen рабочий",
      });
      await expect(read).toBeDisabled();
      await expect(read).toHaveAccessibleDescription(
        "Qwen Code не отдаёт лимит по запросу",
      );
    });

    test("old-core read reasons appear in the expanded Limits rows", async ({
      page,
    }, info) => {
      const reasons = [
        [
          "claude_version_unsupported",
          "Обновите Claude Code до 2.1.318 или новее.",
        ],
        [
          "claude_output_unrecognised",
          "Claude Code вернул лимиты в неизвестном формате. Обновите adehq или Claude Code и нажмите «Обновить».",
        ],
        [
          "claude_plan_unsupported",
          "Claude Code не показывает лимиты для этого тарифа. Менять тариф не нужно.",
        ],
        [
          "claude_model_call",
          "Проверка остановлена после попытки вызова модели. Запустите сессию на этом аккаунте или обновите Claude Code.",
        ],
        [
          "claude_platform_unsupported",
          "В Windows adehq пока не может прочитать лимиты Claude Code без сессии. Для чтения без сессии используйте adehq на Linux или macOS.",
        ],
        ["no_reading", "Ожидается первое чтение лимитов"],
      ] satisfies [Common_UsageNoneWhy, string][];
      const cases = reasons.map(([why, expected], index) => ({
        expected,
        fixture: {
          account_id: `01a254bc-f780-7004-8004-13300000001${String(index)}`,
          label: `Claude Code ${String(index + 1)}`,
          client: "claude_code",
          kind: "subscription",
          is_default: index === 0,
          sign_in: "signed_in",
          projects: [],
          reading: { state: "none", why },
        } satisfies Common_usage_limits_result["accounts"][number],
      }));
      await openCore(page, "section=limits", {
        limits: { ...limits, accounts: cases.map(({ fixture }) => fixture) },
        accounts: cases.map(({ fixture }) =>
          account(fixture.account_id, fixture.client, fixture.label),
        ),
      });
      await expect(page.locator("[data-account]")).toHaveCount(cases.length);
      for (const { fixture, expected } of cases) {
        const line = page.locator(`[data-account="${fixture.account_id}"]`);
        await expect(line).toContainText("Лимит неизвестен");
        await expect(line).not.toContainText(expected);
        await expect(line.locator(".ov-bar")).toHaveCount(0);
        await opener(line).click();
        const detail = page.locator(".usage-account-detail");
        await expect(detail).toContainText(expected);
        if (fixture.reading.why === "claude_platform_unsupported") {
          await expect(
            detail.getByRole("button", { name: /^Обновить лимиты/ }),
          ).toBeDisabled();
        }
        await captureAt(detail, info, `limits-${fixture.reading.why}`);
      }
    });

    test("another period, dimension or project never shows the last one's numbers", async ({
      page,
    }, info) => {
      const choose = (group: string, name: string) =>
        page
          .getByRole("group", { name: group, exact: true })
          .getByRole("button", { name, exact: true })
          .click();
      const total = page.locator(".usage-total");
      const row = page.locator("[data-row]");
      const loading = page
        .locator(".usage")
        .getByText("Загружаем…", { exact: true });
      await openCore(page, `section=resources&scope=${projectId}&by=model`, {
        day: {
          total: { ...measures, counted_tokens: 56 },
          rows: spend.rows.map((item) => ({ ...item, counted_tokens: 56 })),
        },
      });
      await expect(total).toContainText(/1,2\sтыс\. токенов/);
      await expect(row).toHaveCount(1);

      // The same question asked again: its numbers stay, and so does the row.
      await setHeld(page, true);
      const hour = `${now.slice(0, 13)}:00:00.000Z`;
      await emit(page, "usage", "usage.changed", {
        first_hour: hour,
        last_hour: hour,
        account_ids: [],
      });
      await expect
        .poll(async () => (await asked(page, "usage.spend")).length)
        .toBe(2);
      await expect(total).toContainText(/1,2\sтыс\. токенов/);
      await expect(row).toHaveCount(1);

      // Another one: nothing of the last is left to read or to open.
      await choose("Период", "24 ч");
      await expect(pressed(page, "Период")).toHaveText("24 ч");
      await expect(total).toHaveCount(0);
      await expect(row).toHaveCount(0);
      await expect(loading).toBeVisible();
      await capture(page, info, "switching");
      await setHeld(page, false);
      // Both answers came; the one for seven days is not shown any more.
      await expect(total).toContainText("56 токенов");
      await expect(row).toHaveCount(1);
      await expect(loading).toHaveCount(0);

      await setHeld(page, true);
      await choose("Разбивка", "По аккаунтам");
      await expect(row).toHaveCount(0);
      await expect(total).toHaveCount(0);
      await setHeld(page, false);
      await expect(row).toHaveCount(1);

      await setHeld(page, true);
      await page.getByRole("link", { name: "Все проекты" }).click();
      await expect(page.locator(".usage-scope")).toHaveCount(0);
      await expect(row).toHaveCount(0);
      await expect(total).toHaveCount(0);
      await setHeld(page, false);
      await expect(total).toBeVisible();

      // «Рейтинг моделей» and «Лимиты» are no different.
      await page
        .getByRole("link", { name: "Рейтинг моделей", exact: true })
        .click();
      await expect(page.locator(".section-empty")).toContainText("Моделей нет");
      await setHeld(page, true);
      await choose("Период", "30 д");
      await expect(page.locator(".section-empty")).toHaveCount(0);
      await expect(loading).toBeVisible();
      await page.goto(`/?section=limits&scope=${projectId}`);
      await expect(page.locator("[data-account]")).toHaveCount(2);
      await setHeld(page, true);
      await page.getByRole("link", { name: "Все проекты" }).click();
      await expect(page.locator("[data-account]")).toHaveCount(0);
      await setHeld(page, false);
      await expect(page.locator("[data-account]")).toHaveCount(2);
    });

    if (phone) {
      test("the rows stay while «Остальные» asks for the rest", async ({
        page,
      }) => {
        await openCore(page, "section=resources&by=model", {
          spend: {
            ...spend,
            rows: [
              ...spend.rows,
              { ...measures, key: { kind: "rest", rows: 3 }, rate_ids: [] },
            ],
          },
        });
        await setHeld(page, true);
        await fold(page, "rest").click();
        await expect
          .poll(async () => (await asked(page, "usage.spend")).slice(1))
          .toEqual([{ period: "7d", by: "model", limit: 1000 }]);
        await expect(page.locator("[data-row]")).toHaveCount(1);
        await expect(page.locator(".usage-total")).toBeVisible();
      });

      test("a failed request does not stop the refresh by the clock", async ({
        page,
      }) => {
        // The answer changes by the clock six seconds after it was given.
        await openCore(page, "section=resources&by=model", {
          spend: {
            ...spend,
            to: new Date(Date.parse(now) + 6_000).toISOString(),
          },
        });
        await expect(page.locator("[data-row]")).toHaveCount(1);
        await page.evaluate(
          (hour) => {
            const bridge = (window as unknown as { ADE_BRIDGE: Bridge })
              .ADE_BRIDGE;
            bridge.failing = "usage.spend";
            bridge.emit("usage", "usage.changed", {
              first_hour: hour,
              last_hour: hour,
              account_ids: [],
            });
          },
          `${now.slice(0, 13)}:00:00.000Z`,
        );
        await expect(page.locator(".usage-problem")).toContainText(
          "Не удалось получить эти данные от ядра adehq.",
        );
        await expect(page.locator("[data-row]")).toHaveCount(1, {
          timeout: 15_000,
        });
      });

      test("neither does a failed «Остальные» or «Повторить»", async ({
        page,
      }) => {
        // The only answer before the failures changes ten seconds later.
        await openCore(page, "section=resources&by=model", {
          spend: {
            ...spend,
            to: new Date(Date.parse(now) + 10_000).toISOString(),
            rows: [
              ...spend.rows,
              { ...measures, key: { kind: "rest", rows: 3 }, rate_ids: [] },
            ],
          },
        });
        const failed = page.locator(".usage-problem");
        const again = failed.getByRole("button", { name: "Повторить" });
        const failNext = async (op: string, press: Locator) => {
          await page.evaluate((name) => {
            (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.failing =
              name;
          }, op);
          await press.click();
          await expect
            .poll(() =>
              page.evaluate(
                () =>
                  (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE
                    .failing,
              ),
            )
            .toBeNull();
          await expect(failed).toBeVisible();
        };
        await failNext("usage.spend", fold(page, "rest"));
        await failNext("usage.spend", again);
        await failNext("events.subscribe", again);
        const long = { period: "7d", by: "model", limit: 1000 };
        expect((await asked(page, "usage.spend")).slice(1)).toEqual([
          long,
          long,
        ]);
        await expect(page.locator("[data-row]")).toHaveCount(1, {
          timeout: 15_000,
        });
        await expect(failed).toHaveCount(0);
        expect((await asked(page, "usage.spend")).slice(1)).toEqual([
          long,
          long,
          long,
        ]);
      });
    }

    test("a switch, an opened row and a reload ask for what they show", async ({
      page,
    }) => {
      await openCore(page, "section=limits&by=project");
      const switches = page.getByRole("button", { name: "30 д", exact: true });
      await expect
        .poll(() => asked(page, "usage.spend"))
        .toEqual([{ period: "7d", by: "project", limit }]);
      await switches.click();
      await page
        .getByRole("group", { name: "Разбивка" })
        .getByRole("button", { name: "По моделям", exact: true })
        .click();
      await expect
        .poll(async () => (await asked(page, "usage.spend")).slice(1))
        .toEqual([
          { period: "30d", by: "project", limit },
          { period: "30d", by: "model", limit },
        ]);
      await opener(page.locator("[data-row]").first()).click();
      await expect
        .poll(async () => (await asked(page, "usage.spend")).slice(3))
        .toEqual([
          {
            period: "30d",
            by: "project",
            filter: { client: "claude_code", model: "claude-fake" },
            limit: 5,
          },
        ]);

      await page.reload();
      await expect(page.locator(".usage")).toBeVisible();
      await expect(page).toHaveURL(/[?&]section=limits(&|$)/);
      await expect(pressed(page, "Период")).toHaveText("30 д");
      await expect(pressed(page, "Разбивка")).toHaveText("По моделям");
      await expect
        .poll(() => asked(page, "usage.spend"))
        .toEqual([{ period: "30d", by: "model", limit }]);

      await page
        .getByRole("link", { name: "Рейтинг моделей", exact: true })
        .click();
      await expect
        .poll(() => asked(page, "usage.models"))
        .toEqual([{ period: "30d" }]);
      await page.reload();
      await expect(pressed(page, "Что показать")).toHaveText("Рейтинг моделей");
      await expect(pressed(page, "Период")).toHaveText("30 д");
    });

    test("a scope stays in the address and in every request", async ({
      page,
    }) => {
      await openCore(page, `section=resources&scope=${projectId}&by=model`);
      await expect(page.locator(".usage-scope")).toContainText(
        "Рабочий проект",
      );
      await expect
        .poll(() => asked(page, "usage.spend"))
        .toEqual([
          {
            period: "7d",
            by: "model",
            limit,
            filter: { project_id: projectId },
          },
        ]);
      await opener(page.locator("[data-row]").first()).click();
      await expect
        .poll(async () => (await asked(page, "usage.spend")).slice(1))
        .toEqual([
          {
            period: "7d",
            by: "role",
            filter: {
              project_id: projectId,
              client: "claude_code",
              model: "claude-fake",
            },
            limit: 5,
          },
        ]);
      await page.reload();
      await expect(page.locator(".usage-scope")).toContainText(
        "Рабочий проект",
      );
      await page.goto(`/?section=limits&scope=${projectId}`);
      await expect
        .poll(async () => (await asked(page, "usage.limits"))[0])
        .toEqual({ project_id: projectId });
    });

    test("recorded usage asks again, and only inside the period", async ({
      page,
    }) => {
      await openCore(page, "section=resources&by=model");
      await expect(page.locator("[data-row]")).toHaveCount(1);
      const hour = `${now.slice(0, 13)}:00:00.000Z`;
      const old = "2026-01-01T00:00:00.000Z";
      const changed = (first_hour: string, last_hour: string) =>
        emit(page, "usage", "usage.changed", {
          first_hour,
          last_hour,
          account_ids: [],
        });
      await changed(old, old);
      await changed(hour, hour);
      await expect
        .poll(async () => (await asked(page, "usage.spend")).length)
        .toBe(2);
      // Longer than the pause between two requests of one view.
      await page.waitForTimeout(1_500);
      expect(await asked(page, "usage.spend")).toHaveLength(2);
    });

    test("a core without the operations is named, not drawn as zero", async ({
      page,
    }, info) => {
      await openCore(page, "section=limits&by=project", {
        features: ["agents", "accounts"],
      });
      await expect(page.locator(".usage-problem")).toContainText(
        "Запущенное ядро adehq не отдаёт лимиты и расход.",
      );
      await expect(page.locator("[data-row], .usage-total")).toHaveCount(0);
      expect(await asked(page, "usage.spend")).toEqual([]);
      await capture(page, info, "unsupported");
    });

    test("an answer too large for a frame says how to narrow it", async ({
      page,
    }, info) => {
      await openCore(page, "section=limits&by=project", {
        spendError: "response_too_large",
      });
      await expect(page.locator(".usage-problem")).toContainText(
        "Слишком много данных для одного ответа: выберите проект или период короче",
      );
      // The switches stay, since they are the way out.
      await expect(page.getByRole("group", { name: "Разбивка" })).toBeVisible();
      await capture(page, info, "too-large");
    });
  });
}

const forecastSizes = [
  ...sizes,
  { width: 1024, height: 900 },
  { width: 1200, height: 900 },
] as const;

async function expectWholeForecastWords(forecasts: Locator) {
  await expect(
    await forecasts.evaluateAll((items) =>
      items.flatMap((item) => {
        const walker = document.createTreeWalker(item, NodeFilter.SHOW_TEXT);
        const broken: string[] = [];
        const range = document.createRange();
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
          if (node.parentElement?.closest(".visually-hidden")) continue;
          for (const word of (node.textContent ?? "").matchAll(/\S+/gu)) {
            range.setStart(node, word.index);
            range.setEnd(node, word.index + word[0].length);
            if (range.getClientRects().length > 1) broken.push(word[0]);
          }
        }
        return broken;
      }),
    ),
  ).toEqual([]);
}

const spendFrames = [
  { locale: "ru", width: 390, height: 844 },
  { locale: "en", width: 390, height: 844 },
  { locale: "ru", width: 1024, height: 900 },
  { locale: "ru", width: 1200, height: 900 },
  { locale: "ru", width: 1440, height: 900 },
  { locale: "en", width: 1440, height: 900 },
  { locale: "ru", width: 2560, height: 1440 },
] as const;

for (const { locale, width, height } of spendFrames) {
  test(
    `ADE-1149 Overview Usage in ${locale} at ${width}px`,
    { tag: "@webkit" },
    async ({ page }, info) => {
      const ru = locale === "ru";
      await page.setViewportSize({ width, height });
      await page.addInitScript((language) => {
        localStorage.setItem("ade.ui.language.v1", language);
      }, locale);
      const fixture = overviewFixture();
      fixture.spend = {
        ...fixture.spend,
        total: {
          counted_tokens: 1_600_000,
          sessions: 29,
          tokens: {
            ...measures.tokens,
            input_tokens: 900_000,
            output_tokens: 300_000,
            cache_write_tokens: 400_000,
            cache_read_tokens: 400_000,
          },
          equivalent: {
            ...measures.equivalent,
            state: "partial",
            amount_micros: 20_300_000,
            unpriced_tokens: 380_000,
          },
        },
        rows: (
          [
            {
              key: {
                kind: "model",
                client: "claude_code",
                model: "claude-opus-5-5",
              },
              counted: 701_000,
              sessions: 14,
              price: 14_200_000,
              reads: 175_000,
            },
            {
              key: { kind: "model", client: "codex", model: "gpt-5.6-sol" },
              counted: 595_000,
              sessions: 11,
              price: 6_100_000,
              reads: 149_000,
            },
            {
              key: {
                kind: "model",
                client: "antigravity",
                model: "gemini-4-neon-xhigh",
              },
              counted: 304_000,
              sessions: 4,
              price: 0,
              reads: 76_000,
            },
          ] as const
        ).map(
          ({
            key,
            counted,
            sessions,
            price,
            reads,
          }): (typeof spend.rows)[number] => ({
            key,
            counted_tokens: counted,
            sessions,
            tokens: {
              ...measures.tokens,
              input_tokens: counted,
              output_tokens: 0,
              cache_read_tokens: reads,
            },
            equivalent: {
              ...measures.equivalent,
              state: price > 0 ? "priced" : "none",
              amount_micros: price,
              unpriced_tokens: price > 0 ? 0 : counted + reads,
            },
            rate_ids: [],
          }),
        ),
      };
      // The same external usage can contribute to a configured share without
      // establishing how much work this project used on an uncapped account.
      fixture.limits.accounts = fixture.limits.accounts.map(
        (account, index) => {
          const reading = account.reading;
          if (reading.state !== "fresh")
            throw new Error("Expected fresh fixture");
          const used = index === 0 ? 57 : 45;
          const week = overviewWindow("week", used);
          return {
            ...account,
            place: "bound",
            reading: { ...reading, windows: [week] },
            projects: [
              {
                project_id: projectId,
                name: fixture.project.name,
                relations: ["bound", "used"],
                share: {
                  basis: "observed",
                  inferred_end: false,
                  attributed_percent: used,
                  limit_percent: index === 0 ? 70 : null,
                  gate: {
                    state: index === 0 ? "under" : "none",
                    percent: used,
                    window: week.name,
                    resets_at: week.resets_at,
                  },
                },
              },
            ],
          };
        },
      );
      await addCoreBridge(page, coreBridge, fixture);
      await page.goto(`/?project=${projectId}`);
      await expectColumns(page);
      const limits = page.locator('.ov-grid > [data-block="limits"]');
      const capped = limits
        .locator("[data-account]")
        .filter({ hasText: "Claude Code 1" });
      const uncapped = limits
        .locator("[data-account]")
        .filter({ hasText: "Codex 2" });
      const share = ru
        ? "Занято 57 % недели из 70 %, отведённых проекту. Работа вне adehq тоже считается."
        : "57% of the week is taken out of the 70% set for this project. Work outside adehq counts too.";
      await expect(capped.getByText(share, { exact: true })).toBeVisible();
      if (ru && width === 1440)
        await captureAt(limits, info, "ade-1209-ru-limits-with-share");
      await expect(uncapped.locator(".ov-limit-window")).toHaveCount(1);
      await expect(
        uncapped.locator(".ov-limit-text").filter({
          hasText: ru
            ? /отведённых проекту|Этот проект израсходовал/u
            : /set for this project|This project used/u,
        }),
      ).toHaveCount(0);
      const card = page.locator(".ov-spend");
      const frame = (state: string) => {
        const name = "ade-1149-1209-" + locale + "-" + state;
        return width === 390
          ? capture(page, info, name)
          : captureAt(card, info, name);
      };
      const button = card.locator(".ov-disclosure-hit");
      const summary = card.locator(".ov-spend-summary");
      await expect(button).toHaveAttribute("aria-expanded", "false");
      await expectSpendSummary(
        summary,
        ru ? "1,6 млн токенов" : "1.6M tokens",
        ["Claude Opus 5.5", "GPT-5.6 Sol", "Gemini 4 Neon (XHigh)"],
        width >= 1440 ? 3 : width === 390 ? 1 : 0,
        locale,
      );
      await expect(card.getByRole("table")).toBeHidden();
      await expect(page.locator('[data-block="models"]')).toHaveCount(0);
      if (width > 390) await expect(page.locator("#projects")).toBeVisible();
      if (width !== 2560) await frame("collapsed");
      await button.press("Enter");
      const table = card.getByRole("table");
      await expect(table.getByRole("rowheader")).toHaveText([
        /Claude Opus 5\.5.*44\s?%/u,
        /GPT-5\.6 Sol.*37\s?%/u,
        /Gemini 4 Neon \(XHigh\).*19\s?%/u,
        ru ? "Всего" : "Total",
      ]);
      await expect(table.locator("tbody tr > td:nth-child(3)")).toHaveText([
        "14",
        "11",
        "4",
      ]);
      await expect(card.locator(".usage-kinds")).toBeHidden();
      await card
        .getByRole("button", { name: ru ? "По ценам API" : "At API prices" })
        .press("Enter");
      await expect(card.locator(".ov-price-explanation")).toContainText(
        ru ? /Без цены 19\s% токенов\./u : "19% of tokens have no price.",
      );
      await card.locator("summary").press("Enter");
      await expect(card.locator(".usage-kinds dd")).toHaveCount(4);
      await expect(card.locator(".usage-kinds").first()).toBeVisible();
      await expectWholeForecastWords(
        card.locator(
          ".ov-spend-table th, .ov-spend-table td, .ov-price-explanation, .usage-kinds",
        ),
      );
      await frame("open");

      if (width === 1440) {
        await card
          .getByRole("link", { name: ru ? "Весь расход" : "All usage" })
          .click();
        await expect(page).toHaveURL(/[?&]section=limits(&|$)/);
        const account = page
          .locator("[data-account]")
          .filter({ hasText: "Claude Code 1" });
        await opener(account).click();
        await expect(
          page
            .locator(".usage-account-detail")
            .getByText(share, { exact: true }),
        ).toBeVisible();
      }
    },
  );
}

for (const viewport of forecastSizes) {
  test.describe(`limit forecasts and calendar usage at ${String(viewport.width)}px`, () => {
    test.use({ viewport });

    test("captures partial project spend and omits an unreported balance", async ({
      page,
    }, info) => {
      const fixture = overviewFixture();
      await addCoreBridge(page, coreBridge, {
        ...fixture,
        limits: {
          ...fixture.limits,
          accounts: fixture.limits.accounts.map((item) => ({
            ...item,
            metered: item.account_id === codexId,
          })),
        },
        spend: {
          ...fixture.spend,
          total: {
            ...measures,
            equivalent: {
              ...measures.equivalent,
              state: "partial",
              amount_micros: 660_000,
              unpriced_tokens: 234,
            },
          },
        },
      });

      await page.goto(`/?project=${projectId}`);
      await expectColumns(page);
      if (viewport.width > 390)
        await expect(page.locator("#projects")).toBeVisible();
      const card = page.locator(".ov-spend");
      await expectWholeForecastWords(card.locator(".ov-row-summary"));
      await card.getByRole("button", { name: /^Расход/ }).click();
      const total = card.locator("tfoot [data-price] > [aria-hidden]");
      await expect(total).toHaveText(/^от 0,66\s\$/);
      await expectWholeForecastWords(
        card.locator(".ov-row-summary, .ov-spend-table th, .ov-spend-table td"),
      );
      await captureAt(card, info, "overview-spend-partial");

      await open(page, "section=limits");
      await expectColumns(page);
      const codex = page.locator(`[data-account="${codexId}"]`);
      await opener(codex).click();
      const detail = page.locator(".usage-account-detail");
      await expect(
        detail.locator(".usage-observations, .usage-budget"),
      ).toHaveCount(0);
      await expect(detail).not.toContainText(
        "Провайдер не сообщает баланс и расчётный период.",
      );
      await expectWholeForecastWords(detail);
      await captureAt(detail, info, "limits-subscription-balance");
    });

    test("captures the demo forecast details, project card and calendar period", async ({
      page,
    }, info) => {
      await open(page, "section=limits");
      await opener(accountRow(page, "claude-1")).click();
      const forecast = page.locator(".usage-account-detail [data-forecast]");
      await expect(forecast).toHaveCount(3);
      for (const verdict of [
        "runs_out_before_reset",
        "lasts_until_reset",
        "not_enough_data",
      ]) {
        await expect(
          page.locator(`.usage-account-detail [data-forecast="${verdict}"]`),
        ).toBeInViewport();
      }
      await expect(
        forecast.filter({ hasText: "темп 40 % в час" }),
      ).toContainText("по замерам за 45 мин");
      await expect(
        forecast.filter({ hasText: "Хватит до сброса" }),
      ).toContainText("расход почти не растёт, по замерам за 60 мин");
      await expect(
        forecast.getByText("Темп менялся, поэтому оценка приблизительная", {
          exact: true,
        }),
      ).toBeVisible();
      await expectWholeForecastWords(forecast);
      if (viewport.width >= 1200)
        await expect(page.locator(".sections")).toBeVisible();
      await capture(page, info, "limits-forecast");

      if (!(await accountRow(page, "codex-1").isVisible()))
        await fold(page, "accounts").click();
      await opener(accountRow(page, "codex-1")).click();
      const detail = page.locator(".usage-account-detail");
      await expect(
        detail.getByText("Пропуск между замерами", { exact: true }),
      ).toBeVisible();
      await expect(
        detail.locator(".usage-observations, .usage-budget"),
      ).toHaveCount(0);
      await expect(detail).not.toContainText(
        /Баланс у провайдера|Расчётный период|недоступен \(провайдер не сообщает\)/,
      );
      await expect(detail.locator("[data-spend-cap]")).toContainText(
        /Бюджет.+25,00.+последние 7 дней/,
      );
      await expectWholeForecastWords(
        detail.locator("[data-forecast], .usage-budget, [data-spend-cap]"),
      );
      await captureAt(detail, info, "limits-budget-boundary");

      await page.goto("/?project=demo-lotos");
      if (viewport.width >= 1024)
        await expect(page.locator("#projects")).toBeVisible();
      const limits = page.getByRole("region", { name: "Лимиты проекта" });
      const account = limits.locator('[data-account="demo-account-claude-1"]');
      await expect(
        account,
        "a working account is visible with the idle group folded",
      ).toBeVisible();
      const cardForecast = account.locator("[data-forecast]").first();
      await expect(cardForecast).toBeVisible();
      await expect(cardForecast.locator('[aria-hidden="true"]')).toHaveText(
        /^кончится /,
      );
      await expect(account.locator(".ov-limit-reset")).toBeVisible();
      await expect(
        limits.locator('[data-account="demo-account-codex-1"] .ov-limit-reset'),
      ).toHaveCount(2);
      await expectWholeForecastWords(account.locator("[data-forecast]"));
      await captureAt(account, info, "overview-forecast");

      await open(page, "section=limits&by=project");
      await page.getByRole("button", { name: "Месяц", exact: true }).click();
      const month = page.getByRole("combobox", { name: "Месяц" });
      const selectedPeriod = () =>
        new URL(page.url()).searchParams.get("period") ?? "";
      await expect(page).toHaveURL(/[?&]period=\d{4}-\d{2}(&|$)/);
      const current = selectedPeriod();
      expect(current).toMatch(/^\d{4}-\d{2}$/);
      await month.click();
      const previousOption = page
        .getByRole("listbox", { name: "Месяц" })
        .getByRole("option")
        .nth(1);
      const previousLabel = await previousOption.innerText();
      await previousOption.click();
      await expect(month).toContainText(previousLabel);
      const previous = selectedPeriod();
      expect(previous).toMatch(/^\d{4}-\d{2}$/);
      expect(previous < current).toBe(true);
      await expect(page).toHaveURL(new RegExp(`[?&]period=${previous}(&|$)`));
      await page.reload();
      await expect(month).toContainText(previousLabel);
      const coverage = page.locator(".usage-month-coverage");
      await expect(coverage).toContainText("Первая и последняя запись");
      await expect(coverage).not.toContainText("Месяцы считаются по UTC");
      await expectWholeForecastWords(coverage);
      if (viewport.width === 390) {
        const prices = page.locator(
          '.usage-list [data-price] > [aria-hidden="true"]',
        );
        await expect(prices.filter({ hasText: /^от /u }).first()).toBeVisible();
        await expect(prices.filter({ hasText: /^≥/u })).toHaveCount(0);
      }
      await capture(page, info, "spend-calendar-month");

      const split = page.getByRole("group", { name: "Разбивка" });
      await split.getByRole("button", { name: "Матрица", exact: true }).click();
      const matrix = page.getByRole("region", { name: "Проекты × аккаунты" });
      await expect(
        matrix.getByRole("rowheader", { name: "Итого" }),
      ).toBeVisible();
      await expect(
        matrix.getByRole("rowheader", { name: "Лотос" }),
      ).toBeVisible();
      await matrix
        .getByRole("button", { name: "Сортировать: API-аккаунты первыми" })
        .click();
      const apiColumn = matrix.getByRole("columnheader").nth(2);
      await expect(apiColumn).toContainText("claude-old");
      await expect(apiColumn).toHaveCSS("text-align", "end");
      await apiColumn.getByRole("button").click();
      await expect(apiColumn).toHaveAttribute("aria-sort", "descending");
      await expect(apiColumn.getByRole("button")).not.toHaveAttribute(
        "aria-pressed",
      );
      await expect(apiColumn.getByRole("button")).toHaveCSS(
        "background-color",
        "rgba(0, 0, 0, 0)",
      );
      const scrolling = matrix.locator(".usage-matrix-scroll");
      if (viewport.width === 390) {
        await page.evaluate(() => document.fonts.ready);
        const firstAccountFits = () =>
          apiColumn.evaluate((header) => {
            const scroll = header.closest(".usage-matrix-scroll");
            const project = header.parentElement?.firstElementChild;
            if (!scroll || !project) return false;
            const visible = scroll.getBoundingClientRect();
            const account = header.getBoundingClientRect();
            return (
              scroll.scrollLeft === 0 &&
              project.getBoundingClientRect().right <= account.left &&
              account.right <= visible.left + scroll.clientWidth
            );
          });
        await expect.poll(firstAccountFits).toBe(true);
      }
      if (
        await scrolling.evaluate(
          (element) => element.scrollWidth > element.clientWidth,
        )
      ) {
        await expect(
          matrix.getByText(
            "Прокрутите таблицу вправо, чтобы увидеть остальные аккаунты.",
          ),
        ).toBeVisible();
      }
      await expect(matrix.getByText(/^≥/u)).toHaveCount(0);
      const firstProject = matrix.locator(".usage-matrix-project").first();
      await expect(firstProject).toHaveText("Старый сайт");
      const wholeProjectName = () =>
        firstProject.evaluate((name) => {
          const scroll = name.closest(".usage-matrix-scroll");
          if (!scroll) return false;
          const range = document.createRange();
          range.selectNodeContents(name);
          const word = range.getBoundingClientRect();
          const viewport = scroll.getBoundingClientRect();
          return (
            word.left >= Math.max(viewport.left, 0) &&
            word.right <=
              Math.min(viewport.right, document.documentElement.clientWidth)
          );
        });
      await expect.poll(wholeProjectName).toBe(true);
      await scrolling.evaluate((element) => {
        element.scrollLeft += 120;
      });
      await expect.poll(wholeProjectName).toBe(true);
      await scrolling.evaluate((element) => {
        element.scrollLeft = 0;
      });
      await expectWholeForecastWords(matrix.locator("th, td, p"));
      await capture(page, info, "spend-matrix");
      await captureAt(scrolling, info, "spend-matrix-card3");

      await page
        .getByRole("link", { name: "Расход по моделям, ролям и видам задач" })
        .click();
      await split
        .getByRole("button", { name: "Виды задач", exact: true })
        .click();
      await expect(page.getByText("Всё время", { exact: true })).toBeVisible();
      const taskKinds = page.getByRole("table", { name: "Виды задач" });
      await expect(
        taskKinds.getByRole("rowheader", { name: "Разработка" }),
      ).toBeVisible();
      await expect(
        taskKinds.getByRole("rowheader", { name: "Исследования" }),
      ).toBeVisible();
      await expect(taskKinds.getByRole("cell").first()).toHaveText(
        /[1-9][0-9]*/,
      );
      await expect(page.getByRole("group", { name: "Период" })).toHaveCount(0);
      await expect(matrix).toHaveCount(0);
      await expectWholeForecastWords(taskKinds.locator("th, td"));
      await capture(page, info, "spend-task-kinds");
    });
  });
}

const parityClaudeId = "01a254bc-f780-7000-8000-133000000006";
const parityApiId = "01a254bc-f780-7000-8000-133000000004";
const unknownCodexId = "01a254bc-f780-7000-8000-133000000007";
const unknownApiId = "01a254bc-f780-7000-8000-133000000008";

const parityShotTime = "2026-12-18T13:24:17.987Z";
const parityWeekEnd = "2026-12-22T00:00:00.000Z";

function parityAccounts(): Common_usage_limits_result["accounts"] {
  const week = (percent: number) => ({
    ...overviewWindow("week", percent),
    resets_at: parityWeekEnd,
    ends_at: parityWeekEnd,
  });
  const fable = {
    ...week(0),
    name: "seven_day_scoped.1",
    model: "Fable",
  };
  return [
    {
      ...limits.accounts[0]!,
      account_id: parityClaudeId,
      client: "claude_code",
      label: "Claude",
      reading: {
        state: "fresh",
        source: "claude_usage_control",
        read_at: parityShotTime,
        completeness: "complete",
        headline: fable.name,
        windows: [fable],
      },
    },
    {
      ...limits.accounts[0]!,
      label: "Codex",
      reading: {
        state: "fresh",
        source: "codex_app_server",
        read_at: parityShotTime,
        completeness: "complete",
        headline: "seven_day",
        windows: [week(80)],
      },
      codex_credits: { balance: 635.711103, unlimited: false },
      codex_reset_grants: {
        available_count: 1,
        earliest_reported_expires_at: "2026-12-26T06:16:39.000Z",
      },
    },
    {
      ...limits.accounts[0]!,
      account_id: parityApiId,
      client: "claude_code",
      label: "API",
      kind: "api_key",
      reading: { state: "none", why: "probe_not_eligible" },
      api_grant: {
        observed_at: parityShotTime,
        expires_at: "2026-12-19T00:00:00.000Z",
        remaining_usd: 15.85,
        spent_usd: 184.14397,
        spend_usd_per_day: 8.66,
      },
    },
    {
      ...limits.accounts[0]!,
      account_id: unknownApiId,
      client: "claude_code",
      label: "API 2",
      kind: "api_key",
      is_default: false,
      reading: { state: "none", why: "probe_not_eligible" },
    },
    {
      ...limits.accounts[0]!,
      account_id: unknownCodexId,
      label: "Codex 2",
      is_default: false,
      reading: { state: "none", why: "signed_out" },
    },
  ];
}

function observation(panel: Locator, label: string) {
  return panel
    .locator(".usage-observation")
    .filter({ has: panel.page().getByText(label, { exact: true }) })
    .locator("dd");
}

const parityLabels = {
  en: {
    week: "Week (Fable)",
    credits: "Codex credits",
    resets: "Full resets",
    resetExpiry: "Full resets expire",
    budget: "Budget:",
    noData: "No data",
    noRecordedSpend: "No spend recorded for this period",
    remaining: "Remaining",
    spent: "Spent",
    grantExpiry: "Credits expire",
    pace: "Daily spend",
    updated: "Updated",
    other: "Other limits",
    projects: "Projects",
    signedOut: "Not signed in: limits will appear after sign-in",
  },
  ru: {
    week: "Неделя (Fable)",
    credits: "Кредиты Codex",
    resets: "Полные сбросы",
    resetExpiry: "Сбросы действуют до",
    budget: "Бюджет:",
    noData: "нет данных",
    noRecordedSpend: "Записей о расходе за этот период нет",
    remaining: "Осталось",
    spent: "Потрачено",
    grantExpiry: "Кредиты действуют до",
    pace: "Расход в день",
    updated: "Обновлено",
    other: "Другие лимиты",
    projects: "Проекты",
    signedOut: "Аккаунт не вошёл: лимиты появятся после входа",
  },
} as const;

async function openParity(
  page: Page,
  locale: keyof typeof parityLabels,
  accounts = parityAccounts(),
) {
  await page.clock.setFixedTime(new Date(parityShotTime));
  await page.addInitScript((language) => {
    localStorage.setItem("ade.ui.language.v1", language);
  }, locale);
  await openCore(page, "section=limits", {
    accounts: accounts.map((item) => ({
      ...account(item.account_id, item.client, item.label),
      kind: item.kind,
      is_default: item.is_default,
    })),
    limits: { ...limits, as_of: parityShotTime, accounts },
    spend: limitsLedger([], 0, { asOf: parityShotTime }),
  });
}

async function addParityBudgets(page: Page, accountIds: string[]) {
  const projects: Common_UsageLimitsProject[] = [
    {
      project_id: projectId,
      name: project.name,
      relations: ["saved"],
      spend_cap: { amount_minor: 2500, currency: "USD", period: "week" },
    },
  ];
  await page.evaluate(
    ({ accountIds, projects }) => {
      const { ADE_BRIDGE } = window as unknown as { ADE_BRIDGE: Bridge };
      ADE_BRIDGE.limitsProjects(accountIds, projects);
    },
    { accountIds, projects },
  );
  for (const id of accountIds) {
    await expect(
      opener(page.locator(`[data-account="${id}"]`)),
    ).toHaveAttribute("aria-expanded", "false");
  }
}

for (const viewport of forecastSizes) {
  test.describe(`Limits provider observations at ${String(viewport.width)}px`, () => {
    test.use({ viewport, timezoneId: "UTC" });

    for (const locale of ["ru", "en"] as const) {
      test(`shows captured provider observations in ${locale}`, async ({
        page,
      }, info) => {
        const labels = parityLabels[locale];
        const shortDate = (value: string) =>
          new Intl.DateTimeFormat(locale, {
            day: "numeric",
            month: "short",
            hour: "2-digit",
            minute: "2-digit",
            hourCycle: "h23",
            timeZone: "UTC",
          }).format(new Date(value));
        const money = (value: number) =>
          new Intl.NumberFormat(locale, {
            style: "currency",
            currency: "USD",
          }).format(value);
        await openParity(page, locale);
        await expectColumns(page);
        const row = (id: string) => page.locator(`[data-account="${id}"]`);
        const codex = row(codexId);
        const claude = row(parityClaudeId);
        const api = row(parityApiId);
        const unknownApi = row(unknownApiId);
        const signedOut = row(unknownCodexId);
        await expect(api.locator("[data-account-status]")).toHaveText(
          locale === "ru" ? "Оплата по ключу" : "Paid by API key",
        );
        for (const period of ["week", "five_hour"])
          await expect(
            api.locator(`[data-period="${period}"] .limits-period-windows`),
          ).toHaveText(locale === "ru" ? "нет" : "none");
        await expect(api).not.toContainText(
          locale === "ru" ? "Лимит неизвестен" : "Limit unknown",
        );
        await expect(api.locator(".ov-bar")).toHaveCount(0);

        await expect(claude.locator("[data-model-summary]")).toHaveCount(0);
        await expect(signedOut).toContainText(labels.signedOut);
        await expect(
          page.locator("[data-account] .usage-observations"),
        ).toHaveCount(0);
        for (const item of [claude, codex, api, unknownApi, signedOut])
          await expect(opener(item)).toHaveAttribute("aria-expanded", "false");
        const rows = page.locator("[data-account]");
        await expect(rows).toHaveCount(5);
        for (const [index, id] of [
          parityClaudeId,
          parityApiId,
          unknownApiId,
          codexId,
          unknownCodexId,
        ].entries())
          await expect(rows.nth(index)).toHaveAttribute("data-account", id);
        const table = page.locator(".usage-limits-table");
        if (viewport.width === 390) {
          await expect(
            page.locator(".usage-list > ul > [data-account]"),
          ).toHaveCount(5);
          await expectWholeForecastWords(
            signedOut.locator("[data-account-status]"),
          );
        } else {
          const headers = table.getByRole("columnheader");
          await expect(headers).toHaveText(
            locale === "ru"
              ? ["Аккаунт", "Сейчас", "Неделя, осталось", "5 часов, осталось"]
              : ["Account", "Now", "Week remaining", "5 hours remaining"],
          );
          await expect(
            table.getByRole("columnheader", { name: labels.other }),
          ).toHaveCount(0);
          await expect(
            table.getByRole("columnheader", { name: labels.projects }),
          ).toHaveCount(0);
          await expect(table.locator('[data-column="spend"]')).toHaveCount(0);
        }
        await capture(page, info, `parity-${locale}-rows`);

        const detail = page.locator(".usage-account-detail");
        await opener(claude).click();
        await expect(
          detail.locator('[data-window="seven_day_scoped.1"]'),
        ).toContainText(labels.week);
        await expect(
          detail.locator('[data-window="seven_day_scoped.1"] time'),
        ).toHaveText(shortDate(parityWeekEnd));
        await expectWholeForecastWords(detail.locator(".usage-window-name"));
        await captureAt(detail, info, `parity-${locale}-claude`);
        await opener(codex).click();
        await expect(observation(detail, labels.credits)).toHaveText(
          /635[.,]71$/u,
        );
        await expect(observation(detail, labels.resets)).toHaveText("1");
        await expect(observation(detail, labels.resetExpiry)).toHaveText(
          shortDate("2026-12-26T06:16:39.000Z"),
        );
        await expectWholeForecastWords(detail.locator(".usage-observations"));
        await captureAt(detail, info, `parity-${locale}-codex`);
        await opener(api).click();
        await expect(observation(detail, labels.remaining)).toHaveText(
          money(15.85),
        );
        await expect(observation(detail, labels.spent)).toHaveText(
          money(184.14397),
        );
        await expect(observation(detail, labels.grantExpiry)).toHaveText(
          shortDate("2026-12-19T00:00:00.000Z"),
        );
        await expect(observation(detail, labels.pace)).toHaveText(money(8.66));
        await expect(detail.locator(".usage-observation")).toHaveCount(4);
        await expect(detail).not.toContainText(labels.updated);
        await expectWholeForecastWords(detail.locator(".usage-observations"));
        await opener(unknownApi).click();
        await expect(detail.locator(".usage-observation")).toHaveCount(0);
        await expect(detail).not.toContainText(
          /запустите сессию|start a session/iu,
        );
        await opener(unknownApi).click();
        await addParityBudgets(page, [parityApiId, unknownApiId]);
        await opener(api).click();
        await expect(detail.locator("[data-spend-cap]")).toContainText(
          money(25),
        );
        await expect(detail).not.toContainText(labels.updated);
        await expect(detail.locator(".usage-observation")).toHaveCount(4);
        await expect(detail.locator(".usage-budget")).toHaveCount(0);
        await expect(detail.getByRole("button")).toHaveCount(0);
        await expect(detail).not.toContainText(
          /запустите сессию|start a session/iu,
        );
        await captureAt(detail, info, `parity-${locale}-api`);
        await opener(unknownApi).click();
        await expect(detail.locator("[data-spend-cap]")).toContainText(
          money(25),
        );
        await expect(detail).not.toContainText(labels.noData);
        await expect(detail).not.toContainText(labels.updated);
        await expect(detail.getByRole("button")).toHaveCount(0);
      });

      test(`opens an API account with a linked project and no cap in ${locale}`, async ({
        page,
      }, info) => {
        const linkedProject: Common_UsageLimitsProject = {
          project_id: projectId,
          name: project.name,
          relations: ["saved"],
        };
        const accounts = parityAccounts().map((item) =>
          item.account_id === parityApiId
            ? { ...item, projects: [linkedProject] }
            : item,
        );
        await openParity(page, locale, accounts);
        await expectColumns(page);

        const row = page.locator(`[data-account="${parityApiId}"]`);
        await expect(opener(row)).toHaveAttribute("aria-expanded", "false");
        await opener(row).click();
        await expect(opener(row)).toHaveAttribute("aria-expanded", "true");
        const detail = page.locator(".usage-account-detail");
        const listed = detail.locator(".usage-projects li");
        await expect(listed).toHaveCount(1);
        await expect(listed).toContainText(linkedProject.name);
        await expect(listed).toContainText(
          locale === "ru" ? "сохранён у роли" : "saved for a role",
        );
        await expect(
          detail.locator(".usage-windows, [data-spend-cap]"),
        ).toHaveCount(0);
        await captureAt(detail, info, `parity-${locale}-api-project`);
      });

      if (viewport.width === 390) {
        test(`keeps other years and distinguishes a small positive credit balance in ${locale}`, async ({
          page,
        }) => {
          const labels = parityLabels[locale];
          const accounts = parityAccounts().map((item) => {
            if (item.account_id === codexId) {
              return {
                ...item,
                codex_credits: { balance: 0.004, unlimited: false },
                codex_reset_grants: {
                  available_count: 1,
                  earliest_reported_expires_at: "2027-01-02T06:16:00.000Z",
                },
              };
            }
            if (item.api_grant) {
              return {
                ...item,
                api_grant: {
                  ...item.api_grant,
                  expires_at: "2027-12-18T00:00:00.000Z",
                  observed_at: "2025-12-18T13:24:00.000Z",
                },
              };
            }
            return item;
          });
          await openParity(page, locale, accounts);
          const codex = page.locator(`[data-account="${codexId}"]`);
          const api = page.locator(`[data-account="${parityApiId}"]`);
          const detail = page.locator(".usage-account-detail");
          await opener(codex).click();
          await expect(observation(detail, labels.credits)).toHaveText(
            locale === "ru" ? "< 0,01" : "< 0.01",
          );
          await expect(observation(detail, labels.resetExpiry)).toHaveText(
            /2027.*06:16/u,
          );
          await opener(api).click();
          await expect(observation(detail, labels.grantExpiry)).toHaveText(
            /2027.*00:00/u,
          );
          await expect(api).not.toContainText(labels.updated);
          await expect(detail).not.toContainText(labels.updated);
        });
      }
    }
  });
}

// ---------------------------------------------- ADE-517: the pace near a limit

type LimitsRow = Common_usage_limits_result["accounts"][number];
type PaceReason = NonNullable<LimitsRow["pace"]>["reasons"][number];

const paceLong = "01a254bc-f780-7000-8000-517000000001";
const paceKept = "01a254bc-f780-7000-8000-517000000002";
const paceFree = "01a254bc-f780-7000-8000-517000000003";
const paceKey = "01a254bc-f780-7000-8000-517000000004";
const paceWeek = "01a254bc-f780-7000-8000-517000000005";
const paceUnknown = "01a254bc-f780-7000-8000-517000000006";
const paceOlder = "01a254bc-f780-7000-8000-517000000007";
const paceGroup = "01a254bc-f780-7000-8000-517000000008";

const paceSoon = "2026-12-18T16:10:00.000Z";
const paceRunsOut = "2026-12-20T09:00:00.000Z";

function paceAccounts(): LimitsRow[] {
  const window = (
    kind: "five_hour" | "week",
    percent: number,
    room: number | undefined,
    reset: string | null = kind === "week" ? parityWeekEnd : paceSoon,
  ): Common_UsageLimitWindow => ({
    name: kind === "week" ? "seven_day" : "five_hour",
    class: kind,
    used_percent: percent,
    reached: false,
    resets_at: reset,
    window_minutes: kind === "week" ? 10_080 : 300,
    ends_at: reset,
    ends_by: reset === null ? "none" : "reset",
    state: "current",
    forecast: { verdict: "not_enough_data" },
    ...(room === undefined ? {} : { room_percent: room }),
  });
  const reason = (
    code: PaceReason["reason"],
    { name, used_percent, resets_at }: Common_UsageLimitWindow,
  ): PaceReason => ({
    reason: code,
    window: name,
    used_percent: used_percent ?? 100,
    until: resets_at,
  });
  const row = (
    id: string,
    client: LimitsRow["client"],
    label: string,
    windows: Common_UsageLimitWindow[],
    reasons: PaceReason[] | null,
    own: Partial<LimitsRow> = {},
  ): LimitsRow => ({
    account_id: id,
    client,
    label,
    kind: "subscription",
    is_default: false,
    sign_in: "signed_in",
    reading: {
      state: "fresh",
      source:
        client === "codex"
          ? "codex_app_server"
          : client === "antigravity"
            ? "agy_usage"
            : "claude_usage_control",
      read_at: parityShotTime,
      completeness: "complete",
      // The core puts the window with the most use in the row.
      headline:
        windows.reduce<Common_UsageLimitWindow | null>(
          (most, item) =>
            (item.used_percent ?? 0) > (most?.used_percent ?? -1) ? item : most,
          null,
        )?.name ?? null,
      windows,
    },
    ...(reasons ? { pace: { mode: "slowed", reasons } } : {}),
    projects: [],
    ...own,
  });
  const full = window("five_hour", 99, 0);
  const nearly = window("week", 97.6, 0.4);
  // The account keeps 15% in reserve and 5% for work already started.
  const started = window("five_hour", 82, 0);
  const reserved = window("week", 85, 0);
  const lasting: Common_UsageLimitWindow = {
    ...window("week", 64, 34),
    // The same end as the reason gives, by another measure.
    forecast: {
      verdict: "runs_out_before_reset",
      rate_pp_per_hour: 0.8,
      sample_span_ms: 6 * 3_600_000,
      runs_out_at: "2026-12-20T10:24:00.000Z",
      uncertainty: "approximate",
    },
  };
  // An outdated reading carries no forecast.
  const { forecast: _, ...outdated } = window("week", 98.4, 0, null);
  const unknown: Common_UsageLimitWindow = {
    ...outdated,
    // A week from the reading: the latest the window can end.
    ends_at: "2026-12-25T11:02:00.000Z",
    ends_by: "length",
  };
  const group = (name: string, item: Common_UsageLimitWindow) => ({
    ...item,
    name,
  });
  const gemini = group("Gemini Models.weekly", window("week", 99, 0));
  return [
    row(
      paceLong,
      "claude_code",
      "Основной аккаунт Claude для ночной разработки и проверки большого проекта",
      [full, nearly],
      [
        reason("no_room", full),
        reason("high_risk_margin", nearly),
        reason("claude_week_spare", nearly),
      ],
    ),
    row(
      paceKept,
      "claude_code",
      "Claude запасной",
      [started, reserved],
      [reason("new_worker_room", started), reason("reserve_reached", reserved)],
    ),
    row(
      paceFree,
      "claude_code",
      "Claude свободный",
      [window("five_hour", 20, 78), window("week", 30, 68)],
      [],
    ),
    row(paceKey, "claude_code", "Claude API", [], null, {
      kind: "api_key",
      reading: { state: "none", why: "probe_not_eligible" },
    }),
    row(
      paceWeek,
      "codex",
      "Codex рабочий",
      [lasting],
      [{ ...reason("weekly_pace", lasting), runs_out_at: paceRunsOut }],
    ),
    row(
      paceUnknown,
      "codex",
      "Codex без времени сброса",
      [unknown],
      [reason("no_room", unknown)],
      {
        reading: {
          state: "stale",
          source: "codex_app_server",
          read_at: "2026-12-18T11:02:00.000Z",
          completeness: "complete",
          headline: unknown.name,
          windows: [unknown],
        },
      },
    ),
    // A core from before the pace.
    row(
      paceOlder,
      "codex",
      "Codex прежний",
      [window("week", 99, undefined)],
      null,
    ),
    row(
      paceGroup,
      "antigravity",
      "Antigravity",
      [gemini, group("Claude and GPT models.weekly", window("week", 20, 78))],
      [{ ...reason("no_room", gemini), some_models: true }],
    ),
  ];
}

/** What each opened account says, by the words of usage.md 2.8. */
const paceWords = {
  ru: (day: (value: string) => string) => ({
    stopped: "Новые агенты не запускаются",
    forecast: "Нет данных",
    otherModel: /adehq сначала выбирает другую модель/,
    someModels: /На некоторых моделях новые агенты не запускаются/,
    accounts: {
      [paceLong]: {
        rooms: ["Новым агентам места нет", "Новым агентам осталось < 1 %"],
        reasons: [
          "5 ч: осталось 1 %. Новые агенты здесь не запускаются до 16:10.",
          `Неделя: осталось 2 %. Важные задачи здесь не начинаются до ${day(parityWeekEnd)}: лимита может не хватить, чтобы их закончить.`,
          `Неделя: осталось 2 %. Если на другом аккаунте Claude осталось больше 50 %, новые агенты до ${day(parityWeekEnd)} сначала берут его.`,
        ],
      },
      [paceKept]: {
        rooms: ["Новым агентам места нет", "Новым агентам места нет"],
        reasons: [
          "5 ч: осталось 18 %, остаток оставлен начатой работе. Новые агенты здесь не запускаются до 16:10.",
          `Неделя: осталось 15 %, вы оставили этот остаток в запасе. Новые агенты здесь не запускаются до ${day(parityWeekEnd)}.`,
        ],
      },
      [paceFree]: {
        rooms: ["Новым агентам осталось 78 %", "Новым агентам осталось 68 %"],
        reasons: [],
      },
      [paceWeek]: {
        rooms: ["Новым агентам осталось 34 %"],
        reasons: [
          `При таком расходе недельный лимит кончится примерно ${day(paceRunsOut)}, раньше сброса ${day(parityWeekEnd)}. Новые агенты сначала берут другую подходящую модель, если она есть.`,
        ],
      },
      [paceUnknown]: {
        rooms: ["Новым агентам места нет"],
        reasons: [
          "Неделя: осталось 1 %. Новые агенты здесь не запускаются до сброса лимита.",
        ],
      },
      [paceOlder]: { rooms: [], reasons: [] },
      [paceGroup]: {
        rooms: ["Новым агентам места нет", "Новым агентам осталось 78 %"],
        reasons: [
          `Неделя (Gemini): осталось 1 %. Новые агенты на этих моделях не запускаются до ${day(parityWeekEnd)}.`,
        ],
      },
    },
  }),
  en: (day: (value: string) => string) => ({
    stopped: "New agents do not start",
    forecast: "No data",
    otherModel: /adehq tries another model first/,
    someModels: /New agents do not start on some models/,
    accounts: {
      [paceLong]: {
        rooms: ["No room for new agents", "< 1% left for new agents"],
        reasons: [
          "5h: 1% left. New agents do not start here until 16:10.",
          `Week: 2% left. Important tasks do not start here until ${day(parityWeekEnd)}: the limit may not be enough to finish them.`,
          `Week: 2% left. If another Claude account has more than 50% left, new agents take that one first until ${day(parityWeekEnd)}.`,
        ],
      },
      [paceKept]: {
        rooms: ["No room for new agents", "No room for new agents"],
        reasons: [
          "5h: 18% left, and it is kept for work already started. New agents do not start here until 16:10.",
          `Week: 15% left, and you keep it in reserve. New agents do not start here until ${day(parityWeekEnd)}.`,
        ],
      },
      [paceFree]: {
        rooms: ["78% left for new agents", "68% left for new agents"],
        reasons: [],
      },
      [paceWeek]: {
        rooms: ["34% left for new agents"],
        reasons: [
          `At this rate the weekly limit runs out at about ${day(paceRunsOut)}, before its reset ${day(parityWeekEnd)}. New agents take another suitable model first if there is one.`,
        ],
      },
      [paceUnknown]: {
        rooms: ["No room for new agents"],
        reasons: [
          "Week: 1% left. New agents do not start here until the limit resets.",
        ],
      },
      [paceOlder]: { rooms: [], reasons: [] },
      [paceGroup]: {
        rooms: ["No room for new agents", "78% left for new agents"],
        reasons: [
          `Week (Gemini): 1% left. New agents do not start on these models until ${day(parityWeekEnd)}.`,
        ],
      },
    },
  }),
};

/** Pieces of the pace that are cut, leave the page or lie on their row's text. */
const cutPace = (page: Page) =>
  page
    .locator("[data-slowed], [data-room], [data-slowdown]")
    .evaluateAll((items) =>
      items
        .filter((item) => {
          const box = item.getBoundingClientRect();
          const text = item.parentElement
            ?.querySelector(":scope > [data-account-status]")
            ?.getBoundingClientRect();
          return (
            item.scrollWidth > item.clientWidth + 1 ||
            box.left < 0 ||
            box.right > document.documentElement.clientWidth ||
            (item.matches("[data-slowed]") &&
              text !== undefined &&
              text.right > box.left &&
              text.bottom > box.top + 1 &&
              text.top < box.bottom - 1)
          );
        })
        .map((item) => item.textContent),
    );

for (const viewport of forecastSizes) {
  test.describe(`the pace near a limit at ${String(viewport.width)}px`, () => {
    test.use({ viewport, timezoneId: "UTC" });
    const narrow = viewport.width === 390;

    for (const locale of ["ru", "en"] as const)
      test(`says what slows an account down and what is left, in ${locale}`, async ({
        page,
      }, info) => {
        const day = new Intl.DateTimeFormat(locale, {
          day: "numeric",
          month: "short",
          hour: "2-digit",
          minute: "2-digit",
          hourCycle: "h23",
          timeZone: "UTC",
        });
        const words = paceWords[locale]((value) => day.format(new Date(value)));
        await openParity(page, locale, paceAccounts());
        await expect(page.locator("[data-account]")).toHaveCount(8);

        const row = (id: string) => page.locator(`[data-account="${id}"]`);
        const statuses = page.locator("[data-account-status]");
        await expect(statuses.filter({ hasText: words.stopped })).toHaveCount(
          3,
        );
        for (const id of [paceLong, paceKept, paceUnknown])
          await expect(row(id).locator("[data-account-status]")).toHaveText(
            words.stopped,
          );
        const adjustments = page.locator("[data-slowed]");
        await expect(adjustments).toHaveText([
          words.otherModel,
          words.someModels,
        ]);
        for (const id of [paceFree, paceKey, paceOlder])
          await expect(row(id).locator("[data-slowed]")).toHaveCount(0);
        await expect.poll(() => cutPace(page)).toEqual([]);
        await expectWholeForecastWords(statuses);
        await expectWholeForecastWords(adjustments);
        const left = async (item: Locator) =>
          Math.round((await item.boundingBox())!.x);
        const bar = (id: string) =>
          left(row(id).locator('[data-period="week"] .ov-bar').first());
        expect(await bar(paceKept)).toBe(await bar(paceFree));
        expect(await left(row(paceKept).locator("[data-account-status]"))).toBe(
          await left(row(paceFree).locator("[data-account-status]")),
        );
        const [status, until] = await Promise.all([
          row(paceKept).locator("[data-account-status]").boundingBox(),
          row(paceKept).locator(".limits-now > .muted").first().boundingBox(),
        ]);
        expect(until!.y).toBeGreaterThanOrEqual(status!.y + status!.height);
        const shotName = (name: string) => `pace-${name}-${locale}`;
        await capture(page, info, shotName("rows"));

        const detail = page.locator(".usage-account-detail");
        for (const [id, said] of Object.entries(words.accounts)) {
          await opener(row(id)).click();
          await expect(detail).toHaveCount(1);
          await expect(detail.locator("[data-room]")).toHaveText(said.rooms);
          await expect(detail.locator("[data-slowdown]")).toHaveText(
            said.reasons,
          );
          // One line says when the week runs out. The switch is not here yet.
          if (id === paceWeek || id === paceUnknown)
            await expect(detail.locator("[data-forecast]")).toHaveCount(0);
          else
            await expect(detail.locator("[data-forecast]").first()).toHaveText(
              words.forecast,
            );
          await expect(detail).not.toContainText(
            /замедление|без замедления|slowdown/iu,
          );
          await expect.poll(() => cutPace(page)).toEqual([]);
          await expectWholeForecastWords(
            detail.locator("[data-room], [data-slowdown]"),
          );
          const name = shotName(`account-${id.slice(-1)}`);
          if (narrow) await capture(page, info, name);
          else await captureAt(detail, info, name);
        }
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(viewport.width);
      });
  });
}

// ADE-549: a row names the group and keeps its reset underneath its bar.
for (const [width, locale] of [
  [390, "ru"],
  [1440, "ru"],
  [390, "en"],
] as const)
  test.describe(`whose limit a row shows, ${locale}-${String(width)}`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 900 },
      timezoneId: "UTC",
    });

    test("names the models of the window and keeps the reset on one line", async ({
      page,
    }, info) => {
      const ru = locale === "ru";
      await openParity(page, locale, paceAccounts());
      const row = (id: string) => page.locator(`[data-account="${id}"]`);
      if (width === 390) {
        const summary = (id: string) => row(id).locator(".limits-period");
        const gemini = summary(paceGroup).locator(
          '[data-window="Gemini Models.weekly"]',
        );
        await expect(gemini.locator(".usage-window-name")).toContainText(
          "Gemini",
        );
        await expect(gemini.locator("time")).toHaveText(
          ru ? "22 дек., 00:00" : "Dec 22, 00:00",
        );
        const reset = (id: string) => summary(id).locator("time").first();
        await expect(reset(paceUnknown)).toHaveText(
          ru ? "сброс не позже 25 дек., 11:02" : "resets by Dec 25, 11:02",
        );
        await expect(reset(paceKept)).not.toContainText("·");
        for (const id of [paceGroup, paceUnknown, paceKept, paceWeek])
          expect(
            await reset(id).evaluate((element) => {
              const range = document.createRange();
              range.selectNodeContents(element);
              return new Set(
                [...range.getClientRects()].map(({ top }) => Math.round(top)),
              ).size;
            }),
            `lines of ${id}`,
          ).toBe(1);
        await row(paceUnknown).scrollIntoViewIfNeeded();
      } else {
        const cells = (id: string) =>
          row(id).locator(".limits-period .usage-window-cell");
        const gemini = cells(paceGroup).filter({ hasText: "Gemini" });
        await expect(gemini).toHaveCount(1);
        await expect(gemini.locator(".usage-window-name")).toContainText(
          "Gemini",
        );
        await expect(gemini.locator("time")).toHaveText("22 дек., 00:00");
        await expect(
          cells(paceUnknown).getByText("сброс не позже 25 дек., 11:02", {
            exact: true,
          }),
        ).toBeVisible();
      }
      await expect.poll(() => cutPace(page)).toEqual([]);
      await capture(page, info, `549-rows-${locale}`);
    });
  });

test("ADE-1146 finds room and reset dates across Antigravity model groups", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1200, height: 900 });
  const early = "2026-12-18T14:00:00.000Z";
  const first = "2026-12-18T15:00:00.000Z";
  const late = "2026-12-22T00:00:00.000Z";
  const window = (
    group: string,
    kind: "week" | "five_hour",
    used: number,
    reset = late,
  ): Common_UsageLimitWindow => ({
    ...overviewWindow(kind, used),
    name: `${group}.${kind === "week" ? "weekly" : "5h"}`,
    resets_at: reset,
    ends_at: reset,
  });
  const gemini = "Gemini Models";
  const hosted = "Claude and GPT models";
  const grouped = (
    index: number,
    label: string,
    windows: Common_UsageLimitWindow[],
    pace?: LimitsRow["pace"],
  ): LimitsRow => ({
    ...limits.accounts[0]!,
    account_id: `01a254bc-f780-7004-8004-13300000111${index}`,
    client: "antigravity",
    label,
    sign_in: "signed_in",
    projects: [],
    reading: {
      state: "fresh",
      source: "agy_usage",
      read_at: parityShotTime,
      completeness: "complete",
      headline: windows[0]?.name ?? null,
      windows,
    },
    ...(pace ? { pace } : {}),
  });
  const exhausted = grouped(1, "Оба лимита кончились", [
    window(gemini, "week", 100),
    window(gemini, "five_hour", 100, early),
    window(hosted, "five_hour", 100, first),
  ]);
  const low = grouped(2, "Мало", [
    window(gemini, "week", 95),
    window(hosted, "week", 75),
  ]);
  const critical = grouped(3, "Почти кончился", [
    window(gemini, "week", 95),
    window(hosted, "week", 90),
  ]);
  const available = grouped(4, "Есть свободные модели", [
    window(gemini, "week", 100),
    window(hosted, "week", 20),
  ]);
  const pacedWindows = [window(gemini, "week", 98), window(hosted, "week", 98)];
  const paced = grouped(5, "Новые запуски остановлены", pacedWindows, {
    mode: "slowed",
    reasons: pacedWindows.map<PaceReason>(({ name }) => ({
      reason: "no_room",
      window: name,
      used_percent: 98,
      until: late,
      some_models: true,
    })),
  });
  await page.clock.setFixedTime(new Date(parityShotTime));
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await openCore(page, "section=limits", {
    limits: {
      ...limits,
      as_of: parityShotTime,
      visible_refresh: true,
      accounts: [exhausted, low, critical, available, paced],
    },
  });

  const row = ({ account_id }: LimitsRow) =>
    page.locator(`[data-account="${account_id}"]`);
  const summary = page.locator(".limits-overview");
  await expect(summary).toContainText("3 из 5");
  await expect(summary).toContainText(`«${exhausted.label}»`);
  await expect(summary.locator("time")).toHaveAttribute("datetime", first);
  for (const [account, text, tone] of [
    [exhausted, /^Кончился до /, "danger"],
    [low, "Мало", "warn"],
    [critical, "Почти кончился", "danger"],
    [available, "Можно работать", "ok"],
    [paced, "Новые агенты не запускаются", "danger"],
  ] as const) {
    const status = row(account).locator("[data-account-status]");
    await expect(status).toHaveText(text);
    await expect(status).toHaveAttribute("data-tone", tone);
  }
  await expect(row(available).locator("[data-slowed]")).toHaveText(
    "На некоторых моделях новые агенты не запускаются",
  );
  await expect(row(available).locator(".usage-percent")).toHaveText([
    "0 %",
    "80 %",
  ]);
});

for (const locale of ["ru", "en"] as const)
  test(`ADE-1146 explains deferred readings on the current core in ${locale}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    await page.addInitScript((language) => {
      localStorage.setItem("ade.ui.language.v1", language);
    }, locale);
    const cases = [
      [
        "qwen_code",
        { state: "none", why: "quota_only" },
        "Qwen Code сообщает лимит, только когда квота исчерпана",
        "Qwen Code reports a limit only once the quota is used up",
      ],
      [
        "claude_code",
        { state: "none", why: "claude_platform_unsupported" },
        "В Windows adehq пока не может прочитать лимиты Claude Code без сессии.",
        "adehq cannot read Claude Code limits without a session on Windows yet.",
      ],
      [
        "claude_code",
        { state: "none", why: "probe_blocked" },
        "Проверка приостановлена. Запустите сессию или обновите Claude Code.",
        "Limits check paused. Start a session or update Claude Code.",
      ],
      [
        "open_code2",
        { state: "none", why: "no_reading" },
        "Лимиты появятся после запуска агента",
        "Limits appear after an agent starts",
      ],
      [
        "open_code2",
        { state: "empty", source: "open_code2_console", read_at: now },
        "Пока нет данных о лимитах OpenCode.",
        "No limit data from OpenCode yet.",
      ],
    ] satisfies [LimitsRow["client"], LimitsRow["reading"], string, string][];
    const rows = cases.map(([client, reading, ru, en], index) => ({
      fixture: {
        ...limits.accounts[0]!,
        account_id: `01a254bc-f780-7004-8004-13300000112${index}`,
        label: `Account ${index + 1}`,
        client,
        sign_in: "signed_in",
        projects: [],
        reading,
      } satisfies LimitsRow,
      expected: locale === "ru" ? ru : en,
    }));
    const working = {
      ...rows[1]!.fixture,
      account_id: "01a254bc-f780-7004-8004-133000001128",
      label: "Working",
      reading: { state: "none", why: "no_reading" },
      renewal: { state: "working" },
    } satisfies LimitsRow;
    const retrying = {
      ...rows[1]!.fixture,
      account_id: "01a254bc-f780-7004-8004-133000001129",
      label: "Retrying",
      reading: { state: "none", why: "claude_probe_failed" },
    } satisfies LimitsRow;
    await openCore(page, "section=limits", {
      limits: {
        ...limits,
        visible_refresh: true,
        accounts: [...rows.map(({ fixture }) => fixture), working, retrying],
      },
    });
    const detail = page.locator(".usage-account-detail");
    const row = ({ account_id }: LimitsRow) =>
      page.locator(`[data-account="${account_id}"]`);
    for (const { fixture, expected } of rows) {
      const closed = row(fixture);
      await expect(closed).not.toContainText(expected);
      await expect(closed.locator(".limits-renewal, .ov-bar")).toHaveCount(0);
      await opener(closed).click();
      await expect(detail).toContainText(expected);
      await expect(
        detail.getByRole("button", { name: /Обновить|Refresh/u }),
      ).toHaveCount(0);
    }
    for (const fixture of [working, retrying]) {
      await opener(row(fixture)).click();
      await expect(detail).toContainText(
        locale === "ru"
          ? "Дополнительных сведений нет"
          : "No additional details",
      );
      await expect(row(fixture).locator(".limits-renewal")).toHaveCount(0);
    }
    expect(await asked(page, "account.read_limits")).toEqual([]);
  });

// The window on a Mac draws with WebKit; the switch is the same at every width.
test.describe("«Расход» without spend at 1440", () => {
  test.use({ viewport: { width: 1440, height: 900 } });

  test("the dimension switch keeps its place, so a press that lasts past the answer lands", async ({
    page,
    browserName,
  }) => {
    test.skip(browserName !== "webkit", "one browser presses the switch");
    const group = page.getByRole("group", { name: "Разбивка", exact: true });
    const option = (name: string) =>
      group.getByRole("button", { name, exact: true });
    const top = async () => (await group.boundingBox())?.y;
    const loading = page
      .locator(".usage")
      .getByText("Загружаем…", { exact: true });
    await openCore(page, "section=limits&by=project", {
      spend: { ...spend, rows: [] },
    });
    await expect(page.locator(".section-empty")).toContainText("Расхода нет");
    await expect(pressed(page, "Разбивка")).toHaveText("По проектам");
    const before = await top();
    expect(before).toBeDefined();

    // Another dimension is on its way: the switch stays where it was.
    await setHeld(page, true);
    await option("По аккаунтам").click();
    await expect(pressed(page, "Разбивка")).toHaveText("По аккаунтам");
    await expect(loading).toBeVisible();
    expect(await top()).toBe(before);

    // A press that begins now and ends after the answer is still a click.
    const box = await option("По моделям").boundingBox();
    if (!box) throw new Error("«По моделям» is not drawn");
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await setHeld(page, false);
    await expect(loading).toHaveCount(0);
    await expect(page.locator(".section-empty")).toBeVisible();
    await page.mouse.up();
    await expect(pressed(page, "Разбивка")).toHaveText("По моделям");
    expect(await top()).toBe(before);
  });
});

/** ADE-849: an OpenCode account in each of its states, and a Claude account just signed in. */
function openCodeFixture() {
  const rows = (
    [
      ["1", "open_code2", "OpenCode 1", "prepaid"],
      ["2", "open_code2", "OpenCode 2", "api_key"],
      ["3", "open_code2", "OpenCode 3", "subscription"],
      ["4", "open_code2", "OpenCode 4", "subscription"],
      ["5", "claude_code", "Claude Code 1", "subscription"],
    ] as const
  ).map(
    ([
      suffix,
      client,
      label,
      kind,
    ]): Common_usage_limits_result["accounts"][number] => ({
      account_id: `01a254bc-f780-7004-8004-13300000084${suffix}`,
      client,
      label,
      kind,
      is_default: false,
      sign_in: "configured",
      place: "saved",
      projects: [],
      reading: { state: "none", why: "no_reading" },
    }),
  );
  const [waiting, none, shown, unread, claude] = rows;
  if (!waiting || !none || !shown || !unread || !claude)
    throw new Error("Missing account fixture");
  const windows: Extract<
    Common_usage_limits_result["accounts"][number]["reading"],
    { windows: unknown }
  > = {
    state: "fresh",
    source: "open_code2_console",
    read_at: now,
    completeness: "unknown",
    headline: "OpenCode Go weekly",
    windows: [
      {
        name: "OpenCode Go weekly",
        class: "other",
        state: "current",
        used_percent: 25,
        reached: false,
        resets_at: null,
        window_minutes: null,
        ends_at: null,
        ends_by: "none",
      },
    ],
  };
  none.reading = { state: "none", why: "opencode_no_windows" };
  shown.reading = windows;
  unread.reading = {
    state: "empty",
    source: "open_code2_console",
    read_at: now,
  };
  return {
    waiting,
    none,
    shown,
    unread,
    claude,
    windows,
    setup: {
      accounts: rows.map((row) =>
        account(row.account_id, row.client, row.label),
      ),
      limits: { ...limits, accounts: rows },
    },
  };
}

test.describe("the limits of an OpenCode account at 390px", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test(
    "say which state it is in, and follow it without a reload",
    {
      tag: "@nightly-webkit",
      annotation: {
        type: "why-engines",
        description:
          "Words and reads are behaviour, checked in Chromium on the branch; a person sees them, so WebKit runs it at night.",
      },
    },
    async ({ page }, info) => {
      const { waiting, none, shown, unread, claude, windows, setup } =
        openCodeFixture();
      const noLimits = "OpenCode не сообщает лимиты этого аккаунта.";
      const second =
        "Так бывает, если оплата идёт с баланса, модель бесплатная или вход выполнен у другого провайдера.";
      // One bridge serves «Лимиты» and, after them, the project's card.
      const fixture = overviewFixture();
      await openCore(page, "section=limits", {
        ...fixture,
        ...setup,
        terminals: [],
        roles: [],
      });
      const row = ({ account_id }: { account_id: string }) =>
        page.locator(`[data-account="${account_id}"]`);
      const keyRow = row(none);
      await expect(keyRow.locator("[data-account-status]")).toHaveText(
        "Оплата по ключу",
      );
      for (const period of ["week", "five_hour"])
        await expect(
          keyRow.locator(`[data-period="${period}"] .limits-period-windows`),
        ).toHaveText("нет");
      await expect(keyRow).not.toContainText("Лимит неизвестен");
      for (const unknown of [waiting, unread, claude])
        await expect(row(unknown)).toContainText("Лимит неизвестен");
      await expect(row(none)).not.toContainText(second);
      await expect(row(shown).locator(".usage-percent")).toHaveCount(0);
      await opener(row(shown)).click();
      await expect(
        page.locator(".usage-account-detail .usage-percent"),
      ).toHaveText(/75\s?%/);
      for (const [account, reason] of [
        [waiting, "Лимиты появятся после запуска агента"],
        [none, noLimits],
        [unread, "Не удалось прочитать лимиты OpenCode"],
        [claude, "Ожидается первое чтение лимитов"],
      ] as const) {
        await opener(row(account)).click();
        await expect(page.locator(".usage-account-detail")).toContainText(
          reason,
        );
      }
      await opener(row(claude)).click();
      const reads = async () =>
        (await asked(page, "account.read_limits")).map(
          (args) => args.account_id,
        );
      await expect.poll(async () => (await reads()).length).toBe(4);
      await capture(page, info, "ade-849-states");
      await page.setViewportSize({ width: 1440, height: 900 });
      await expect(row(none)).not.toContainText(second);
      await opener(row(none)).click();
      await expect(page.locator(".usage-account-detail")).toContainText(
        noLimits,
      );
      await expect(page.locator(".usage-account-detail")).toContainText(second);
      await capture(page, info, "ade-849-states");
      await opener(row(none)).click();
      await page.setViewportSize({ width: 800, height: 900 });
      await capture(page, info, "ade-849-states");
      await page.setViewportSize({ width: 390, height: 844 });

      await opener(row(none)).click();
      await expect(page.locator(".usage-account-detail")).toContainText(second);
      await capture(page, info, "ade-849-no-limits-open");

      // The account's first agent starts under the open page.
      const [started] = fixture.terminals ?? [];
      if (!started?.agent) throw new Error("Missing terminal fixture");
      const terminal: Common_Terminal = {
        ...started,
        state: "starting",
        exit: null,
        accounts: [
          {
            client: "open_code2",
            account_id: waiting.account_id,
            resolved_by: "role",
          },
        ],
      };
      await emit(page, "terminals", "terminal.added", { terminal });
      const running = { ...terminal, state: "running" as const };
      await emit(page, "terminals", "terminal.updated", { terminal: running });
      await expect.poll(async () => (await reads()).length).toBe(5);
      expect((await reads()).at(-1)).toBe(waiting.account_id);
      // Another word of the same agent asks nothing more.
      await emit(page, "terminals", "terminal.updated", {
        terminal: { ...running, title: "OpenCode" },
      });

      // What the core then stores reaches the row by itself.
      const stored = (
        ...args: Parameters<Bridge["accountReading"]>
      ): Promise<void> =>
        page.evaluate((next) => {
          (
            window as unknown as { ADE_BRIDGE: Bridge }
          ).ADE_BRIDGE.accountReading(...next);
        }, args);
      await stored(waiting.account_id, {
        state: "none",
        why: "opencode_no_windows",
      });
      await opener(row(waiting)).click();
      await expect(page.locator(".usage-account-detail")).toContainText(
        noLimits,
      );
      await stored(waiting.account_id, windows);
      await expect(
        page.locator(".usage-account-detail .usage-percent"),
      ).toHaveText(/75\s?%/);
      // The server stops answering. The last window stays in the detail.
      await stored(waiting.account_id, { ...windows, no_new_data: true });
      await expect(page.locator(".usage-account-detail")).not.toContainText(
        "Прочитано",
      );
      await expect(
        page.locator(".usage-account-detail .usage-percent"),
      ).toHaveText(/75\s?%/);
      expect(await reads()).toHaveLength(5);

      // The project's card says the first sentence alone.
      await page.goto(`/?project=${projectId}`);
      const card = page.getByRole("region", { name: "Лимиты проекта" });
      await card.getByRole("button", { name: "Показать все (5)" }).click();
      await expect(row(none)).toContainText(noLimits);
      await expect(row(none)).not.toContainText(second);
      await expect(row(waiting)).toContainText(
        "Лимиты появятся после запуска агента",
      );
      await capture(page, info, "ade-849-card");
    },
  );
});

test.describe("ADE-938 limits card", () => {
  test.use({ viewport: { width: 1200, height: 800 } });

  const tags = { tag: ["@chromium", "@nightly-webkit"] };
  const card = (page: Page) => page.locator(".ov-limit-list");
  const rings = (page: Page) =>
    card(page).locator(`[data-account="${codexId}"] .ov-limit-fill`);
  const labels = (page: Page) => card(page).locator(".ov-limit-name");

  async function openCard(
    page: Page,
    prepare?: (fixture: ReturnType<typeof overviewFixture>) => void,
  ) {
    const fixture = overviewFixture();
    prepare?.(fixture);
    await addCoreBridge(page, coreBridge, fixture);
    await page.goto(`/?project=${projectId}`);
    return fixture.limits.accounts;
  }

  async function replaceLimits(
    page: Page,
    accounts: Common_usage_limits_result["accounts"],
  ) {
    const before = (await asked(page, "usage.limits")).length;
    await page.evaluate(
      (next) =>
        (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.replaceLimits(
          next,
        ),
      accounts,
    );
    await expect
      .poll(async () => (await asked(page, "usage.limits")).length)
      .toBe(before + 1);
    // The bridge replies synchronously. Give the view its render turn before
    // comparing the original DOM references with the nodes in the document.
    await page.evaluate(
      () =>
        new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        ),
    );
  }

  async function sameFills(page: Page, change: () => Promise<void>) {
    await expect(rings(page)).toHaveCount(2);
    const before = await rings(page).elementHandles();
    await change();
    return rings(page).evaluateAll(
      (current, first) =>
        current.length === first.length &&
        current.every((ring, index) => ring === first[index]),
      before,
    );
  }

  function fresh(account: Common_usage_limits_result["accounts"][number]) {
    if (account.reading.state !== "fresh")
      throw new Error("Expected fresh fixture");
    return account.reading;
  }

  test(
    "an equal usage answer keeps the same ring elements",
    tags,
    async ({ page }) => {
      const accounts = await openCard(page);
      expect(
        await sameFills(page, () => replaceLimits(page, accounts)),
        "equal usage answer keeps the same SVG fills",
      ).toBe(true);
    },
  );

  test(
    "a changed percent updates the same ring elements",
    tags,
    async ({ page }) => {
      const accounts = await openCard(page);
      fresh(accounts[1]!).windows[0]!.used_percent = 52;
      expect(
        await sameFills(page, async () => {
          await replaceLimits(page, accounts);
          await expect(rings(page).first()).toHaveAttribute(
            "stroke-dasharray",
            "48 100",
          );
        }),
        "changed percent keeps the same SVG fills",
      ).toBe(true);
    },
  );

  test(
    "a pending read keeps the previous limit numbers visible",
    tags,
    async ({ page }) => {
      await openCard(page, (fixture) => {
        const codex = fixture.limits.accounts[1]!;
        codex.reading = { ...fresh(codex), state: "stale" };
        fixture.holdLimitRead = true;
      });
      await expect
        .poll(async () => (await asked(page, "account.read_limits")).length)
        .toBe(1);
      await expect(
        card(page).locator(`[data-account="${codexId}"] .ov-limit-value`),
        "held read leaves the previous numbers on screen",
      ).toHaveText([/^58\s%$/, /^25\s%$/]);
    },
  );

  test(
    "a refused read explains the failure beside the last reported numbers",
    tags,
    async ({ page }) => {
      await openCard(page, (fixture) => {
        const codex = fixture.limits.accounts[1]!;
        codex.reading = { ...fresh(codex), state: "stale" };
        fixture.refuseLimitRead = codexId;
      });
      const row = card(page).locator(`[data-account="${codexId}"]`);
      await expect(row.locator(".ov-limit-window")).toHaveCount(2);
      await expect(row).toContainText(
        "Не удалось прочитать лимиты этого аккаунта.",
      );
      await expect(row.locator(".ov-limit-value")).toHaveText([
        /^58\s%$/,
        /^25\s%$/,
      ]);
    },
  );

  test(
    "a refresh over known numbers changes neither row text nor height",
    tags,
    async ({ page }) => {
      await openCard(page, (fixture) => {
        const codex = fixture.limits.accounts[1]!;
        codex.reading = { ...fresh(codex), state: "stale" };
        fixture.holdLimitRead = true;
      });
      await expect
        .poll(async () => (await asked(page, "account.read_limits")).length)
        .toBe(1);
      const row = card(page).locator(`[data-account="${codexId}"]`);
      const snapshot = () =>
        row.evaluate((element) => ({
          text: (element as HTMLElement).innerText,
          height: element.getBoundingClientRect().height,
        }));
      const reading = await snapshot();
      await page.evaluate(async () => {
        (
          window as unknown as { ADE_BRIDGE: Bridge }
        ).ADE_BRIDGE.releaseLimitRead();
        await new Promise<void>((resolve) =>
          requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
        );
      });
      expect(
        await snapshot(),
        "held and settled row text and height match",
      ).toEqual(reading);
    },
  );

  test(
    "a pressure change keeps the order of existing rows",
    tags,
    async ({ page }) => {
      const accounts = await openCard(page, (fixture) => {
        fresh(fixture.limits.accounts[0]!).windows = [
          overviewWindow("week", 85),
        ];
      });
      await expect(labels(page)).toHaveText(["Claude Code 1", "Codex 2"]);
      fresh(accounts[1]!).windows[1]!.used_percent = 90;
      await replaceLimits(page, accounts);
      await expect(card(page).getByText(/^10\s%$/)).toBeVisible();
      await expect(
        labels(page),
        "changed pressure leaves the open page's order",
      ).toHaveText(["Claude Code 1", "Codex 2"]);
    },
  );

  test(
    "a reopened project orders the rows from the new answer",
    tags,
    async ({ page }) => {
      const accounts = await openCard(page);
      await expect(labels(page)).toHaveText(["Claude Code 1", "Codex 2"]);
      await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
      await expect(card(page)).toBeHidden();
      fresh(accounts[0]!).windows = [overviewWindow("week", 20)];
      await page.evaluate((next) => {
        (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.replaceLimits(
          next,
        );
      }, accounts);
      await page.getByRole("tab", { name: "Обзор", exact: true }).click();
      await expect(
        labels(page),
        "the first fresh response sets the new order",
      ).toHaveText(["Codex 2", "Claude Code 1"]);
    },
  );

  test(
    "the preview opens all three rows after a fourth account leaves",
    tags,
    async ({ page }) => {
      const accounts = await openCard(page, (fixture) => {
        const codex = fixture.limits.accounts[1]!;
        fixture.limits.accounts.push(
          { ...codex, account_id: qwenId, label: "Third account" },
          {
            ...codex,
            account_id: "01a254bc-f780-7004-8004-133000000914",
            label: "Fourth account",
          },
        );
      });
      const section = page.getByRole("region", { name: "Лимиты проекта" });
      await expect(
        section.getByRole("button", { name: "Показать все (4)" }),
      ).toBeVisible();
      await replaceLimits(page, accounts.slice(0, 3));
      await expect(section.locator("[data-account]:visible")).toHaveCount(3);
      await expect(
        section.getByRole("button", { name: /^Показать все/ }),
      ).toHaveCount(0);
    },
  );

  test(
    "an account arriving after the card opens goes last",
    tags,
    async ({ page }) => {
      const accounts = await openCard(page);
      await expect(labels(page)).toHaveText(["Claude Code 1", "Codex 2"]);
      const codex = accounts[1]!;
      await replaceLimits(page, [
        ...accounts,
        {
          ...codex,
          account_id: qwenId,
          label: "Another account",
          reading: { ...fresh(codex), windows: [overviewWindow("week", 92)] },
        },
      ]);
      await expect(
        labels(page),
        "the new row follows both earlier rows",
      ).toHaveText(["Claude Code 1", "Codex 2", "Another account"]);
    },
  );

  test.describe("Overview limits preview at 1200px", () => {
    test.use({ viewport: { width: 1200, height: 900 } });
    const layoutTags = {
      tag: "@nightly-webkit",
      annotation: {
        type: "why-engines",
        description:
          "Checks Overview grid sizing in Chromium quick CI and nightly WebKit, the desktop renderer on Linux and macOS.",
      },
    };
    const section = (page: Page) =>
      page.getByRole("region", { name: "Лимиты проекта" });
    const rows = (page: Page) =>
      section(page).locator("[data-account]:visible");

    function quotaRows(fixture: ReturnType<typeof overviewFixture>) {
      const initial = fixture.limits.accounts[0]!;
      const reading = fresh(initial);
      fixture.roles = [];
      fixture.terminals = [];
      fixture.limits.accounts = [96, 86, 79, 63, 43, 32, 22, 12].map(
        (used, index) => ({
          ...initial,
          account_id: `01a254bc-f780-7004-8004-13300000300${index + 1}`,
          label: `Account ${index + 1}`,
          place: "other",
          projects: [],
          is_default: index === 0,
          reading: {
            ...reading,
            windows: [
              overviewWindow("five_hour", used),
              overviewWindow("week", used),
            ],
          },
        }),
      );
      fixture.accounts = fixture.limits.accounts.map((row) => ({
        ...account(row.account_id, row.client, row.label),
        is_default: row.is_default,
      }));
    }

    function statusRows(fixture: ReturnType<typeof overviewFixture>) {
      quotaRows(fixture);
      for (const row of fixture.limits.accounts)
        row.reading = { state: "none", why: "no_reading" };
    }

    async function usageSize(page: Page) {
      await page.evaluate(() => document.fonts.ready);
      return page
        .locator('[data-block="spend"] > .ov-card')
        .evaluate((card) => {
          const { top, bottom, height } = card.getBoundingClientRect();
          const head = card.querySelector(".ov-row-head")!;
          const style = getComputedStyle(card);
          const natural =
            head.getBoundingClientRect().height +
            Number.parseFloat(style.paddingBlockStart) +
            Number.parseFloat(style.paddingBlockEnd) +
            Number.parseFloat(style.borderBlockStartWidth) +
            Number.parseFloat(style.borderBlockEndWidth);
          return { top, bottom, height, natural };
        });
    }

    test(
      "three quota rows without notes keep Usage at its content height",
      layoutTags,
      async ({ page }) => {
        await openCard(page, quotaRows);
        await expect(rows(page)).toHaveCount(3);
        await expect(rows(page).locator(".ov-limit-windows")).toHaveCount(3);
        await expect(rows(page).getByRole("status")).toHaveCount(0);
        const size = await usageSize(page);
        expect(Math.abs(size.height - size.natural)).toBeLessThanOrEqual(1);
      },
    );

    test(
      "a live stale note leaves Usage in place",
      layoutTags,
      async ({ page }) => {
        const accounts = await openCard(page, quotaRows);
        await expect(rows(page).locator(".ov-limit-windows")).toHaveCount(3);
        const before = await usageSize(page);
        const first = accounts[0]!;
        first.reading = { ...fresh(first), state: "stale", no_new_data: true };
        await replaceLimits(page, accounts);
        await expect(rows(page).getByText(/новых данных нет/)).toBeVisible();
        expect(await usageSize(page)).toEqual(before);
      },
    );

    test(
      "two folded rows end level and add at most 32 px to Usage",
      layoutTags,
      async ({ page }) => {
        await openCard(page);
        await expect(rows(page)).toHaveCount(2);
        const size = await usageSize(page);
        const bottom = await section(page).evaluate(
          (card) => card.getBoundingClientRect().bottom,
        );
        expect(Math.abs(size.bottom - bottom)).toBeLessThanOrEqual(1);
        expect(size.height - size.natural).toBeLessThanOrEqual(32);
      },
    );

    test(
      "eight unfolded status rows leave Usage at its content height",
      layoutTags,
      async ({ page }) => {
        await openCard(page, statusRows);
        await expect(rows(page)).toHaveCount(3);
        const folded = await usageSize(page);
        expect(folded.height).toBeGreaterThan(folded.natural);
        await section(page)
          .getByRole("button", { name: "Показать все (8)" })
          .click();
        await expect(rows(page)).toHaveCount(8);
        const unfolded = await usageSize(page);
        expect(
          Math.abs(unfolded.height - unfolded.natural),
        ).toBeLessThanOrEqual(1);
      },
    );

    test(
      "two working quota rows and more idle accounts leave Usage at its content height",
      layoutTags,
      async ({ page }) => {
        await openCard(page, (fixture) => {
          quotaRows(fixture);
          for (const row of fixture.limits.accounts.slice(0, 2)) {
            row.place = "bound";
            row.projects = [
              {
                project_id: projectId,
                name: fixture.project.name,
                relations: ["bound"],
              },
            ];
          }
        });
        await expect(rows(page)).toHaveCount(2);
        await expect(rows(page).locator(".ov-limit-windows")).toHaveCount(2);
        await expect(section(page).getByText("Работают сейчас")).toBeVisible();
        await expect(
          section(page).getByRole("button", { name: "Показать все (8)" }),
        ).toBeVisible();
        await expect(section(page)).not.toHaveAttribute("data-short-preview");
        const size = await usageSize(page);
        expect(Math.abs(size.height - size.natural)).toBeLessThanOrEqual(1);
      },
    );

    test(
      "the short preview returns when an expanded list shrinks to two accounts",
      layoutTags,
      async ({ page }) => {
        const accounts = await openCard(page, statusRows);
        await section(page)
          .getByRole("button", { name: "Показать все (8)" })
          .click();
        await expect(rows(page)).toHaveCount(8);
        await replaceLimits(page, accounts.slice(0, 2));
        await expect(rows(page)).toHaveCount(2);
        await expect(
          section(page).getByRole("button", { name: "Свернуть", exact: true }),
        ).toHaveCount(0);
        await expect(section(page)).toHaveAttribute("data-short-preview", "");
      },
    );

    test(
      "one and two idle quota rows keep the short preview at 1200px",
      layoutTags,
      async ({ page }) => {
        const accounts = await openCard(page, (fixture) => {
          quotaRows(fixture);
          fixture.limits.accounts = fixture.limits.accounts.slice(0, 2);
        });
        await expect(rows(page)).toHaveCount(2);
        await expect(section(page)).toHaveAttribute("data-short-preview", "");
        await replaceLimits(page, accounts.slice(0, 1));
        await expect(rows(page)).toHaveCount(1);
        await expect(section(page)).toHaveAttribute("data-short-preview", "");
      },
    );

    test(
      "pressing Show all keeps Usage in its column while the reopened limits reply is held",
      { tag: "@webkit" },
      async ({ page }) => {
        await openCard(page, quotaRows);
        const load = page.locator('[data-block="load"] > .ov-card');
        const spend = page.locator('[data-block="spend"] > .ov-card');
        const usageBeside = async () => {
          const [expense, above] = await Promise.all([
            spend.boundingBox(),
            load.boundingBox(),
          ]);
          return expense && above
            ? Math.abs(expense.width - above.width) < 1 &&
                Math.abs(expense.x - above.x) < 1
            : null;
        };

        await expect(rows(page)).toHaveCount(3);
        await expect.poll(usageBeside).toBe(true);
        await page.getByRole("tab", { name: "CI", exact: true }).click();
        await setHeld(page, true);
        const before = (await asked(page, "usage.limits")).length;
        await page.getByRole("tab", { name: "Обзор", exact: true }).click();
        await expect
          .poll(async () => (await asked(page, "usage.limits")).length)
          .toBeGreaterThan(before);
        await expect(rows(page)).toHaveCount(3);
        await section(page)
          .getByRole("button", { name: "Показать все (8)" })
          .click();
        await expect(rows(page)).toHaveCount(8);
        await expect.poll(usageBeside).toBe(true);

        await setHeld(page, false);
        await expect.poll(usageBeside).toBe(true);
      },
    );

    test(
      "the first quota reading in three status rows ends the Usage stretch",
      layoutTags,
      async ({ page }) => {
        const accounts = await openCard(page, statusRows);
        await expect(rows(page)).toHaveCount(3);
        await expect(rows(page).locator(".ov-limit-windows")).toHaveCount(0);
        const before = await usageSize(page);
        expect(before.height).toBeGreaterThan(before.natural);
        accounts[0]!.reading = {
          ...fresh(overviewFixture().limits.accounts[0]!),
          windows: [
            overviewWindow("five_hour", 96),
            overviewWindow("week", 96),
          ],
        };
        await replaceLimits(page, accounts);
        await expect(rows(page).locator(".ov-limit-windows")).toHaveCount(1);
        const after = await usageSize(page);
        expect(after.top).toBe(before.top);
        expect(Math.abs(after.height - after.natural)).toBeLessThanOrEqual(1);
      },
    );
    test(
      "ADE-993 three working quota rows share the folded strip above Usage",
      layoutTags,
      async ({ page }) => {
        await openCard(page, (fixture) => {
          quotaRows(fixture);
          fixture.limits.accounts = fixture.limits.accounts.slice(0, 3);
          for (const row of fixture.limits.accounts) {
            row.place = "bound";
            row.projects = [
              {
                project_id: projectId,
                name: fixture.project.name,
                relations: ["bound"],
              },
            ];
          }
        });
        await expect(rows(page).locator(".ov-limit-windows")).toHaveCount(3);
        const usage = await usageSize(page);
        const { added, bottom, titleShift } = await section(page).evaluate(
          (card) => {
            const grid = card.closest(".ov-grid")!;
            const heights = () =>
              ["ci", "worktree", "load"].map(
                (block) =>
                  grid
                    .querySelector(`[data-block="${block}"] > .ov-card`)!
                    .getBoundingClientRect().height,
              );
            const titleOffset = () =>
              grid
                .querySelector('[data-block="ci"] .ov-head h3')!
                .getBoundingClientRect().top -
              card.querySelector(".ov-head h3")!.getBoundingClientRect().top;
            const shared = heights();
            const sharedOffset = titleOffset();
            const tracks = "data-limit-strip-tracks";
            const previous = grid.getAttribute(tracks);
            grid.removeAttribute(tracks);
            const natural = heights();
            const naturalOffset = titleOffset();
            if (previous !== null) grid.setAttribute(tracks, previous);
            return {
              added: shared.map((height, index) => height - natural[index]!),
              titleShift: sharedOffset - naturalOffset,
              bottom: card.getBoundingClientRect().bottom,
            };
          },
        );
        expect(Math.min(...added)).toBeGreaterThan(1);
        expect(Math.max(...added) - Math.min(...added)).toBeLessThanOrEqual(1);
        expect(
          Math.abs(titleShift),
          "CI and Limits titles keep their alignment when the strip is shared",
        ).toBeLessThanOrEqual(1);
        expect(Math.abs(usage.height - usage.natural)).toBeLessThanOrEqual(1);
        expect(Math.abs(usage.bottom - bottom)).toBeLessThanOrEqual(1);
      },
    );

    test(
      "ADE-993 r1 hidden Usage leaves the narrow folded strip empty",
      layoutTags,
      async ({ page }) => {
        await page.addInitScript((key) => {
          localStorage.setItem(
            key,
            JSON.stringify({
              order: [],
              hidden: ["models", "spend"],
              span: {},
            }),
          );
        }, `ade.ui.overview.v1:${projectId}`);
        await openCard(page, (fixture) => {
          quotaRows(fixture);
          fixture.limits.accounts = fixture.limits.accounts.slice(0, 4);
          for (const row of fixture.limits.accounts) {
            row.place = "bound";
            row.projects = [
              {
                project_id: projectId,
                name: fixture.project.name,
                relations: ["bound"],
              },
            ];
          }
        });
        const grid = page.locator(".ov-grid");
        await expect(rows(page).locator(".ov-limit-windows")).toHaveCount(4);
        await expect(section(page)).toHaveAttribute(
          "data-folded-working-preview",
          "",
        );
        await expect(section(page)).toHaveAttribute(
          "data-limit-strip-room",
          "narrow",
        );
        await expect(grid).toHaveAttribute("data-limit-strip-tracks", "");
        await expect(grid.locator(':scope > [data-block="spend"]')).toHaveCount(
          0,
        );
        await page.evaluate(() => document.fonts.ready);

        const added = await grid.evaluate((element) => {
          const heights = () =>
            ["ci", "worktree", "load"].map(
              (block) =>
                element
                  .querySelector(`[data-block="${block}"] > .ov-card`)!
                  .getBoundingClientRect().height,
            );
          const actual = heights();
          element.removeAttribute("data-limit-strip-tracks");
          const natural = heights();
          element.setAttribute("data-limit-strip-tracks", "");
          return actual.map((height, index) =>
            Math.abs(height - natural[index]!),
          );
        });
        expect(
          Math.max(...added.slice(1)),
          "Worktree and Load keep their content height when Usage is hidden",
        ).toBeLessThanOrEqual(1);
        expect(added[0]!).toBeLessThanOrEqual(1);
        const load = await grid
          .locator('[data-block="load"] > .ov-card')
          .boundingBox();
        const limitsBottom = await section(page).evaluate(
          (card) => card.getBoundingClientRect().bottom,
        );
        expect(limitsBottom - (load!.y + load!.height)).toBeGreaterThan(1);
      },
    );
  });
});

test(
  "ADE-938 keeps all four working accounts above the idle group",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 800 });
    const fixture = overviewFixture();
    const [terminal] = fixture.terminals ?? [];
    const [role] = fixture.roles ?? [];
    const [initial] = fixture.limits.accounts;
    if (!terminal?.agent || !role || !initial)
      throw new Error("Missing team fixture");
    const candidates = [1, 2, 3, 4, 5].map(
      (index) =>
        ({
          ...initial,
          account_id: `01a254bc-f780-7004-8004-13300000090${String(index)}`,
          label: `Account ${String(index)}`,
          place: index === 4 ? "bound" : "allowed",
          projects: [
            {
              project_id: projectId,
              name: fixture.project.name,
              relations:
                index === 4
                  ? ["bound" as const]
                  : index === 5
                    ? ["allowed" as const]
                    : ["allowed" as const, "bound" as const],
            },
          ],
        }) satisfies typeof initial,
    );
    const working = candidates.slice(0, 4);
    const roles = working.map((account, index) => ({
      ...role,
      id: `01a254bc-f780-7003-8003-13300000090${String(index)}`,
      title: `Agent ${account.label.slice(-1)}`,
      key: `agent-${String(index)}`,
      terminal_id: `01a254bc-f780-7002-8002-13300000090${String(index)}`,
      state: "running" as const,
    }));
    const terminals = roles.map((role, index) => ({
      ...terminal,
      id: role.terminal_id,
      state: "running" as const,
      title: role.title,
      title_user: role.title,
      agent: {
        ...terminal.agent!,
        role_id: role.id,
        state: "running" as const,
      },
      accounts: [
        {
          client: role.client,
          account_id: working[index]!.account_id,
          resolved_by: "role" as const,
        },
      ],
    }));
    await addCoreBridge(page, coreBridge, {
      ...fixture,
      roles,
      terminals,
      accounts: candidates.map((row) =>
        account(row.account_id, row.client, row.label),
      ),
      limits: { ...fixture.limits, accounts: candidates },
      features: [...fixture.features, "account_plan"],
      accountPlan: {
        revision: 1,
        mode: "managed",
        plan: {
          auto_move: false,
          allowed: candidates.slice(0, 3).map(({ account_id, client }) => ({
            account_id,
            client,
            spend_cap: null,
            limit_share_percent: null,
            five_hour_share_percent: null,
          })),
          overflow: [
            {
              account_id: candidates[4]!.account_id,
              client: candidates[4]!.client,
              maximum: null,
            },
          ],
        },
        roles: [],
        limits: [],
      },
    });
    await page.goto(`/?project=${projectId}`);
    const card = page.getByRole("region", { name: "Лимиты проекта" });
    const rows = card.locator("[data-account]:visible");
    const names = rows.locator(".ov-limit-name");
    await expect.soft(names).toHaveText(working.map(({ label }) => label));
    await expect.soft(rows.last()).toContainText("Не из аккаунтов проекта");
    await expect.soft(rows.last()).toContainText("Работает: Agent 4");
    await expect
      .soft(card.getByText("Работают сейчас", { exact: true }))
      .toBeVisible();
    const firstLimit = rows.first().locator(".ov-limit-note");
    await expect.soft(firstLimit).toHaveText(/^исчерпан, сброс /);
    await expect.soft(firstLimit).toBeVisible();
    await expect
      .soft(card.getByText("Другие аккаунты", { exact: true }))
      .toBeHidden();
    const toggle = card.getByRole("button", { name: "Показать все (5)" });
    await expect(toggle).toBeVisible();
    await toggle.click();
    await expect(names).toHaveText(candidates.map(({ label }) => label));
    await expect(
      card.getByText("Другие аккаунты", { exact: true }),
    ).toBeVisible();
  },
);

test.describe("ADE-938 account plan reads", () => {
  test.use({ viewport: { width: 1200, height: 800 } });
  const tags = { tag: ["@chromium", "@nightly-webkit"] };
  const card = (page: Page) =>
    page.getByRole("region", { name: "Лимиты проекта" });

  test(
    "an unanswered plan only shows confirmed working accounts",
    tags,
    async ({ page }) => {
      const fixture = overviewFixture();
      const [working, idle] = fixture.limits.accounts;
      if (!working || !idle) throw new Error("Missing plan fixture");
      working.place = "bound";
      working.projects = [
        {
          project_id: projectId,
          name: fixture.project.name,
          relations: ["bound"],
        },
      ];
      idle.place = "other";
      fixture.features.push("account_plan");
      fixture.holdPlanRead = true;
      await addCoreBridge(page, coreBridge, fixture);
      await page.goto(`/?project=${projectId}`);
      const names = card(page).locator("[data-account]:visible .ov-limit-name");
      await expect
        .soft(names, "pending read only shows known working accounts")
        .toHaveText([working.label]);
      await expect.soft(card(page)).toContainText("Читаем аккаунты проекта…");
      await page.evaluate(() => {
        (
          window as unknown as { ADE_BRIDGE: Bridge }
        ).ADE_BRIDGE.refusePlanRead();
      });
      await expect
        .soft(names, "plan refusal cannot widen the list")
        .toHaveText([working.label]);
      await expect(card(page)).toContainText(
        "Не удалось прочитать аккаунты проекта.",
      );
      await expect(
        card(page).getByRole("link", { name: "Аккаунты проекта" }),
      ).toBeVisible();
    },
  );

  test(
    "a managed plan with only a removed account explains what to do",
    tags,
    async ({ page }) => {
      const fixture = overviewFixture();
      fixture.features.push("account_plan");
      fixture.accountPlan = {
        revision: 1,
        mode: "managed",
        plan: {
          auto_move: false,
          allowed: [
            {
              account_id: "01a254bc-f780-7004-8004-133000099999",
              client: "claude_code",
              spend_cap: null,
              limit_share_percent: null,
              five_hour_share_percent: null,
            },
          ],
          overflow: [],
        },
        roles: [],
        limits: [],
      };
      await addCoreBridge(page, coreBridge, fixture);
      await page.goto(`/?project=${projectId}`);
      await expect(card(page)).toContainText(
        "У агентов проекта нет доступного аккаунта. Добавьте аккаунт, на котором они будут работать.",
      );
      await expect(card(page).locator("[data-account]")).toHaveCount(0);
      await expect(
        card(page).getByRole("link", { name: "Аккаунты проекта" }),
      ).toHaveAttribute(
        "href",
        `/?project=${projectId}&tab=settings#project-account-plan`,
      );
    },
  );
});

test.describe("ADE-938 limit reads", () => {
  test.use({ viewport: { width: 390, height: 844 } });
  const tags = { tag: ["@chromium", "@nightly-webkit"] };
  const read = (page: Page) =>
    page.locator(".usage-account-detail .usage-read button");

  async function openDetail(page: Page, stale: boolean) {
    const fixture = overviewFixture();
    const codex = fixture.limits.accounts[1]!;
    if (stale && codex.reading.state === "fresh")
      codex.reading = { ...codex.reading, state: "stale" };
    await openCore(page, "section=limits", { ...fixture, holdLimitRead: true });
    await opener(page.locator(`[data-account="${codexId}"]`)).click();
    return read(page);
  }

  test(
    "an automatic refresh keeps the read button label",
    tags,
    async ({ page }) => {
      const button = await openDetail(page, true);
      await expect
        .poll(async () => (await asked(page, "account.read_limits")).length)
        .toBe(1);
      await expect(button).toHaveAccessibleName("Обновить лимиты: Codex 2");
      await expect(button).toHaveAttribute("aria-disabled", "true");
      const meter = page.locator(
        `[data-account="${codexId}"] [data-window="seven_day"] .limits-window-value`,
      );
      const left = meter.locator(".usage-percent");
      await expect(left).toHaveText(/^25\s%$/);
      await expect(left).toBeVisible();
    },
  );

  test(
    "a manual refresh acknowledges the press without resizing its button",
    tags,
    async ({ page }) => {
      const button = await openDetail(page, false);
      await expect(button).toHaveAccessibleName("Обновить лимиты: Codex 2");
      const width = (await button.boundingBox())?.width;
      expect(width).toBeGreaterThan(0);
      await button.click();
      await expect
        .poll(async () => (await asked(page, "account.read_limits")).length)
        .toBe(1);
      await expect(button).toHaveAccessibleName("читаю…");
      await expect(page.locator(".usage-read").getByRole("status")).toHaveText(
        "читаю…",
      );
      await button.evaluate(async (element) => {
        const transitions = element
          .getAnimations()
          .filter(
            (animation) =>
              animation instanceof CSSTransition &&
              animation.playState === "running",
          );
        await Promise.allSettled(
          transitions.map((animation) => animation.finished),
        );
      });
      expect((await button.boundingBox())?.width).toBe(width);
    },
  );
});

for (const preferred of [false, true]) {
  test(
    `ADE-938 legacy accounts ${preferred ? "with preferences" : "without preferences"}`,
    { tag: ["@chromium", "@nightly-webkit"] },
    async ({ page }) => {
      await page.setViewportSize({ width: 1200, height: 800 });
      const fixture = overviewFixture();
      const [claude, codex] = fixture.limits.accounts;
      if (!claude || !codex) throw new Error("Missing legacy fixture");
      claude.place = preferred ? "allowed" : "other";
      codex.projects = [
        {
          project_id: projectId,
          name: fixture.project.name,
          relations: ["saved"],
        },
      ];
      const other: typeof fixture.limits.accounts = (
        [
          "codex",
          "claude_code",
          "codex",
          "claude_code",
          "codex",
          "codex",
        ] as const
      ).map((client, index) => ({
        ...codex,
        client,
        account_id: `01a254bc-f780-7004-8004-13300000091${String(index)}`,
        label: `Account ${String(index + 3)}`,
        place: "other" as const,
        projects: [],
        sign_in: index === 1 ? ("signed_out" as const) : ("signed_in" as const),
      }));
      other[0]!.place = "used";
      other[0]!.projects = [
        {
          project_id: projectId,
          name: fixture.project.name,
          relations: ["used"],
        },
      ];
      const signedOut = other[1]!;
      if (signedOut.reading.state !== "fresh")
        throw new Error("Missing previous reading for the signed-out account");
      signedOut.reading = { ...signedOut.reading, state: "stale" };
      signedOut.place = "used";
      signedOut.projects = [
        {
          project_id: projectId,
          name: fixture.project.name,
          relations: ["used"],
          share: {
            limit_percent: null,
            gate: {
              state: "under",
              window: "seven_day",
              percent: 75,
              resets_at: now,
            },
            basis: "observed",
            inferred_end: false,
            attributed_percent: 23,
          },
        },
      ];
      fixture.accounts.push(
        ...other.map((row) => account(row.account_id, row.client, row.label)),
      );
      fixture.limits.accounts.push(...other);
      await addCoreBridge(page, coreBridge, fixture);
      await page.goto(`/?project=${projectId}`);
      const card = page.getByRole("region", { name: "Лимиты проекта" });
      const names = card.locator("[data-account]:visible .ov-limit-name");
      if (preferred) {
        await expect(names).toHaveText([claude.label, codex.label]);
        await expect(card.locator("[data-account]")).toHaveCount(2);
        return;
      }
      await expect(names).toHaveText([
        claude.label,
        codex.label,
        other[0]!.label,
      ]);
      await expect(
        card.getByRole("link", { name: "Аккаунты проекта" }),
      ).toHaveAttribute(
        "href",
        `/?project=${projectId}&tab=settings#project-account-plan`,
      );
      await card.getByRole("button", { name: "Показать все (8)" }).click();
      await expect(names).toHaveText([
        claude.label,
        codex.label,
        ...other
          .filter((row) => row.sign_in === "signed_in")
          .map(({ label }) => label),
        other[1]!.label,
      ]);
      const last = card.locator("[data-account]:visible").last();
      await expect(last).toContainText(
        "Аккаунт не вошёл: лимиты появятся после входа",
      );
      await expect(last.locator(".ov-limit-ring")).toHaveCount(0);
      await expect(
        last,
        "a signed-out account never shows a percentage from its last known reading",
      ).not.toContainText(/\d\s*%/);
    },
  );
}

test(
  "ADE-938 account plan link targets one section with a legacy plan",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 800 });
    const fixture = overviewFixture();
    await addCoreBridge(page, coreBridge, {
      ...fixture,
      features: [...fixture.features, "account_plan"],
      accountPlan: {
        revision: 0,
        mode: "legacy",
        plan: null,
        roles: [],
        limits: [],
      },
    });
    await page.goto(`/?project=${projectId}`);
    await page
      .getByRole("region", { name: "Лимиты проекта" })
      .getByRole("link", { name: "Аккаунты проекта" })
      .click();
    await expect(page).toHaveURL(/tab=settings#project-account-plan$/);
    await expect(
      page.locator(".project-accounts"),
      "the form of before is not on the page",
    ).toHaveCount(0);
    const target = page.locator('[id="project-account-plan"]');
    await expect(target, "the Overview link has a unique target").toHaveCount(
      1,
    );
    await expect(target).toHaveClass(/\baccount-plan\b/);
  },
);

for (const locale of ["ru", "en"] as const) {
  test(
    `ADE-938 an active account with no usage yet has no historical note in ${locale}`,
    {
      tag: ["@chromium", "@nightly-webkit"],
      annotation: {
        type: "why-languages",
        description:
          "Both localized usage notes must agree with the working status.",
      },
    },
    async ({ page }) => {
      const ru = locale === "ru";
      await page.setViewportSize({ width: 1200, height: 800 });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        locale,
      );
      const fixture = overviewFixture();
      const [role] = fixture.roles ?? [];
      const [terminal] = fixture.terminals ?? [];
      const [active, idle] = fixture.limits.accounts;
      if (!role || !terminal?.agent || !active || !idle)
        throw new Error("Missing working account fixture");
      terminal.state = "running";
      terminal.agent.state = "running";
      terminal.title = "PM";
      terminal.title_user = "PM";
      role.state = "running";
      role.title = "PM";
      active.place = "bound";
      active.projects = [
        {
          project_id: projectId,
          name: fixture.project.name,
          relations: ["bound"],
        },
      ];

      await addCoreBridge(page, coreBridge, fixture);
      await page.goto(`/?project=${projectId}`);
      const card = page.getByRole("region", {
        name: ru ? "Лимиты проекта" : "Project limits",
      });
      await card
        .getByRole("button", {
          name: ru ? "Показать все (2)" : "Show all (2)",
        })
        .click();

      const noUsage = ru
        ? "Проект не работал на нём за последние 30 дней"
        : "This project has not worked on it in the last 30 days";
      await expect(
        card.locator(`[data-account="${idle.account_id}"]`),
      ).toContainText(noUsage);
      const working = card.locator(`[data-account="${active.account_id}"]`);
      await expect(working).toContainText(ru ? "Работает: PM" : "Working: PM");
      await expect(
        working,
        "the live account only says the agent is working",
      ).not.toContainText(noUsage);
    },
  );
}

test(
  "ADE-938 a compact idle group shows the default and one history note",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const fixture = overviewFixture();
    const [claude, codex] = fixture.limits.accounts;
    if (!claude || !codex) throw new Error("Missing idle account fixture");
    for (const row of [claude, codex]) {
      row.place = "other";
      row.projects = [];
    }
    const spare = {
      ...codex,
      account_id: "01a254bc-f780-7004-8004-133000002938",
      label: "Codex spare",
      is_default: false,
    };
    fixture.limits.accounts.push(spare);
    fixture.accounts.push({
      ...account(spare.account_id, spare.client, spare.label),
      is_default: false,
    });
    await addCoreBridge(page, coreBridge, fixture);
    await page.goto(`/?project=${projectId}`);
    const card = page.getByRole("region", { name: "Лимиты проекта" });
    const rows = card.locator("[data-account]:visible");
    await expect(rows).toHaveCount(3);
    await expect
      .soft(
        card.getByText("Новый агент берёт аккаунт по умолчанию.", {
          exact: true,
        }),
        "one short sentence describes the default",
      )
      .toBeVisible();
    await expect
      .soft(
        card.getByText("Другие аккаунты", { exact: true }),
        "there is no second heading when nobody is working",
      )
      .toHaveCount(0);
    await expect
      .soft(
        card.getByText(
          "Проект не работал на этих аккаунтах за последние 30 дней",
          {
            exact: true,
          },
        ),
        "the idle group has exactly one history note",
      )
      .toHaveCount(1);
    await expect
      .soft(
        card.getByText("Проект не работал на нём за последние 30 дней", {
          exact: true,
        }),
        "fully idle rows do not repeat the history note",
      )
      .toHaveCount(0);
    await expect
      .soft(
        rows
          .filter({ hasText: claude.label })
          .getByText("По умолчанию", { exact: true }),
        "the default badge belongs to the default account",
      )
      .toBeVisible();
    await expect
      .soft(
        rows
          .filter({ hasText: spare.label })
          .getByText("По умолчанию", { exact: true }),
      )
      .toHaveCount(0);
    const spent = rows.filter({ hasText: claude.label });
    await expect
      .soft(spent.locator(".ov-limit-window-name"))
      .toHaveText("Неделя");
    await expect
      .soft(spent.locator(".ov-limit-note"))
      .toHaveText(/^исчерпан, сброс /);
  },
);

test.describe("ADE-938 review plan and limits timing", () => {
  test.use({ viewport: { width: 1200, height: 800 } });
  const tags = { tag: ["@chromium", "@nightly-webkit"] };
  const card = (page: Page) =>
    page.getByRole("region", { name: "Лимиты проекта" });
  const legacy = {
    revision: 1,
    mode: "legacy",
    plan: null,
    roles: [],
    limits: [],
  } satisfies Common_account_plan_result;
  const bridgeCall = (
    page: Page,
    command: "releasePlanReply" | "disconnect" | "failLimits",
  ) =>
    page.evaluate((op) => {
      const bridge = (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE;
      if (op === "failLimits") {
        bridge.failing = "usage.limits";
        bridge.release();
      } else {
        bridge[op]();
      }
    }, command);

  for (const mode of ["managed", "unread"] as const) {
    test(
      `ADE-938 offline default notice and badge stay absent with a ${mode} plan`,
      tags,
      async ({ page }) => {
        const fixture = overviewFixture();
        const [working, idle] = fixture.limits.accounts;
        if (!working || !idle) throw new Error("Missing limits fixture");
        working.place = "bound";
        working.projects = [
          {
            project_id: projectId,
            name: fixture.project.name,
            relations: ["bound"],
          },
        ];
        idle.place = "other";
        idle.projects = [];
        fixture.features.push("account_plan");
        await page.clock.install();
        await addCoreBridge(page, coreBridge, {
          ...fixture,
          holdPlanReply: mode === "unread",
          accountPlan: {
            ...legacy,
            mode: "managed",
            plan: { auto_move: false, allowed: [], overflow: [] },
          },
        });
        await page.goto(`/?project=${projectId}`);
        const view = card(page);
        const note = view.getByText("Новый агент берёт аккаунт по умолчанию.", {
          exact: true,
        });
        const badge = view.getByText("По умолчанию", { exact: true });
        await expect(
          view.locator("[data-account]:visible .ov-limit-name"),
        ).toHaveText([working.label]);
        await expect(view).toContainText(
          mode === "managed"
            ? "У агентов проекта нет доступного аккаунта."
            : "Читаем аккаунты проекта…",
        );
        await expect(note).toHaveCount(0);
        await expect(badge).toHaveCount(0);
        await bridgeCall(page, "disconnect");
        await page.clock.runFor(4_250);
        await expect(
          page.getByText("Ядро: работает", { exact: true }),
        ).toHaveCount(0);
        await expect
          .soft(note, "no default notice while disconnected")
          .toHaveCount(0);
        await expect
          .soft(badge, "no default badge while disconnected")
          .toHaveCount(0);
      },
    );
  }

  test(
    "ADE-938 review order sorts newly revealed idle accounts",
    tags,
    async ({ page }) => {
      const fixture = overviewFixture();
      const [working, calm] = fixture.limits.accounts;
      if (!working || !calm || calm.reading.state !== "fresh")
        throw new Error("Missing limits fixture");
      working.place = "bound";
      working.projects = [
        {
          project_id: projectId,
          name: fixture.project.name,
          relations: ["bound"],
        },
      ];
      calm.reading.windows = [overviewWindow("week", 10)];
      const hot = {
        ...calm,
        account_id: "01a254bc-f780-7004-8004-133000002941",
        label: "Near the limit",
        reading: {
          ...calm.reading,
          windows: [overviewWindow("week", 92)],
        },
      };
      fixture.accounts.push(account(hot.account_id, hot.client, hot.label));
      fixture.limits.accounts.push(hot);
      fixture.features.push("account_plan");
      await addCoreBridge(page, coreBridge, {
        ...fixture,
        accountPlan: legacy,
        holdPlanReply: true,
      });
      await page.goto(`/?project=${projectId}`);
      const names = card(page).locator("[data-account]:visible .ov-limit-name");
      await expect(names).toHaveText([working.label]);
      await expect
        .poll(async () => (await asked(page, "account.plan.get")).length)
        .toBeGreaterThan(0);
      await bridgeCall(page, "releasePlanReply");
      await card(page)
        .getByRole("button", { name: "Показать все (3)" })
        .click();
      await expect(
        names,
        "new idle accounts open nearest a stop first",
      ).toHaveText([working.label, hot.label, calm.label]);
    },
  );

  test(
    "ADE-938 review offline keeps an empty plan free of other accounts",
    tags,
    async ({ page }) => {
      const fixture = overviewFixture();
      for (const row of fixture.limits.accounts) {
        row.place = "other";
        row.projects = [];
      }
      fixture.features.push("account_plan");
      await page.clock.install();
      await addCoreBridge(page, coreBridge, {
        ...fixture,
        accountPlan: {
          ...legacy,
          mode: "managed",
          plan: { auto_move: false, allowed: [], overflow: [] },
        },
      });
      await page.goto(`/?project=${projectId}`);
      const rows = card(page).locator("[data-account]");
      const empty = card(page).getByText(
        "У агентов проекта нет доступного аккаунта.",
        {
          exact: false,
        },
      );
      await expect(empty).toBeVisible();
      await expect(rows).toHaveCount(0);
      await bridgeCall(page, "disconnect");
      // The app holds the last connection for four seconds after it closes.
      await page.clock.runFor(4_250);
      await expect(
        page.getByText("Ядро: работает", { exact: true }),
      ).toHaveCount(0);
      await expect(
        rows,
        "offline managed plan must never show foreign accounts",
      ).toHaveCount(0);
      await expect(empty).toBeVisible();
    },
  );

  test(
    "ADE-938 review default is absent while limits load or fail",
    tags,
    async ({ page }) => {
      const fixture = overviewFixture();
      fixture.limits.accounts[0]!.place = "allowed";
      fixture.features.push("account_plan");
      await addCoreBridge(page, coreBridge, {
        ...fixture,
        accountPlan: legacy,
        holdUsage: true,
      });
      await page.goto(`/?project=${projectId}`);
      await expect
        .poll(async () => (await asked(page, "usage.limits")).length)
        .toBeGreaterThan(0);
      await expect
        .poll(async () => (await asked(page, "account.plan.get")).length)
        .toBeGreaterThan(0);
      const note = card(page).getByText(
        /adehq берёт аккаунт по умолчанию|Новый агент берёт аккаунт по умолчанию/,
      );
      await expect
        .soft(note, "no default claim while limits load")
        .toHaveCount(0);
      await bridgeCall(page, "failLimits");
      await expect(
        card(page).getByText("Не удалось получить эти данные от ядра adehq."),
      ).toBeVisible();
      await expect
        .soft(note, "no default claim after failed limits")
        .toHaveCount(0);
    },
  );
});

function limitsLedger(
  accounts: readonly LimitsRow[],
  countedTokens: number,
  { asOf = now, hours = 168 }: { asOf?: string; hours?: number } = {},
): Omit<Common_usage_spend_result, "by" | "period"> {
  const amount = (tokens: number): Common_UsageMatrixAmount => ({
    counted_tokens: tokens,
    equivalent: { ...measures.equivalent, unpriced_tokens: tokens },
  });
  const tokens = accounts.length * countedTokens;
  const total = {
    ...amount(tokens),
    tokens: { ...measures.tokens, input_tokens: tokens, output_tokens: 0 },
    sessions: accounts.length,
  };
  const at = new Date(asOf);
  const hour = 3_600_000;
  const to = (Math.floor(at.getTime() / hour) + 1) * hour;
  const nextMonth = Date.UTC(at.getUTCFullYear(), at.getUTCMonth() + 1, 1);
  const launches = new Map<LimitsRow["client"], number>();
  for (const { client } of accounts) {
    launches.set(client, (launches.get(client) ?? 0) + 1);
  }
  return {
    as_of: asOf,
    from: new Date(to - hours * hour).toISOString(),
    to: new Date(to).toISOString(),
    unallocated: [],
    coverage: {
      model_filter_ignored: false,
      clients: Array.from(launches, ([client, count]) => ({
        client,
        intake: "supported",
        launches: count,
        with_usage: count,
      })),
    },
    rates: [],
    calendar: {
      months: calendarMonths(at.getTime()),
      refresh_at: new Date(nextMonth).toISOString(),
    },
    total,
    rows: accounts.length
      ? [
          {
            ...total,
            key: {
              kind: "project",
              id: projectId,
              label: project.name,
              removed: false,
            },
            rate_ids: [],
          },
        ]
      : [],
    matrix: {
      columns: accounts.map<Common_UsageMatrixColumn>(
        ({ account_id, client, label, kind }) => ({
          ...amount(countedTokens),
          key: {
            kind: "account",
            id: account_id,
            label,
            client,
            removed: false,
          },
          account_kind: kind,
        }),
      ),
      rows: accounts.length
        ? [
            {
              cells: accounts.map((_, column) => ({
                column,
                ...amount(countedTokens),
              })),
            },
          ]
        : [],
    },
  };
}

function limitsPageFixture() {
  const accounts = paceAccounts().map((item): LimitsRow =>
    item.account_id === paceKey
      ? {
          ...item,
          sign_in: "signed_out",
          reading: { state: "none", why: "signed_out" },
        }
      : item,
  );
  return {
    accounts: accounts.map((item): Common_Account => {
      const known = account(item.account_id, item.client, item.label);
      return {
        ...known,
        kind: item.kind,
        is_default: item.is_default,
        sign_in: { ...known.sign_in, state: item.sign_in },
      };
    }),
    limits: { ...limits, accounts },
  };
}

async function expectLimitsCoreReady(page: Page) {
  const menu = page.locator(".topbar-menu");
  const useDrawer = await menu.isVisible();
  if (useDrawer) await menu.click();
  await expect(page.locator(".system-state:visible")).toHaveText(
    "Ядро: работает",
  );
  if (useDrawer) {
    await page.keyboard.press("Escape");
    await expect(page.locator(".drawer")).not.toBeVisible();
  }
}

test("ADE-947 applies the selected period to both tables without rereading limits @chromium", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1200, height: 900 });
  const fixture = overviewFixture();
  const ledger = limitsLedger(fixture.limits.accounts, 1234);
  await openCore(page, "section=limits", {
    ...fixture,
    spend: ledger,
    day: limitsLedger(fixture.limits.accounts, 56, { hours: 24 }),
    month: limitsLedger(fixture.limits.accounts, 987, { hours: 720 }),
  });
  await expect
    .poll(() => asked(page, "usage.spend"))
    .toEqual([{ period: "7d", by: "project", matrix: true, limit: 1000 }]);
  await expect(page.locator(".usage-limits-table")).toBeVisible();
  const account = page.locator('[data-account="' + codexId + '"]');
  await opener(account).click();
  const amount = page.locator(".usage-account-detail .usage-account-spend");
  const matrix = page.locator(".usage-matrix");
  const window = account.locator('.limits-period [data-window="seven_day"]');
  await expect(amount).toContainText(/1,2\sтыс\. токенов/);
  await expect(matrix.locator("tfoot")).toContainText(/2,5\sтыс\./);
  await expect(window).toBeVisible();
  const original = await window.elementHandle();
  const originalReads = await asked(page, "usage.limits");

  await setHeld(page, true);
  await page.getByRole("button", { name: "30 д", exact: true }).click();
  await expect
    .poll(async () => (await asked(page, "usage.spend")).length)
    .toBe(2);
  await page.getByRole("button", { name: "24 ч", exact: true }).click();
  await expect
    .poll(async () => (await asked(page, "usage.spend")).length)
    .toBe(3);
  await expect(amount).not.toContainText("токенов");
  await expect(matrix).toHaveCount(0);

  await page.evaluate(() => {
    (
      window as unknown as { ADE_BRIDGE: Bridge }
    ).ADE_BRIDGE.releaseLatestFirst();
  });
  await expect(
    amount,
    "late spend cannot replace the account total",
  ).toContainText("56 токенов");
  await expect(
    matrix.locator("tfoot"),
    "late spend cannot replace the matrix total",
  ).toContainText("112");
  await expect(window.locator(".usage-percent")).toHaveText(/25\s%/);
  expect(
    await window.evaluate((shown, previous) => shown === previous, original),
  ).toBe(true);
  expect(
    await asked(page, "usage.limits"),
    "changing the spend period sends no extra limits request",
  ).toEqual(originalReads);
  await expectLimitsCoreReady(page);
});

test("ADE-947 keeps the project and the month of an old Matrix address @chromium", async ({
  page,
}) => {
  const from = "2026-11-01T00:00:00.000Z";
  const recorded = "2026-11-15T10:00:00.000Z";
  await openCore(
    page,
    `section=resources&by=matrix&scope=${projectId}&period=2026-11`,
    {
      spend: {
        ...limitsLedger(limits.accounts, 1234, { asOf: parityShotTime }),
        from,
        to: "2026-12-01T00:00:00.000Z",
        month_coverage: {
          retained_from: from,
          first_recorded_hour: recorded,
          last_recorded_hour: recorded,
        },
      },
    },
  );
  await expect(page).toHaveURL(/[?&]section=limits(&|$)/);
  await expect(page).toHaveURL(new RegExp(`[?&]scope=${projectId}(&|$)`));
  await expect(page).toHaveURL(/[?&]period=2026-11(&|$)/);
  await expect(page.getByRole("combobox", { name: "Месяц" })).toContainText(
    "ноябрь",
  );
  await expect(
    page.getByText(
      "Лимиты и прогноз показаны на сейчас, период меняет только расход.",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(page.locator(".usage-matrix tbody")).toContainText(project.name);
  await expect(page.locator(".usage-month-coverage")).toContainText(
    "Первая и последняя запись",
  );
  await expectLimitsCoreReady(page);
});

test("ADE-947 the Limits rail returns from the unscoped breakdown @webkit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await open(page, "section=limits");
  await page
    .getByRole("link", { name: "Расход по моделям, ролям и видам задач" })
    .click();
  await expect(page).toHaveURL(/[?&]section=limits&by=project$/);
  await page
    .getByRole("navigation", { name: "Разделы" })
    .getByRole("link", { name: "Лимиты", exact: true })
    .click();
  await expect(page, "the Limits rail leaves the unscoped breakdown").toHaveURL(
    /[?&]section=limits$/,
  );
  await expect(
    page.locator('[data-usage="limits"] .usage-matrix'),
  ).toBeVisible();
});

test("ADE-947 a legacy Spend link keeps the scope, calendar month and breakdown @webkit", async ({
  page,
}) => {
  await open(page, "section=spend&scope=demo-lotos&period=2026-11&by=role");
  await expect(
    page,
    "the legacy Spend section opens its Limits breakdown",
  ).toHaveURL(/[?&]section=limits&scope=demo-lotos&period=2026-11&by=role$/);
  await expect(page.locator(".usage-scope")).toContainText("Лотос");
  await expect(page.getByRole("combobox", { name: "Месяц" })).toContainText(
    "ноябрь",
  );
  await expect(
    page.getByRole("group", { name: "Разбивка" }).getByRole("button", {
      name: "По ролям",
    }),
  ).toHaveAttribute("aria-pressed", "true");
});

test.describe("ADE-947 account summary at 390", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test("ADE-947 shows signed-out and slowed accounts among all eight @webkit", async ({
    page,
  }) => {
    const fixture = limitsPageFixture();
    const { accounts } = fixture.limits;
    const withSpend = accounts.filter(
      ({ account_id }) => account_id !== paceKey,
    );
    await openCore(page, "section=limits", {
      ...fixture,
      spend: limitsLedger([...withSpend].reverse(), 1234),
    });
    const chips = page.locator("[data-slowed]:visible");
    await expect(chips).toHaveText([
      /adehq сначала выбирает другую модель/,
      /На некоторых моделях новые агенты не запускаются/,
    ]);
    await expect(
      page
        .locator("[data-account-status]")
        .filter({ hasText: "Новые агенты не запускаются" }),
    ).toHaveCount(3);
    await expect(
      page.locator('[data-account] [data-usage-row][aria-expanded="true"]'),
    ).toHaveCount(0);
    const unsigned = page.locator('[data-account="' + paceKey + '"]');
    await expect(
      unsigned.getByRole("link", { name: "Войти", exact: true }),
    ).toBeVisible();
    await expect(unsigned.locator(".usage-account-spend")).toHaveCount(0);
    await opener(unsigned).click();
    await expect(
      page.locator(".usage-account-detail .usage-account-spend"),
    ).toHaveCount(0);
    await opener(unsigned).click();
    await expect(unsigned).not.toContainText("Окон нет");
    await expect(unsigned.locator(".usage-observations")).toHaveCount(0);
    await expect(page.locator("[data-account]")).toHaveCount(8);
    const longest = page.locator(`[data-account="${paceLong}"]`);
    await expect(longest.locator(".usage-name")).toHaveText(accounts[0]!.label);
    await expect
      .poll(() =>
        longest.evaluate((row) =>
          Math.max(
            row.scrollWidth - row.clientWidth,
            row.getBoundingClientRect().right -
              document.documentElement.clientWidth,
          ),
        ),
      )
      .toBeLessThanOrEqual(1);
    const upper = await page
      .locator(`[data-account]:not([data-account="${paceKey}"]) .usage-name`)
      .allTextContents();
    const lower = page.locator(
      ".usage-matrix thead th:nth-child(n+3) .usage-matrix-sort",
    );
    await expect(
      lower,
      "the matrix uses the upper table's account order",
    ).toHaveText(upper);
    await expectLimitsCoreReady(page);
  });
});

async function openPhoneLimitsWithWindows(page: Page, windowCount: 2 | 3) {
  const fixture = limitsPageFixture();
  const labels = [
    "Основной аккаунт Claude для ночной разработки и проверки большого проекта",
    "Запасной аккаунт Claude для разработки и автоматических проверок проекта",
    "Отдельный аккаунт Claude для ревью и проверки большого рабочего проекта",
  ];
  const accounts = fixture.limits.accounts.map((entry, index): LimitsRow => {
    if (index >= labels.length || !("windows" in entry.reading)) return entry;
    const windows = entry.reading.windows.slice(0, windowCount);
    if (windowCount === 3) {
      windows.push({
        ...windows[1]!,
        name: "seven_day_scoped.1",
        model: "Sonnet",
      });
    }
    return {
      ...entry,
      label: labels[index]!,
      reading: { ...entry.reading, windows },
    };
  });
  const extra = {
    ...accounts[2]!,
    account_id: "01a254bc-f780-7004-8004-133000000897",
    label: "Claude дополнительный",
  };
  accounts.push(extra);
  await openCore(page, "section=limits", {
    accounts: accounts.map((entry): Common_Account => {
      const known = account(entry.account_id, entry.client, entry.label);
      return {
        ...known,
        kind: entry.kind,
        sign_in: { ...known.sign_in, state: entry.sign_in },
      };
    }),
    limits: { ...fixture.limits, accounts },
    spend: limitsLedger(accounts, 1234),
  });
}

test.describe("ADE-947 first phone screen with quota windows", () => {
  test.use({ viewport: { width: 390, height: 844 } });

  test(
    "shows two accounts and the next account's first window @webkit",
    {
      annotation: {
        type: "why-widths",
        description:
          "The account name alignment also applies to the desktop table at 1200.",
      },
    },
    async ({ context }) => {
      for (const windowCount of [3, 2] as const) {
        const page = await context.newPage();
        await openPhoneLimitsWithWindows(page, windowCount);
        const rows = page.locator(".usage-account-summary");
        await expect(rows).toHaveCount(5);
        await expect(fold(page, "accounts")).toBeVisible();
        await expectLimitsCoreReady(page);
        for (const i of [0, 1, 2])
          await expect(rows.nth(i).locator(".usage-window-cell")).toHaveCount(
            2,
          );
        await expect(rows.nth(0)).toBeInViewport({ ratio: 1 });
        await expect(rows.nth(1)).toBeInViewport({ ratio: 1 });
        await expect(rows.nth(2).locator(".usage-name")).toBeInViewport({
          ratio: 1,
        });
        await expect(
          rows.nth(2).locator(".usage-window-cell").first(),
          "the next account's first window fits",
        ).toBeInViewport({ ratio: 1 });
        if (windowCount === 2)
          await expect(rows.nth(2)).toBeInViewport({ ratio: 1 });
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(390);
        const first = rows.first();
        const nameLeft = (row: Locator) =>
          row
            .locator(".usage-name")
            .evaluate((element) => element.getBoundingClientRect().left);
        const expectAlignedNames = async (accountRows: Locator) => {
          const signedOut = accountRows.filter({
            has: page.getByRole("link", { name: "Войти" }),
          });
          expect(await nameLeft(signedOut)).toBe(
            await nameLeft(accountRows.first()),
          );
        };
        await expectAlignedNames(rows);
        const fullName = await first.locator(".usage-name").textContent();
        await opener(first).click();
        await expect(first.locator(".usage-detail-name")).toHaveText(fullName!);
        await expect(
          first.locator(
            '.usage-account-detail [data-window="seven_day_scoped.1"]',
          ),
        ).toHaveCount(windowCount - 2);
        if (windowCount === 2) {
          await page.setViewportSize({ width: 1200, height: 900 });
          await expectAlignedNames(
            page.locator(".usage-limits-table [data-account]"),
          );
        }
        await page.close();
      }
    },
  );
});

test("ADE-947 keeps long matrix headings compact and readable by keyboard @webkit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1200, height: 900 });
  const fixture = limitsPageFixture();
  const label = fixture.limits.accounts[0]!.label;
  await openCore(page, "section=limits", {
    ...fixture,
    spend: limitsLedger(fixture.limits.accounts, 1234),
  });
  const matrix = page.locator(".usage-matrix");
  const sort = matrix.getByRole("button", { name: label, exact: true });
  const heading = matrix.getByRole("columnheader", {
    name: label,
    exact: true,
  });
  await expect(sort).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  expect(
    await heading.evaluate((element) => element.getBoundingClientRect().width),
    "the long account heading fits a compact column",
  ).toBeLessThanOrEqual(184);
  await expect(sort).toHaveAttribute("title", label);
  await expect(sort).toHaveAccessibleName(label);
  expect(await sort.evaluate((element) => element.scrollWidth)).toBeGreaterThan(
    await sort.evaluate((element) => element.clientWidth),
  );

  await matrix.getByRole("button", { name: "Итого", exact: true }).focus();
  await page.keyboard.press("Tab");
  await expect(sort).toBeFocused();
  await expect(sort).toHaveCSS("white-space", "normal");
  expect(
    await sort.evaluate((element) => element.scrollWidth),
  ).toBeLessThanOrEqual(await sort.evaluate((element) => element.clientWidth));
  await page.keyboard.press("Enter");
  await expect(heading).toHaveAttribute("aria-sort", "descending");
});

test("ADE-947 keeps the old-core Antigravity refresh in the opened row @webkit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, "section=limits");
  await fold(page, "accounts").click();
  const line = accountRow(page, "gemini-2");
  await expect(line.locator("[data-account-status]")).toHaveText(
    "Можно работать",
  );
  await expect(line).toContainText("Лимит неизвестен");
  await expect(line).not.toContainText("Обновить");
  await expect(opener(line)).toHaveAttribute("aria-expanded", "false");
  await opener(line).click();
  await expect(line.locator(".usage-account-detail")).toContainText(
    "Лимитов нет. Проверьте установку agy и вход.",
  );
  await expect(
    line.getByRole("button", { name: "Обновить лимиты: gemini-2" }),
  ).toBeEnabled();
});

test.describe(() => {
  test.use({ timezoneId: "UTC" });
  test(
    "ADE-1146 Limits rows, details and empty state @webkit",
    {
      annotation: {
        type: "why-widths",
        description:
          "The phone places the periods below the account. The desktop aligns both periods and the status in four columns.",
      },
    },
    async ({ page }, info) => {
      const availableAt = "2026-12-29T10:00:00.000Z";
      const firstReset = "2026-12-30T00:00:00.000Z";
      const laterReset = "2026-12-31T08:00:00.000Z";
      const quotaWindow = (
        name: string,
        kind: "week" | "five_hour",
        usedPercent: number,
        reset = laterReset,
      ): Common_UsageLimitWindow => ({
        name,
        class: kind,
        used_percent: usedPercent,
        reached: usedPercent === 100,
        resets_at: reset,
        window_minutes: kind === "week" ? 10080 : 300,
        ends_at: reset,
        ends_by: "reset",
        state: "current",
      });
      const row = (
        index: number,
        label: string,
        windows: Common_UsageLimitWindow[],
      ) =>
        ({
          ...limits.accounts[0]!,
          client: "claude_code",
          sign_in: "signed_in",
          label,
          account_id: `01a254bc-f780-7004-8004-13300000110${index}`,
          projects: [],
          reading: {
            state: "fresh",
            source: "claude_usage_control",
            read_at: availableAt,
            completeness: "complete",
            headline: windows[0]?.name ?? null,
            windows,
          },
        }) satisfies LimitsRow;
      const blocked = row(
        1,
        "Основной аккаунт Claude для разработки и проверки большого проекта",
        [
          quotaWindow("seven_day", "week", 100),
          { ...quotaWindow("seven_day_scoped.1", "week", 1), model: "Fable" },
        ],
      );
      const stopped = {
        ...row(2, "Запасной аккаунт Claude для автоматических проверок", [
          quotaWindow("seven_day", "week", 99, firstReset),
          quotaWindow("five_hour", "five_hour", 0),
        ]),
        pace: {
          mode: "slowed",
          reasons: [
            {
              reason: "new_worker_room",
              window: "seven_day",
              used_percent: 99,
              until: firstReset,
            },
          ],
        },
      } satisfies LimitsRow;
      const ready = row(3, "Отдельный аккаунт Claude для ревью изменений", [
        quotaWindow("seven_day", "week", 45),
        { ...quotaWindow("seven_day_scoped.1", "week", 85), model: "Fable" },
      ]);
      const unknown = {
        ...row(4, "Аккаунт Claude без показаний", []),
        reading: { state: "none", why: "no_reading" },
      } satisfies LimitsRow;
      const almost = row(6, "Аккаунт Claude с двумя лимитами", [
        quotaWindow("seven_day", "week", 84),
        quotaWindow("five_hour", "five_hour", 90, firstReset),
      ]);

      const grouped = {
        ...row(5, "Аккаунт для моделей с отдельными лимитами", [
          quotaWindow("Gemini Models.weekly", "week", 41),
          quotaWindow("Claude and GPT models.weekly", "week", 7),
          quotaWindow("Gemini Models.short", "five_hour", 8, firstReset),
          quotaWindow(
            "Claude and GPT models.short",
            "five_hour",
            13,
            firstReset,
          ),
        ]),
        client: "antigravity",
      } satisfies LimitsRow;

      await page.setViewportSize({ width: 390, height: 844 });
      await page.clock.setFixedTime(new Date(availableAt));
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      await openCore(page, "section=limits", {
        limits: {
          ...limits,
          as_of: availableAt,
          visible_refresh: true,
          accounts: [blocked, stopped, ready, almost, grouped, unknown],
        },
      });
      const accountRow = (account: LimitsRow) =>
        page.locator(`[data-account="${account.account_id}"]`);
      const list = page.locator('[data-usage="limits"] > .usage-answer');
      for (const width of [390, 1200, 1024, 1440]) {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await expectColumns(page);
        const first = accountRow(blocked);
        const week = first.locator('[data-period="week"]');
        await expect(list.locator("[data-account]")).toHaveCount(6);
        await expect(list.locator(".limits-overview")).toContainText("4 из 6");
        await expect(list.locator(".limits-overview time")).toHaveAttribute(
          "datetime",
          firstReset,
        );
        await expect(first.locator(".usage-name")).toHaveText(blocked.label);
        await expect(
          first.locator('[data-period="five_hour"] .limits-period-windows'),
        ).toHaveText("нет");
        await expect(week.locator(".usage-percent")).toHaveText("0 %");
        await expect(week.locator(".ov-bar-fill")).toHaveCSS("width", "0px");
        await expect(week.locator("time")).toHaveAttribute(
          "datetime",
          laterReset,
        );
        await expect(first.locator("[data-model-summary]")).toHaveCount(0);
        await expect(
          accountRow(stopped).locator(
            '[data-period="five_hour"] .limits-window-value',
          ),
        ).toHaveAttribute("data-muted", "");
        await expect(
          accountRow(ready).locator("[data-model-summary]"),
        ).toContainText(/Fable.*15\s%.*Мало/u);
        await expect(
          accountRow(unknown).locator("[data-account-status]"),
        ).toHaveText("Можно работать");
        await expect(
          accountRow(unknown).locator('[data-period="five_hour"]'),
        ).toContainText("Нет данных");
        await expect(accountRow(unknown).locator(".ov-bar")).toHaveCount(0);
        const almostRow = accountRow(almost);
        const now = almostRow.locator("[data-account-status]");
        await expect(now).toHaveText("Почти кончился");
        await expect(now).toHaveAttribute("data-tone", "danger");
        await expect(
          almostRow.locator('[data-period="five_hour"] .limits-window-number'),
        ).toHaveText(/10\s%\s*Почти кончился/);
        await expect(
          almostRow.locator('[data-period="week"] .limits-window-number'),
        ).toHaveText(/16\s%\s*Мало/);

        for (const period of ["week", "five_hour"])
          await expect(
            accountRow(grouped).locator(
              `[data-period="${period}"] .usage-window-name`,
            ),
          ).toHaveText(["Gemini", "Claude и GPT"]);
        await expectWholeForecastWords(
          list.locator(".limits-now, .limits-period"),
        );
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await captureAt(
          list.locator(".limits-overview"),
          info,
          "ade-1146-ru-closed",
        );

        await opener(first).click();
        await expect(opener(first)).toHaveAttribute("aria-expanded", "true");
        const detail = list.locator(".usage-account-detail");
        const fable = detail.locator('[data-window="seven_day_scoped.1"]');
        await expect(fable).toContainText("Недоступна до 31 дек., 08:00");
        await expect(fable.locator(".ov-bar")).toHaveCount(0);
        await expect(week.locator(".usage-percent")).toHaveText("0 %");
        await captureAt(detail, info, "ade-1146-ru-expanded");
        await opener(first).click();
      }

      await page.evaluate(() => {
        const bridge = (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE;
        bridge.replaceLimits([], false);
      });
      await emit(page, "usage", "usage.limits.updated", {
        account_id: blocked.account_id,
      });
      await expect(list.locator(".section-empty-title")).toHaveText(
        "Аккаунтов нет",
      );
      await expect(
        list.locator("[data-account], .limits-overview"),
      ).toHaveCount(0);
      await page.setViewportSize({ width: 390, height: 844 });
      await captureAt(
        list.locator(".section-empty"),
        info,
        "ade-1146-ru-empty",
      );
    },
  );
});
