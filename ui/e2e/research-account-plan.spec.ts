import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { shot } from "./support/core-build";

const copy = {
  ru: {
    accounts: "Аккаунты",
    defaults: "План для новых проектов",
    template: "Новый проект получит копию этого плана.",
    automatic: "Переключать при достижении доли или лимита",
    handover: "При смене клиента новый сеанс получит контекст роли.",
    weekly: "Доля недели",
    short: "Доля за 5 часов",
    advanced: "Дополнительно",
    realLimit: "5 часов: переключение по лимиту аккаунта.",
    unlimited: "Без ограничения",
    current: "Сейчас",
    next: "Следующий",
    activeUse: "На этом проекте: 24 % недели из 30 %",
    nextUse: "На этом проекте: 5 % недели",
    activeTotal: "Всего у аккаунта 61 %",
    nextTotal: "Всего у аккаунта 12 %",
    remove: "Удалить",
    up: "Выше",
    down: "Ниже",
    add: "Добавить аккаунт",
    save: "Сохранить",
    cancel: "Отмена",
    role: "Воркер 1",
    roleCheck: "Ревьюер 1",
    unavailable: "Нет доступного аккаунта",
    resolve: "Добавьте закреплённый Claude Code 1 в план.",
    activity: "Лента роли",
    switched: "Переключил на Codex 2: Codex 1 потратил 30 % на этом проекте",
    resumed: "Продолжил сеанс",
    reset: "Проверим Codex 1 после сброса недельного окна в 14:00.",
  },
  en: {
    accounts: "Accounts",
    defaults: "Plan for new projects",
    template: "New projects get a copy of this plan.",
    automatic: "Switch when the project share or account limit is reached",
    handover:
      "When the client changes, the new session receives the role’s context.",
    weekly: "Weekly share",
    short: "5-hour share",
    advanced: "Advanced",
    realLimit: "5-hour window: switch at the account limit.",
    unlimited: "Unlimited",
    current: "Current",
    next: "Next",
    activeUse: "This project: 24% of the weekly window, capped at 30%",
    nextUse: "This project: 5% of the weekly window",
    activeTotal: "Account total 61%",
    nextTotal: "Account total 12%",
    remove: "Remove",
    up: "Move up",
    down: "Move down",
    add: "Add account",
    save: "Save",
    cancel: "Cancel",
    role: "Worker 1",
    roleCheck: "Reviewer 1",
    unavailable: "No available account",
    resolve: "Add the pinned Claude Code 1 account to the plan.",
    activity: "Role feed",
    switched: "Switched to Codex 2: Codex 1 used 30% on this project",
    resumed: "Session resumed",
    reset: "We’ll check Codex 1 after its weekly window resets at 14:00.",
  },
} as const;

type Text = (typeof copy)[keyof typeof copy];

function share(label: string, unlimited: string, value?: number) {
  return `<div class="preview-share">
    <label>${label}
      <span class="preview-percent"><input type="number" min="0" max="100" step="1"
        ${value === undefined ? "disabled" : `value="${value}"`} /> %</span>
    </label>
    <label class="check"><input type="checkbox" ${value === undefined ? "checked" : ""} /> ${unlimited}</label>
  </div>`;
}

function plan(t: Text, template: boolean) {
  const rows = [
    {
      name: "Codex 1",
      current: true,
      use: t.activeUse,
      total: t.activeTotal,
      percent: 30,
    },
    {
      name: "Codex 2",
      current: false,
      use: t.nextUse,
      total: t.nextTotal,
      percent: undefined,
    },
  ];
  return `<section class="settings-section preview-plan" aria-labelledby="preview-heading">
    <h3 id="preview-heading">${template ? t.defaults : t.accounts}</h3>
    ${template ? `<p class="muted">${t.template}</p>` : `<p class="muted">${t.role}</p>`}
    <div class="settings-group">
      <label class="check"><input type="checkbox" checked /> ${t.automatic}</label>
      <p class="muted preview-note">${t.handover}</p>
      <ol class="preview-rows">
        ${rows
          .map(
            ({ name, current, use, total, percent }) => `<li>
          <div class="preview-account">
            <strong translate="no">${name}</strong>
            ${template ? "" : `<span class="preview-state">${current ? t.current : t.next}</span>`}
            <div class="account-actions preview-reorder">
              <button class="quiet" type="button" aria-label="${t.up} ${name}" ${current ? "disabled" : ""}>↑</button>
              <button class="quiet" type="button" aria-label="${t.down} ${name}" ${current ? "" : "disabled"}>↓</button>
              <button class="quiet" type="button">${t.remove}</button>
            </div>
          </div>
          ${template ? "" : `<p class="preview-usage">${use} <span class="muted">${total}</span></p>`}
          ${share(t.weekly, t.unlimited, percent)}
          <details><summary>${t.advanced}</summary>
            ${share(t.short, t.unlimited)}
            <p class="muted">${t.realLimit}</p>
          </details>
        </li>`,
          )
          .join("")}
      </ol>
    </div>
    ${
      template
        ? ""
        : `<p class="preview-blocked">
      <strong>${t.roleCheck} · ${t.unavailable}</strong>
      <span class="muted">${t.resolve}</span>
    </p>`
    }
    <div class="account-actions preview-footer">
      <button type="button" class="quiet">${t.add}</button>
      <button type="button" class="primary">${t.save}</button>
      <button type="button" class="quiet">${t.cancel}</button>
    </div>
  </section>`;
}

const previewCss = `
  .preview-plan :is(p, ol), .preview-switch, .preview-feed p { margin: 0; }
  .preview-plan, .preview-feed, .preview-switch { overflow-wrap: normal; word-break: normal; }
  .preview-rows { padding-inline-start: var(--space-4); }
  .preview-rows > li { padding-block: var(--space-2); }
  .preview-rows > li + li { border-block-start: 1px solid var(--border); }
  .preview-rows > li > * + * { margin-block-start: var(--space-1); }
  .preview-account, .preview-share, .preview-share label:first-child, .preview-percent {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: var(--space-1) var(--space-2);
  }
  .preview-reorder { margin-inline-start: auto; }
  .preview-reorder button { min-block-size: var(--touch-target); }
  .preview-state { color: var(--accent-text); font-size: var(--text-sm); }
  .preview-usage, .preview-note, .preview-blocked, .preview-plan summary { font-size: var(--text-sm); }
  .preview-usage span, .preview-blocked span { display: block; }
  .preview-percent input {
    box-sizing: border-box;
    inline-size: 4rem;
    min-block-size: var(--touch-target);
    padding-inline: var(--space-2);
    border: 1px solid var(--border);
    border-radius: 0.5rem;
    background: var(--surface-raised);
    color: var(--text);
    font: inherit;
  }
  .preview-share .check { margin-inline-start: var(--space-2); }
  .preview-plan summary { cursor: pointer; min-block-size: var(--touch-target); align-content: center; }
  .preview-footer { flex-wrap: wrap; }
  .preview-blocked { border-block-start: 1px solid var(--border); padding-block-start: var(--space-2); }
  .preview-blocked strong { color: var(--warn); }
  .preview-feed { margin-block-start: var(--space-4); }
`;

async function open(page: Page, route: string) {
  await page.goto(route);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page.addStyleTag({ content: previewCss });
  await page.evaluate(async () => {
    await document.fonts.ready;
  });
}

async function capture(page: Page, info: TestInfo, name: string) {
  await shot(page, {
    path: info.outputPath(`ade-272-${name}.png`),
    animations: "disabled",
  });
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(page.viewportSize()!.width);
}

// Review-only specimen: the views load ADE's built demo app. The inserted
// markup illustrates the proposed policy without wiring settings to storage.
for (const locale of ["ru", "en"] as const) {
  for (const width of [390, 1024, 1200, 1440]) {
    test(`ADE-272 ${locale} account plan at ${width}px`, async ({
      page,
      browserName,
    }, info) => {
      test.skip(
        browserName !== "chromium",
        "the Chromium review job draws this set",
      );
      await page.setViewportSize({ width, height: width === 390 ? 844 : 960 });
      await page.addInitScript((language) => {
        localStorage.setItem("ade.ui.language.v1", language);
      }, locale);
      const t = copy[locale];
      await open(page, "/?project=demo-lotos&tab=settings");
      await page.locator(".project-settings").evaluate(
        (target, content) => {
          target.insertAdjacentHTML("afterbegin", content);
        },
        plan(t, false),
      );
      const planView = page.locator(".preview-plan");
      await expect(
        planView.getByRole("heading", { name: t.accounts }),
      ).toBeVisible();
      if (width >= 1024) await expect(page.locator("#projects")).toBeVisible();
      if (width >= 1200) await expect(page.locator(".sections")).toBeVisible();
      await capture(page, info, `project-${locale}-${width}`);

      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        await expect(page.locator("dialog.drawer[open]")).toBeVisible();
        await capture(page, info, `project-${locale}-1024-drawer`);
      }

      if (width === 390 || width === 1440) {
        const details = planView.locator("details").first();
        await details.locator("summary").click();
        if (width === 390) {
          await planView.locator(".preview-footer").evaluate((target) => {
            target.scrollIntoView({ block: "end" });
          });
        }
        await expect(
          details.getByLabel(t.short, { exact: true }),
        ).toBeDisabled();
        await capture(page, info, `advanced-${locale}-${width}`);

        await open(page, "/?section=settings&settings=accounts");
        await page
          .locator(".settings-section[data-settings=accounts]")
          .evaluate(
            (target, content) => {
              target.outerHTML = content;
            },
            plan(t, true),
          );
        await expect(
          page.getByRole("heading", { name: t.defaults }),
        ).toBeVisible();
        await capture(page, info, `default-${locale}-${width}`);
      }

      if (width === 1440) {
        await open(page, "/?project=demo-lotos&tab=agents");
        const worker = page.locator("button[data-opener='roster:w1']");
        await worker.click();
        await page.locator(".agent-head").evaluate((header, labels) => {
          const account = header.querySelector("dd[translate=no]");
          if (account) account.textContent = "Codex 2";
          header.insertAdjacentHTML(
            "afterend",
            `
            <p class="agent-hint preview-switch">${labels.switched}</p>
            <p class="muted">${labels.reset}</p>
            <section class="settings-section preview-feed">
              <h3>${labels.activity}</h3>
              <p class="muted">13:42 · ${labels.resumed}</p>
              <p>${labels.switched}</p>
            </section>`,
          );
        }, t);
        await expect(page.getByText(t.switched, { exact: true })).toHaveCount(
          2,
        );
        await capture(page, info, `activity-${locale}-1440`);
      }
    });
  }
}
