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
    activeUse: "Израсходовано 24\u00a0% при пределе проекта 30\u00a0% (неделя)",
    nextUse: "Этот проект израсходовал 5\u00a0% недельного лимита аккаунта",
    activeTotal: "У аккаунта осталось 39\u00a0% (неделя)",
    nextTotal: "У аккаунта осталось 88\u00a0% (неделя)",
    claudeUse: "Израсходовано 13\u00a0% при пределе проекта 30\u00a0% (неделя)",
    claudeTotal: "У аккаунта осталось 45\u00a0% (неделя)",
    rolePreview: "Предпросмотр для роли",
    ranking:
      "Модель выбирается по виду работы. Порядок аккаунтов действует при одинаковой модели и уровне усилий.",
    overflow: "Резервные аккаунты",
    overflowHelp: "Используются, когда ни один основной аккаунт не подходит.",
    overflowMax: "Максимум общего расхода",
    window: "Окно лимита",
    weekWindow: "Неделя",
    shortWindow: "5 часов",
    overflowAdd: "Добавить резервный аккаунт",
    drag: "Перетащить",
    remove: "Удалить",
    up: "Выше",
    down: "Ниже",
    add: "Добавить аккаунт",
    save: "Сохранить",
    cancel: "Отмена",
    role: "Воркер 1",
    reviewer: "Ревьюер 1",
    roleCheck: "Ревьюер 2",
    unavailable: "Нет доступного аккаунта",
    resolve: "Для этого вида работы нужна подходящая модель.",
    edit: "Изменить план",
    activity: "Лента роли",
    switched: "Переключил с Codex 1 на Codex 2",
    resumed: "Продолжил сеанс",
    reset: "Проверим Codex 1 после сброса недельного окна в четверг в 14:00.",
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
    activeUse: "24% used against the project's 30% limit (week)",
    nextUse: "This project used 5% of the account's weekly limit",
    activeTotal: "Account has 39% left (week)",
    nextTotal: "Account has 88% left (week)",
    claudeUse: "13% used against the project's 30% limit (week)",
    claudeTotal: "Account has 45% left (week)",
    rolePreview: "Preview by role",
    ranking:
      "The work kind picks the model. Account order breaks ties for the same model and effort.",
    overflow: "Overflow accounts",
    overflowHelp: "Used when every primary account is spent or blocked.",
    overflowMax: "Maximum total account use",
    window: "Limit window",
    weekWindow: "Week",
    shortWindow: "5 hours",
    overflowAdd: "Add overflow account",
    drag: "Drag",
    remove: "Remove",
    up: "Move up",
    down: "Move down",
    add: "Add account",
    save: "Save",
    cancel: "Cancel",
    role: "Worker 1",
    reviewer: "Reviewer 1",
    roleCheck: "Reviewer 2",
    unavailable: "No available account",
    resolve: "This kind of work needs an account with a supported model.",
    edit: "Edit plan",
    activity: "Role feed",
    switched: "Switched from Codex 1 to Codex 2",
    resumed: "Session resumed",
    reset:
      "We’ll check Codex 1 after its weekly window resets Thursday at 14:00.",
  },
} as const;

type Text = (typeof copy)[keyof typeof copy];

function share(label: string, unlimited: string, value?: number) {
  return `<div class="preview-share">
    <label>${label}
      <span class="preview-percent"><input type="number" min="0" max="100" step="1"
        ${value === undefined ? "disabled" : `value="${value}"`} /><span aria-hidden="true">%</span></span>
    </label>
    <label class="check"><input type="checkbox" ${value === undefined ? "checked" : ""} /> ${unlimited}</label>
  </div>`;
}

function accountRow(
  t: Text,
  name: string,
  index: number,
  count: number,
  state = "",
) {
  return `<div class="preview-account">
    <button class="quiet preview-drag" type="button" aria-label="${t.drag} ${name}">⠿</button>
    <strong translate="no">${name}</strong>
    <span class="preview-state" data-preview-account="${name}">${state}</span>
    <div class="account-actions preview-reorder">
      <button class="quiet" type="button" aria-label="${t.up} ${name}" ${index === 0 ? "disabled" : ""}>↑</button>
      <button class="quiet" type="button" aria-label="${t.down} ${name}" ${index + 1 === count ? "disabled" : ""}>↓</button>
      <button class="quiet" type="button" aria-label="${t.remove} ${name}">${t.remove}</button>
    </div>
  </div>`;
}

function plan(t: Text, template: boolean) {
  const rows = [
    {
      name: "Claude Code 1",
      state: "",
      use: t.claudeUse,
      total: t.claudeTotal,
      percent: 30,
    },
    {
      name: "Codex 1",
      state: t.current,
      use: t.activeUse,
      total: t.activeTotal,
      percent: 30,
    },
    {
      name: "Codex 2",
      state: t.next,
      use: t.nextUse,
      total: t.nextTotal,
      percent: undefined,
    },
  ];
  return `<section class="settings-section preview-plan" aria-labelledby="preview-heading">
    <h3 id="preview-heading" tabindex="-1">${template ? t.defaults : t.accounts}</h3>
    ${
      template
        ? `<p class="muted">${t.template}</p>`
        : `<label class="preview-role">${t.rolePreview}
        <select id="preview-role"><option value="worker">${t.role}</option><option value="reviewer">${t.reviewer}</option></select>
      </label>`
    }
    <p class="muted preview-note">${t.ranking}</p>
    <div class="settings-group">
      <label class="check"><input type="checkbox" checked /> ${t.automatic}</label>
      <p class="muted preview-note">${t.handover}</p>
      <ol class="preview-rows">
        ${rows
          .map(
            ({ name, state, use, total, percent }, index) => `<li>
          ${accountRow(t, name, index, rows.length, template ? "" : state)}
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
      <div class="account-actions"><button type="button" class="quiet">${t.add}</button></div>
      <section class="preview-overflow" aria-labelledby="preview-overflow">
        <h4 id="preview-overflow">${t.overflow}</h4>
        <p class="muted preview-note">${t.overflowHelp}</p>
        <ol class="preview-rows">
          <li>
            ${accountRow(t, "Codex 3", 0, 1)}
            ${share(t.overflowMax, t.unlimited, 80)}
            <label class="preview-window">${t.window}
              <select><option>${t.weekWindow}</option><option>${t.shortWindow}</option></select>
            </label>
          </li>
        </ol>
        <div class="account-actions"><button type="button" class="quiet">${t.overflowAdd}</button></div>
      </section>
    </div>
    ${
      template
        ? ""
        : `<div class="preview-blocked">
      <strong>${t.roleCheck} · ${t.unavailable}</strong>
      <span class="muted">${t.resolve}</span>
      <button type="button" class="quiet" data-preview-edit>${t.edit}</button>
    </div>`
    }
    <div class="account-actions preview-footer">
      <button type="button" class="primary">${t.save}</button>
      <button type="button" class="quiet">${t.cancel}</button>
    </div>
  </section>`;
}

const previewCss = `
  .preview-plan :is(p, ol), .preview-switch, .preview-feed p { margin: 0; }
  .preview-plan, .preview-feed, .preview-switch { overflow-wrap: normal; word-break: normal; }
  .preview-rows { padding-inline-start: var(--space-4); }
  .preview-role, .preview-overflow { display: grid; gap: var(--space-2); }
  .preview-role select, .preview-window select { justify-self: start; max-inline-size: 100%; }
  .preview-window { display: flex; flex-wrap: wrap; align-items: center; gap: var(--space-2); }
  .preview-overflow { padding-block-start: var(--space-3); }
  .preview-drag { cursor: grab; }
  .preview-state:empty { display: none; }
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
  .preview-blocked button { margin-block-start: var(--space-2); }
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
        (target, preview) => {
          const existing = target.querySelector(".project-accounts");
          if (existing) {
            existing.outerHTML = preview.content;
          } else {
            // The demo has no core account data. Its catalogue sits just
            // before the Accounts slot in the real settings component.
            const catalogue = target.querySelector(".catalogue-project");
            if (!catalogue)
              throw new Error("Missing project Settings catalogue");
            catalogue.insertAdjacentHTML("afterend", preview.content);
          }
          const role = target.querySelector<HTMLSelectElement>("#preview-role");
          role?.addEventListener("change", () => {
            const status =
              role.value === "worker" ? preview.worker : preview.reviewer;
            for (const element of target.querySelectorAll(
              "[data-preview-account]",
            )) {
              const account = element.getAttribute("data-preview-account");
              element.textContent =
                account === status.current
                  ? preview.current
                  : account === status.next
                    ? preview.next
                    : "";
            }
          });
          target
            .querySelector("[data-preview-edit]")
            ?.addEventListener("click", () => {
              target.querySelector<HTMLElement>("#preview-heading")?.focus();
            });
        },
        {
          content: plan(t, false),
          current: t.current,
          next: t.next,
          worker: { current: "Codex 1", next: "Codex 2" },
          reviewer: { current: "Claude Code 1", next: "" },
        },
      );
      const planView = page.locator(".preview-plan");
      const accountsHeading = planView.getByRole("heading", {
        name: t.accounts,
        exact: true,
      });
      await expect(accountsHeading).toBeVisible();
      if (width >= 1024) await expect(page.locator("#projects")).toBeVisible();
      if (width >= 1200) await expect(page.locator(".sections")).toBeVisible();
      await accountsHeading.evaluate((element) => {
        element.scrollIntoView({ block: "start" });
      });
      await capture(page, info, `project-${locale}-${width}`);

      if (width === 1024) {
        await page.locator(".topbar-menu").click();
        await expect(page.locator("dialog.drawer[open]")).toBeVisible();
        await capture(page, info, `project-${locale}-1024-drawer`);
        await page.keyboard.press("Escape");
        await expect(page.locator("dialog.drawer[open]")).toHaveCount(0);
      }

      if (width === 390 || width === 1440) {
        const details = planView.locator("details").first();
        await details.locator("summary").click();
        const shortShare = details.getByRole("spinbutton", {
          name: t.short,
          exact: true,
        });
        await expect(shortShare).toBeDisabled();
        await details.evaluate((element) => {
          element.scrollIntoView({ block: "center" });
        });
        await capture(page, info, `advanced-${locale}-${width}`);
      }

      await planView.locator("#preview-overflow").evaluate((element) => {
        element.scrollIntoView({ block: "center" });
      });
      await capture(page, info, `overflow-${locale}-${width}`);

      if (width === 1440) {
        const role = planView.locator("#preview-role");
        await role.selectOption("reviewer");
        await expect(
          planView.locator('[data-preview-account="Claude Code 1"]'),
        ).toHaveText(t.current);
        await accountsHeading.evaluate((element) => {
          element.scrollIntoView({ block: "start" });
        });
        await capture(page, info, `review-role-${locale}-1440`);
      }

      if (width === 390 || width === 1440) {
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
