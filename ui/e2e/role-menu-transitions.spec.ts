import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ahead,
  roles,
  spareAccount,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  holdAnswers,
  releaseAnswers,
} from "./support/late-answer";
const replace = "Заменить агента, модель или аккаунт…";
const move = "Перенести сессию на другой аккаунт…";
const newSession = "Новая сессия получит контекст прежней.";
const sameSession = "Разговор продолжится с того же места.";
const transferActions =
  /^(Заменить агента.*…|Сменить аккаунт…|Перенести сессию на другой аккаунт…)$/;

test.use({ viewport: { width: 390, height: 844 } });

async function openRole(
  page: Page,
  state: "working" | "movable" | "file-unavailable",
) {
  const atLimit = state !== "working";
  const roleState = atLimit ? "at_limit" : "waiting_input";
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: accounts.map((account) =>
      account.id === spareAccount ? { ...account, overage: "none" } : account,
    ),
    roles: roles.map((role) =>
      role.id === workerRole ? { ...role, state: roleState } : role,
    ),
    terminals: terminals.map((terminal) => {
      const agent = terminal.agent;
      if (terminal.id !== workerTerminal || !agent) return terminal;
      return {
        ...terminal,
        agent: {
          ...agent,
          state: roleState,
          session: {
            ...agent.session,
            verification: "verified",
            resumable: state !== "file-unavailable",
          },
          limit: atLimit
            ? { kind: "usage_limit", resets_at: ahead(30), source: "forwarder" }
            : null,
          usage: {
            input_tokens: 100,
            output_tokens: 20,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: null,
          },
        },
      };
    }),
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const header = page.locator(".project-terminals .role-tab-header");
  if (state === "movable")
    await expect(header.locator(".role-tab-limit")).toBeVisible();
  return header;
}

async function openRoleMenu(
  page: Page,
  state: "working" | "movable" | "file-unavailable",
) {
  const header = await openRole(page, state);
  const more = "Ещё действия";
  await header.getByRole("button", { name: more, exact: true }).click();
  return {
    header,
    menu: header.getByRole("group", { name: more, exact: true }),
  };
}

test(
  "@chromium role menu offers one replacement away from a limit",
  { tag: "@nightly-webkit" },
  async ({ page }, info) => {
    const { header, menu } = await openRoleMenu(page, "working");
    await expect(
      menu.getByRole("button", { name: transferActions }),
    ).toHaveCount(1);
    const replacement = menu.getByRole("button", {
      name: replace,
      exact: true,
    });
    await expect(replacement).toHaveAccessibleDescription(newSession);
    await shot(page, { path: info.outputPath("menu-one-ru-390.png") });
    await replacement.click();
    await expect(
      header.getByRole("form", { name: "Заменить агента", exact: true }),
    ).toBeVisible();
  },
);

test(
  "@chromium role menu offers replacement and move at a movable limit",
  { tag: "@nightly-webkit" },
  async ({ page }, info) => {
    const { header, menu } = await openRoleMenu(page, "movable");
    const choices = menu.getByRole("button", { name: transferActions });
    await expect(choices).toHaveText([replace, move]);
    await expect(choices.first()).toHaveAccessibleDescription(newSession);
    await expect(choices.last()).toHaveAccessibleDescription(sameSession);
    await shot(page, { path: info.outputPath("menu-two-ru-390.png") });
    await choices.last().click();
    await expect(
      header.getByRole("form", {
        name: "Перенести на другой аккаунт",
        exact: true,
      }),
    ).toBeVisible();
  },
);

test("@webkit role menu shows the blocked move reason above the new-session line", async ({
  page,
}, info) => {
  const { menu } = await openRoleMenu(page, "file-unavailable");
  const reason = "Файл сессии недоступен.";
  const choices = menu.getByRole("button", { name: transferActions });
  await expect(choices).toHaveCount(1);
  await expect(choices.first()).toHaveAccessibleName(replace);
  await expect(choices.first()).toHaveAccessibleDescription(
    `${reason} ${newSession}`,
  );
  const description = choices.first().locator("..");
  const why = description.getByText(reason, { exact: true });
  await expect(why).toBeVisible();
  const consequence = description.getByText(newSession, { exact: true });
  await expect(consequence).toBeVisible();
  const reasonBox = await why.boundingBox();
  const lineBox = await consequence.boundingBox();
  expect(reasonBox!.y + reasonBox!.height).toBeLessThanOrEqual(lineBox!.y);
  await shot(page, { path: info.outputPath("menu-blocked-ru-390.png") });
});

test(
  "@chromium English account search offers the move at a movable limit",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    const header = await openRole(page, "movable");
    await page.keyboard.press("Control+K");
    const palette = page.getByRole("dialog", {
      name: "Command palette",
      exact: true,
    });
    await palette.getByRole("combobox").fill("change account");
    await expect(
      palette.getByRole("option", {
        name: "Replace agent, model, or account…",
        exact: true,
      }),
    ).toBeVisible();
    await palette
      .getByRole("option", {
        name: "Move session to another account…",
        exact: true,
      })
      .click();
    await expect(
      header.getByRole("form", {
        name: "Move to another account",
        exact: true,
      }),
    ).toBeVisible();
  },
);

test("@webkit role menu has its full width away from a limit", async ({
  page,
}) => {
  await page.setViewportSize({ width: 800, height: 600 });
  const { menu } = await openRoleMenu(page, "working");
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  const width = await menu.evaluate((element) => {
    const rem = parseFloat(getComputedStyle(document.documentElement).fontSize);
    return element.getBoundingClientRect().width / rem;
  });
  expect(width).toBeCloseTo(23);
});

test("@webkit closing permissions keeps the height of the scrolled role menu", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 800, height: 600 });
  const { menu } = await openRoleMenu(page, "working");
  const permissions = menu.getByRole("button", {
    name: "Права в adehq",
    exact: true,
  });
  const form = menu.getByRole("form", { name: "Права в adehq" });
  const height = () => menu.evaluate((panel) => panel.clientHeight);
  const scrollToBottom = () =>
    menu.evaluate((panel) => {
      panel.scrollTop = panel.scrollHeight;
      return panel.scrollTop;
    });

  await expect(permissions).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  const before = await height();
  expect(await scrollToBottom()).toBeGreaterThan(0);
  await permissions.click();
  await expect(form.getByRole("radio", { checked: true })).toBeFocused();
  expect(await scrollToBottom()).toBeGreaterThan(0);
  await page.keyboard.press("Escape");
  await expect(form).toHaveCount(0);
  await expect(permissions).toBeFocused();
  await expect.poll(height).toBe(before);
  expect(await scrollToBottom()).toBeGreaterThan(0);
  const afterPlacement = await menu.evaluate((panel) => {
    window.dispatchEvent(new Event("resize"));
    return panel.clientHeight;
  });
  expect(afterPlacement).toBe(before);
  await shot(page, {
    path: info.outputPath("role-menu-scrolled-ru-800.png"),
    animations: "disabled",
  });
});

for (const state of ["working", "file-unavailable"] as const) {
  test(`@webkit short role menu clips an action on each opening (${state})`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 800, height: 600 });
    await addLateAnswers(page);
    const header = await openRole(page, state);
    const more = "Ещё действия";
    const toggle = header.getByRole("button", { name: more, exact: true });
    const menu = header.getByRole("group", { name: more, exact: true });
    const op = "agent.client_prompts";
    await answerWith(page, op, { prompts: "asks" });
    await holdAnswers(page, op);
    await toggle.click();
    await answerIsLate(page);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const cut = () =>
      menu.evaluate((element) => {
        const bottom =
          element.getBoundingClientRect().top +
          element.clientTop +
          element.clientHeight;
        return {
          overflows: element.scrollHeight > element.clientHeight,
          cutsAction: [
            ...element.querySelectorAll(".role-tab-action > button"),
          ].some((button) => {
            const row = button.getBoundingClientRect();
            return row.top + 2 < bottom && row.bottom - 2 > bottom;
          }),
        };
      });
    expect.soft(await cut(), "first opening with answer pending").toEqual({
      overflows: true,
      cutsAction: true,
    });
    await releaseAnswers(page);
    await page.evaluate(
      () => new Promise<void>((done) => requestAnimationFrame(() => done())),
    );
    await toggle.click();
    await expect(menu).toBeHidden();
    await toggle.click();
    expect(await cut(), "next opening with answer settled").toEqual({
      overflows: true,
      cutsAction: true,
    });
  });
}

for (const [width, height] of [
  [390, 844],
  [800, 600],
  [1440, 950],
] as const) {
  test(`@webkit ADE-889 frame role menu at ${width}px`, async ({
    browser,
  }, info) => {
    for (const state of ["working", "file-unavailable", "movable"] as const) {
      const page = await browser.newPage({
        viewport: { width, height },
        locale: "ru-RU",
      });
      try {
        const { menu } = await openRoleMenu(page, state);
        const choices = menu.getByRole("button", { name: transferActions });
        await expect(choices).toHaveCount(state === "movable" ? 2 : 1);
        await expect(choices.first()).toBeVisible();
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await shot(page, {
          path: info.outputPath(`menu-${state}-ru-${width}.png`),
          animations: "disabled",
        });
      } finally {
        await page.close();
      }
    }
  });
}

for (const [width, height] of [
  [390, 844],
  [800, 600],
] as const) {
  test(`@webkit ADE-889 frame model source at ${width}px`, async ({
    browser,
  }, info) => {
    for (const [locale, source, words] of [
      ["ru", "vendor_client", "От Claude Code"],
      ["en", "vendor_cache", "From the Claude Code cache"],
    ] as const) {
      const page = await browser.newPage({
        viewport: { width, height },
        locale,
      });
      try {
        await page.addInitScript(
          (lang) => localStorage.setItem("ade.ui.language.v1", lang),
          locale,
        );
        await addLateAnswers(page);
        const header = await openRole(page, "working");
        await answerWith(page, "account.model_options", {
          default_model: "claude-opus-5-5",
          models: [
            {
              id: "claude-opus-5-5",
              output_micros_per_mtok: null,
              efforts: null,
            },
          ],
          efforts: [],
          catalog: {
            account_id: accounts[0]?.id,
            account_kind: "subscription",
            source,
            fetched_at: null,
            stale_at: null,
            published_on: null,
            refreshable: false,
            status: "ready",
            error: null,
          },
        });
        const ru = locale === "ru";
        await header
          .getByRole("button", {
            name: ru ? "Ещё действия" : "More actions",
            exact: true,
          })
          .click();
        await header
          .getByRole("button", {
            name: ru ? replace : "Replace agent, model, or account…",
            exact: true,
          })
          .click();
        const footer = header.locator(".model-catalog-footer");
        await expect(footer).toHaveText(words);
        await footer.scrollIntoViewIfNeeded();
        await expect(footer).toBeInViewport({ ratio: 0.99 });
        await shot(page, {
          path: info.outputPath(`model-source-${locale}-${width}.png`),
        });
      } finally {
        await page.close();
      }
    }
  });
}

for (const width of [390, 800]) {
  test(`@webkit ADE-889 frame a tab without a program account at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 600 });
    await openRole(page, "working");
    await page
      .getByRole("button", { name: "Аккаунты вкладки", exact: true })
      .click();
    const menu = page.locator(".tab-accounts-list");
    const copy = menu
      .getByText(
        /^Вкладка открыта без аккаунта .+\. Программа использует папку из вашего окружения\.$/,
      )
      .first();
    await expect(copy).toBeVisible();
    await copy.scrollIntoViewIfNeeded();
    await expect(copy).toBeInViewport({ ratio: 0.99 });
    await shot(page, { path: info.outputPath(`tab-accounts-ru-${width}.png`) });
  });
}
