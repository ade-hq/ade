import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type APIRequestContext,
  type Page,
  type TestInfo,
} from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  projectName: string;
};

const text = {
  en: {
    tab: "Agents",
    roles: "Roles",
    addRole: "Add role",
    proposals: "Proposals",
    decisions: "Decisions",
    status: "Status",
    waiting: "Waiting for you",
    round: "Round",
  },
  ru: {
    tab: "Агенты",
    roles: "Роли",
    addRole: "Добавить роль",
    proposals: "Предложения",
    decisions: "Решения",
    status: "Статус",
    waiting: "Ждёт вас",
    round: "Раунд",
  },
} as const;

type Section = "roles" | "proposals" | "decisions" | "status";

async function action(request: APIRequestContext, name: string) {
  const response = await request.post("/_phone-e2e/owner-pages", {
    params: { action: name },
    timeout: 50_000,
  });
  expect(response.ok(), `fixture action ${name}`).toBe(true);
  return response.json();
}

async function openProject(page: Page) {
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 20_000 });
}

async function desktopRails(page: Page) {
  await page.addStyleTag({
    content: `
    @media (min-width: 1024px) and (max-width: 1199px) {
      .workspace { grid-template-columns: var(--sections-width) minmax(0, 1fr); }
      .sections { grid-row: 2; grid-column: 1; display: flex; }
      .shell { grid-row: 2; grid-column: 2; }
      .topbar-menu { display: none; }
    }
  `,
  });
}

async function shots(
  page: Page,
  info: TestInfo,
  section: Section,
  content?: string,
) {
  for (const lang of ["en", "ru"] as const) {
    await page.evaluate(
      (locale) => localStorage.setItem("ade.ui.language.v1", locale),
      lang,
    );
    await page.setViewportSize({ width: 1440, height: 980 });
    await page.reload();
    const view = page.getByRole("tabpanel", {
      name: text[lang].tab,
      exact: true,
    });
    await expect(
      page.getByRole("tab", { name: text[lang].tab, exact: true }),
    ).toBeVisible({ timeout: 20_000 });
    await view
      .getByRole("link", { name: text[lang][section], exact: true })
      .click();
    if (section === "roles") {
      await expect(
        view.getByRole("button", { name: text[lang].addRole, exact: true }),
      ).toBeVisible();
      await expect(
        view.locator(".owner-pages-roster .agent-row-state"),
      ).toHaveText(text[lang].waiting);
    } else if (content) {
      const ready =
        section === "status"
          ? view.getByRole("heading", { name: content, exact: true, level: 3 })
          : view.getByText(content, { exact: true });
      await expect(ready).toBeVisible();
    }
    if (section === "status") {
      await expect(
        view
          .locator(".owner-page-status-role")
          .filter({
            has: page.getByRole("heading", { name: content, exact: true }),
          })
          .getByText(text[lang].waiting, { exact: true }),
      ).toBeVisible();
    }
    if (section === "proposals") {
      const meta = view.locator(".owner-page-card header .owner-pages-meta");
      const date = await meta.locator("time").textContent();
      expect(date?.trim()).toBeTruthy();
      await expect(meta).toHaveText(
        `Release · Release PM · ${text[lang].round} 1 · ${date}`,
      );
    }
    await desktopRails(page);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    for (const width of [390, 1024, 1200, 1440]) {
      await page.setViewportSize({ width, height: 980 });
      if (width !== 390) {
        await expect(page.locator(".sections")).toBeVisible();
        await expect(page.locator(".rail .project-list")).toBeVisible();
      }
      await expect(view).toBeVisible();
      const widthFits = await view.evaluate(
        (element) => element.scrollWidth <= element.clientWidth + 1,
      );
      expect(widthFits, `${lang} ${section} at ${width}`).toBe(true);
      if (width === 390) {
        const nav = view.locator(".owner-pages-nav");
        const tops = await nav
          .getByRole("link")
          .evaluateAll((links) =>
            links.map((link) => link.getBoundingClientRect().top),
          );
        expect(new Set(tops).size).toBe(1);
        await expect(nav).toHaveCSS("overflow-x", "auto");
      }
      if (section === "proposals") {
        const image = view.getByRole("img", { name: "Phone capture" });
        await view.locator(".owner-pages-media").scrollIntoViewIfNeeded();
        await expect
          .poll(() =>
            image.evaluate((img: HTMLImageElement) => img.naturalWidth),
          )
          .toBeGreaterThan(0);
        await page.evaluate(() =>
          document.querySelector(".project-page")?.scrollTo(0, 0),
        );
      }
      await page.screenshot({
        path: info.outputPath(`${section}-${lang}-${width}.png`),
        animations: "disabled",
      });
    }
  }
}

test.use({ locale: "en-US" });
test("real role CLI and paired phone share proposals, verdict mail and decision history", async ({
  page,
  request,
}, info) => {
  test.setTimeout(210_000);
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const { link } = (await offer.json()) as { link: string };
  await page.setViewportSize({ width: 1440, height: 980 });
  await page.goto(link);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await openProject(page);
  const overview = page.getByRole("tab", { name: "Overview", exact: true });
  const agentsTab = page.getByRole("tab", { name: "Agents", exact: true });
  await expect(overview).toHaveAttribute("aria-selected", "true");
  await expect(agentsTab).toHaveCount(0);
  const overviewUrl = page.url();
  for (const [tab, section] of [
    ["agents", "proposals"],
    ["agents", "decisions"],
    ["agents", "status"],
    ["team", "proposals"],
  ] as const) {
    const link = new URL(overviewUrl);
    link.searchParams.set("tab", tab);
    link.searchParams.set("team", section);
    await page.goto(link.href);
    await expect(overview).toHaveAttribute("aria-selected", "true");
    await expect(agentsTab).toHaveCount(0);
    await expect(page.locator(".owner-pages")).toHaveCount(0);
  }

  const { id } = (await action(request, "seed")) as { id: string };
  await page.goto(overviewUrl);
  await expect(
    page.getByRole("tab", { name: "Team", exact: true }),
  ).toHaveCount(0);
  await agentsTab.click();
  await expect(page.locator(".owner-pages-nav a")).toHaveText([
    "Roles",
    "Proposals",
    "Decisions",
    "Status",
  ]);
  await expect(page.locator(".owner-pages-nav [aria-current=page]")).toHaveText(
    "Roles",
  );
  await page.getByRole("link", { name: "Proposals", exact: true }).click();
  await shots(page, info, "proposals", "Release checklist");

  await page.setViewportSize({ width: 390, height: 880 });
  const view = page.locator(".owner-pages");
  const image = view.getByRole("img", { name: "Phone capture" });
  await expect(image).toBeVisible();
  await expect
    .poll(() => image.evaluate((img: HTMLImageElement) => img.naturalWidth))
    .toBeGreaterThan(0);
  await action(request, "wait");
  await view
    .getByRole("button", { name: "Approve checklist", exact: true })
    .click();
  await view
    .getByLabel("Ваш комментарий (необязательно)")
    .fill("Use the checklist for the next release.");
  await view.getByRole("button", { name: "Записать ответ" }).click();
  await expect(
    view.getByText("Use the checklist for the next release.", { exact: true }),
  ).toBeVisible();
  const { waited, detail } = (await action(request, "verdict")) as {
    waited: { state: string; messages: unknown[] };
    detail: { round: { number: number; verdict: unknown } };
  };
  expect(waited.state).toBe("met");
  expect(waited.messages).toHaveLength(1);
  expect(waited.messages[0]).toMatchObject({
    owner_source: "phone",
    proposal_verdict: {
      proposal_id: id,
      round: 1,
      revision: 1,
      option_id: "approve",
    },
  });
  expect(detail.round).toMatchObject({
    number: 1,
    verdict: { revision: 1, option_id: "approve", by: { surface: "phone" } },
  });

  await view
    .getByRole("button", { name: "Открыть раунд", exact: true })
    .click();
  await action(request, "wait");
  await view
    .getByRole("button", { name: "Revise checklist", exact: true })
    .click();
  await view
    .getByLabel("Ваш комментарий (обязательно)")
    .fill("Add the desktop view to the checklist.");
  await view.getByRole("button", { name: "Записать ответ" }).click();
  await expect(
    view.getByText("Add the desktop view to the checklist.", { exact: true }),
  ).toBeVisible();
  const revised = (await action(request, "verdict")) as {
    waited: { state: string; messages: unknown[] };
    detail: { verdict_history: { revision: number }[] };
  };
  expect(revised.waited.state).toBe("met");
  expect(revised.waited.messages).toHaveLength(1);
  expect(revised.waited.messages[0]).toMatchObject({
    proposal_verdict: {
      proposal_id: id,
      round: 1,
      revision: 2,
      option_id: "revise",
    },
  });
  expect(
    revised.detail.verdict_history.map(({ revision }) => revision),
  ).toEqual([2, 1]);
  await action(request, "next-round");
  await expect(
    view.getByText("The revised checklist covers both surfaces.", {
      exact: true,
    }),
  ).toBeVisible();

  await view.getByRole("link", { name: "Решения", exact: true }).click();
  await action(request, "add");
  await expect(
    view.getByRole("heading", { name: "Release", exact: true }),
  ).toBeVisible();
  await expect(
    view.getByText("Choose the checklist", { exact: true }),
  ).toBeVisible();
  await action(request, "replace");
  await expect(
    view.getByText("Share the checklist", { exact: true }),
  ).toBeVisible();
  await expect(
    view.getByText("Choose the checklist", { exact: true }),
  ).toHaveCount(0);
  await expect(view.getByText("Действующие", { exact: true })).toHaveCount(1);
  await shots(page, info, "decisions", "Share the checklist");

  await action(request, "withdraw");
  await expect(
    view.getByText("Share the checklist", { exact: true }),
  ).toHaveCount(0);
  await view.getByRole("button", { name: "Отозванные" }).click();
  await expect(
    view.getByText("Review the checklist again before the next release."),
  ).toBeVisible();
  await view.getByRole("button", { name: "История решения" }).click();
  await expect(
    view.getByText("Choose the checklist", { exact: true }),
  ).toBeVisible();
  await expect(
    view.getByText("Review the checklist again before the next release."),
  ).toBeVisible();

  await shots(page, info, "status", "Release PM");
  await expect(view.getByText("not_github", { exact: true })).toHaveCount(0);
  await expect(
    view.getByRole("heading", { name: "Постоянные роли", exact: true }),
  ).toBeVisible();
  await expect(
    view.getByRole("heading", { name: /^(Исполнители|Другие роли)$/ }),
  ).toHaveCount(0);
  await expect(
    view.getByRole("button", { name: "Открыть терминал", exact: true }),
  ).toBeVisible();

  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  await page.getByRole("tab", { name: "Агенты", exact: true }).click();
  await expect(
    page.getByRole("tab", { name: "Команда", exact: true }),
  ).toHaveCount(0);
  await expect(page.locator(".owner-pages-nav a")).toHaveText([
    "Роли",
    "Предложения",
    "Решения",
    "Статус",
  ]);
  await expect(page.locator(".owner-pages-nav [aria-current=page]")).toHaveText(
    "Роли",
  );
  const agents = page.getByRole("tabpanel", { name: "Агенты", exact: true });
  await expect(
    agents.getByRole("button", { name: "Добавить роль", exact: true }),
  ).toBeVisible();
  await agents.getByRole("link", { name: "Предложения", exact: true }).click();
  await expect(
    agents.getByText("Release checklist", { exact: true }),
  ).toBeVisible();
  await expect(
    agents.getByRole("button", { name: "Добавить роль", exact: true }),
  ).toHaveCount(0);
  await shots(page, info, "roles");

  await page.setViewportSize({ width: 390, height: 980 });
  await agents.getByRole("link", { name: "Роли", exact: true }).focus();
  await page.keyboard.press("Tab");
  const focused = agents.getByRole("link", {
    name: "Предложения",
    exact: true,
  });
  await expect(focused).toBeFocused();
  const outline = await focused.evaluate((element) => {
    const style = getComputedStyle(element);
    return {
      width: parseFloat(style.outlineWidth),
      offset: parseFloat(style.outlineOffset),
    };
  });
  expect(outline.width).toBeGreaterThan(0);
  expect(outline.width + outline.offset).toBeLessThanOrEqual(0);
});
