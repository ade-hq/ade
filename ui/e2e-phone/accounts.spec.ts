// ADE-57 (S10-c): the accounts screen against a real core with synthetic
// client homes (ui/e2e-phone/core.mjs): ~/.claude with a Rulesync marker,
// ~/.codex, and none for Qwen Code and Antigravity. Each test pairs this
// browser anew and starts with no live account, so each stands alone.
import { readFileSync } from "node:fs";
import {
  expect,
  test,
  type APIRequestContext,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";

const fixture = JSON.parse(readFileSync(".tmp/phone-e2e.json", "utf8")) as {
  origin: string;
  home: string;
  projectName: string;
};
const claudeHome = `${fixture.home}/.claude`;
const codexHome = `${fixture.home}/.codex`;
// ADE-74: folders of another program that hold a sign-in, nowhere a
// documented place points at (ui/e2e-phone/core.mjs).
const workClaudeHome = `${fixture.home}/.config/other-tool/profiles/work`;
const workCodexHome = `${fixture.home}/.config/other-tool/codex-work`;

test.use({ locale: "ru-RU" });
test.describe.configure({ timeout: 90_000 });

async function openAccounts(
  page: Page,
  request: APIRequestContext,
): Promise<Locator> {
  expect((await request.post("/_phone-e2e/accounts/reset")).ok()).toBe(true);
  const offer = await request.post("/_phone-e2e/offer");
  expect(offer.ok()).toBe(true);
  const { link } = (await offer.json()) as { link: string };
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(link);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await expect(
    page.getByText(fixture.projectName, { exact: true }).first(),
  ).toBeVisible({ timeout: 20_000 });
  // ADE-73: the accounts are a section of Настройки.
  await page.goto("/?section=settings&settings=accounts");
  const screen = page.getByRole("region", { name: "Аккаунты агентов" });
  await expect(screen).toBeVisible({ timeout: 20_000 });
  return screen;
}

const client = (screen: Locator, name: string) =>
  screen.getByRole("region", { name, exact: true });

const account = (section: Locator, label: string) =>
  section.locator(".account").filter({
    has: section.page().getByText(label, { exact: true }),
  });

const defaultBadge = (item: Locator) =>
  item.getByText("По умолчанию", { exact: true });

/** The screen at desktop and phone widths, in Russian. */
async function shots(
  page: Page,
  screen: Locator,
  info: TestInfo,
  name: string,
) {
  // Each capture sets its own width: a screen opened at phone width must not
  // be saved as the desktop view.
  await page.setViewportSize({ width: 1440, height: 900 });
  await expect(screen).toBeVisible();
  const desktop = await screen.boundingBox();
  await screen.screenshot({ path: info.outputPath(`${name}-1440.png`) });
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(screen).toBeVisible();
  const phone = await screen.boundingBox();
  await screen.screenshot({ path: info.outputPath(`${name}-390.png`) });
  await page.setViewportSize({ width: 1440, height: 900 });
  // The two captures are two layouts, not one.
  expect(desktop?.width ?? 0).toBeGreaterThan(phone?.width ?? Infinity);
}

/** The project's terminals (ADE-73: their own tab), at phone width. */
async function openProjectTerminals(page: Page): Promise<Locator> {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 20_000 });
  await page.getByRole("tab", { name: "Терминалы" }).click();
  return page.locator(".project-terminals");
}

/** Terminal text is read from xterm's accessibility tree. */
async function readTerminals(page: Page) {
  // ADE-73: the switch is in Настройки's «Общие» section; the test goes on
  // in «Аккаунты».
  const sections = page.getByRole("navigation", { name: "Разделы настроек" });
  await sections.getByRole("link", { name: /^Общие/ }).click();
  await page
    .getByRole("switch", { name: "Экранный диктор в терминале" })
    .check();
  await sections.getByRole("link", { name: /^Аккаунты/ }).click();
}

/** ADE-73: a client's CLI starts from «⋯» beside «Новый терминал». */
async function openLaunches(terminals: Locator) {
  await terminals
    .getByRole("button", { name: "Терминал с агентом", exact: true })
    .click();
}

/** ADE-73: the project's agent starts from its card on «Обзор». */
async function startAgentFromCard(page: Page) {
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  // Before its first start, «Запустить агента» opens the form.
  await page
    .locator(".single-agent")
    .getByRole("button", { name: "Запустить агента", exact: true })
    .click();
  await page
    .locator(".single-agent-start")
    .getByRole("button", { name: "Запустить Claude Code", exact: true })
    .click();
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
}

/** ADE-73: «Добавить папку» and «Новый аккаунт» are in the client's «⋯». */
const addMenu = (section: Locator) =>
  section.getByRole("button", { name: /^Добавить аккаунт / });

/** ADE-73: an account's actions are in its «⋯». */
const accountMenu = (item: Locator) =>
  item.getByRole("button", { name: /^Действия: / });

/** ADE-73: the found folders open under «Найдено: N». */
async function openFound(section: Locator) {
  const toggle = section.getByRole("button", { name: /^Найдено: \d+$/ });
  await expect(toggle).toBeVisible({ timeout: 30_000 });
  if ((await toggle.getAttribute("aria-expanded")) !== "true")
    await toggle.click();
}

/** ADE-73: an account's folder, billing and steps open under its name. */
async function openDetails(item: Locator) {
  const toggle = item.getByRole("button", { name: /^Подробнее: / });
  if ((await toggle.getAttribute("aria-expanded")) !== "true")
    await toggle.click();
  // Whether the button took the press, apart from what the details then show.
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
}

async function openCreate(section: Locator) {
  await addMenu(section).click();
  await section
    .getByRole("button", { name: "Новый аккаунт", exact: true })
    .click();
  return section.locator("form");
}

async function create(section: Locator, label: string) {
  const form = await openCreate(section);
  await form.getByLabel("Название", { exact: true }).fill(label);
  await form.getByRole("button", { name: "Создать", exact: true }).click();
  await expect(form).toHaveCount(0);
  return account(section, label);
}

test("lists each client with the folders found and the first Antigravity steps", async ({
  page,
  request,
}, info) => {
  const screen = await openAccounts(page, request);
  // Review B1: the introduction says what a new tab gets (accounts.md 3.3).
  await expect(
    screen.getByText(
      "Настройки, история и вход каждого аккаунта хранятся в его папке. Новая вкладка adehq получает для каждой программы аккаунт проекта или аккаунт по умолчанию. Если аккаунта нет, его папка недоступна или вход не выполнен либо истёк, вкладка откроется без этого аккаунта. Программа возьмёт папку из вашего окружения, как в обычном терминале.",
      { exact: true },
    ),
  ).toBeVisible();
  for (const name of ["Claude Code", "Codex", "Qwen Code", "Antigravity"])
    await expect(
      client(screen, name).getByText("Аккаунтов пока нет.", { exact: true }),
    ).toBeVisible();

  const claude = client(screen, "Claude Code");
  await openFound(claude);
  await expect(
    claude.getByRole("button", {
      name: `Добавить папку ${claudeHome}`,
      exact: true,
    }),
  ).toBeVisible({ timeout: 30_000 });
  await expect(claude.getByText("Похоже, сюда пишет Rulesync")).toBeVisible();
  await expect(claude.getByText("Установлен, версия 2.1.340")).toBeVisible();
  await openFound(client(screen, "Codex"));
  await expect(
    client(screen, "Codex").getByRole("button", {
      name: `Добавить папку ${codexHome}`,
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    client(screen, "Qwen Code").getByRole("button", {
      name: /^Добавить папку \//,
    }),
  ).toHaveCount(0);
  // ADE-73: and no folded list that could hide one.
  await expect(
    client(screen, "Qwen Code").getByRole("button", { name: /^Найдено: / }),
  ).toHaveCount(0);

  const antigravity = client(screen, "Antigravity");
  await expect(
    antigravity.getByText("Запустите agy в терминале и войдите в браузере."),
  ).toBeVisible();
  await expect(
    antigravity.getByRole("button", { name: "Новый аккаунт" }),
  ).toHaveCount(0);
  // ADE-73: and no «⋯» that could hide it.
  await expect(addMenu(antigravity)).toHaveCount(0);
  await shots(page, screen, info, "accounts-found");
});

test("hands over selected Rulesync files and retries a second handover after a row write fails", async ({
  page,
  request,
}, info) => {
  // On a fresh CI runner the preview provisions the pinned Rulesync runtime.
  test.setTimeout(180_000);
  const screen = await openAccounts(page, request);
  const claude = client(screen, "Claude Code");
  const endpoint = "/_phone-e2e/accounts/rulesync-handover";
  const disk = async (
    action: "seed" | "read" | "block_row" | "unblock_row" | "clean",
    accountId?: string,
  ) => {
    const params = new URLSearchParams({ action });
    if (accountId) params.set("accountId", accountId);
    const response = await request.post(`${endpoint}?${params}`);
    expect(response.ok()).toBe(true);
    return (await response.json()) as {
      source: string;
      hashes: Record<string, string>;
      number: number | null;
      manifest: { path: string; owner: string }[] | null;
      projection: { path: string; owner: string }[] | null;
      projectionState: { state: string; reason: string | null } | null;
    };
  };
  expect((await request.post(`${endpoint}?action=read&path=..`)).status()).toBe(
    400,
  );
  const before = await disk("seed");
  expect(before.hashes).toHaveProperty(["rules/owner-handover.md"]);
  expect(before.hashes).toHaveProperty(["rules/owner-kept.md"]);
  try {
    // Refresh detection once the two source rules and their live outputs exist.
    await page.reload();
    await openFound(claude);
    const found = claude.getByRole("button", {
      name: `Добавить папку ${claudeHome}`,
      exact: true,
    });
    await found.click({ timeout: 30_000 });
    const form = claude.locator("form");
    await expect(
      form.getByText(/^Не выбирайте вход через Console\./),
    ).toBeVisible();
    await expect(form.getByText(/сохранятся.*деталях аккаунта/)).toBeVisible();
    await expect(
      form.getByRole("radio", { name: "adehq", exact: true }),
    ).toHaveCount(0);
    await form.getByRole("button", { name: "Добавить", exact: true }).click();

    const added = account(claude, "Claude Code");
    await openDetails(added);
    await expect(
      added.getByText("пишет другая программа", { exact: true }),
    ).toBeVisible();
    await expect(defaultBadge(added)).toBeVisible();
    await expect(found).toHaveCount(0);
    const accountId = await added.getAttribute("data-account-id");
    if (!accountId) throw new Error("The registered account has no ID");
    expect(await disk("read", accountId)).toEqual(before);

    async function activated(id: string, target: string) {
      await expect
        .poll(
          async () => {
            const { projection, projectionState } = await disk("read", id);
            return { projection, projectionState };
          },
          { timeout: 30_000 },
        )
        .toEqual({
          projection: [{ path: `${claudeHome}/rules/${target}`, owner: "ade" }],
          projectionState: { state: "ok", reason: null },
        });
      return disk("read", id);
    }

    const choices = added.locator(".accounts-generator");
    async function reviewFiles() {
      await added
        .getByRole("button", { name: "Кто обновляет эту папку?" })
        .click();
      await expect(
        choices.getByRole("radio", { name: "Оставить как есть" }),
      ).toBeChecked();
      await choices
        .getByRole("textbox", { name: "Папка с настройками Rulesync" })
        .fill(before.source);
      await choices.getByRole("button", { name: "Найти источник" }).click();
      await choices
        .getByRole("radio", { name: "Передать выбранное adehq" })
        .check();
      const preview = choices.getByRole("button", { name: "Посмотреть файлы" });
      await preview.click();
      // Each preview runs Rulesync in scratch. Wait for the action to finish before checking its rows.
      await expect(preview).toBeEnabled({ timeout: 110_000 });
      await expect(choices.getByRole("alert")).toHaveCount(0);
    }
    await reviewFiles();
    const selected = choices.getByRole("checkbox", {
      name: /owner-handover\.md/,
    });
    const retained = choices.getByRole("checkbox", { name: /owner-kept\.md/ });
    await expect(selected).toBeEnabled();
    await expect(selected).not.toBeChecked();
    await expect(retained).toBeEnabled();
    await expect(retained).not.toBeChecked();
    await selected.check();
    const confirm = choices.getByRole("checkbox", {
      name: "Выбранные файлы и записи будет обновлять только adehq",
    });
    const handover = choices.getByRole("button", {
      name: "Передать выбранное adehq",
    });
    await expect(confirm).not.toBeChecked();
    await expect(handover).toBeDisabled();
    expect(await disk("read", accountId)).toEqual(before);
    await shots(page, claude, info, "accounts-sole-writer");

    await confirm.check();
    await expect(handover).toBeEnabled();
    await handover.click();
    await expect(added.getByText("пишет adehq", { exact: true })).toBeVisible();
    const after = await activated(accountId, "owner-handover.md");
    expect(after.number).toBe(0);
    expect(after.manifest).toEqual([
      { path: `${claudeHome}/rules/owner-handover.md`, owner: "ade" },
    ]);
    expect(after.projection).toEqual(after.manifest);
    expect(after.hashes["rules/owner-handover.md"]).not.toBe(
      before.hashes["rules/owner-handover.md"],
    );
    expect(after.hashes).toEqual({
      ...before.hashes,
      "rules/owner-handover.md": after.hashes["rules/owner-handover.md"],
    });

    await accountMenu(added).click();
    await added.getByRole("button", { name: "Изменить: Claude Code" }).click();
    const edit = added.locator("form");
    await edit.getByRole("radio", { name: /^Вы сами/ }).check();
    await edit.getByRole("button", { name: "Сохранить", exact: true }).click();
    const stopped = added.getByText("ведёте вы сами, adehq туда не пишет", {
      exact: true,
    });
    await expect(stopped).toBeVisible();
    expect(await disk("read", accountId)).toEqual(after);

    await page.reload();
    await openDetails(added);
    await reviewFiles();
    await expect(retained).toBeEnabled();
    await retained.check();
    await confirm.check();
    await disk("block_row", accountId);
    await handover.click();
    await expect(choices.getByRole("alert")).toBeVisible();
    await expect(stopped).toBeVisible();
    const interrupted = await disk("read", accountId);
    expect(interrupted.number).toBeGreaterThan(after.number ?? -1);
    expect(interrupted.manifest).toEqual([
      { path: `${claudeHome}/rules/owner-kept.md`, owner: "ade" },
    ]);
    expect(interrupted.projection).toBeNull();
    expect(interrupted.hashes).toEqual(after.hashes);

    await disk("unblock_row");
    await handover.click();
    await expect(added.getByText("пишет adehq", { exact: true })).toBeVisible();
    const retried = await activated(accountId, "owner-kept.md");
    expect(retried.number).toBe((interrupted.number ?? -1) + 1);
    expect(retried.manifest).toEqual(interrupted.manifest);
    expect(retried.projection).toEqual(retried.manifest);
    expect(retried.hashes["rules/owner-kept.md"]).not.toBe(
      after.hashes["rules/owner-kept.md"],
    );
    expect(retried.hashes).toEqual({
      ...after.hashes,
      "rules/owner-kept.md": retried.hashes["rules/owner-kept.md"],
    });
  } finally {
    await disk("clean");
  }
});

test("offers projection choices when editing an external home without a generator hint", async ({
  page,
  request,
}) => {
  const screen = await openAccounts(page, request);
  const codex = client(screen, "Codex");
  await openFound(codex);
  await codex
    .getByRole("button", { name: `Добавить папку ${codexHome}`, exact: true })
    .click();
  const registration = codex.locator("form");
  await registration.getByRole("radio", { name: /^Другая программа/ }).check();
  await registration
    .getByRole("button", { name: "Добавить", exact: true })
    .click();

  const added = account(codex, "Codex");
  await openDetails(added);
  await expect(
    added.getByText("пишет другая программа", { exact: true }),
  ).toBeVisible();
  await accountMenu(added).click();
  await added.getByRole("button", { name: "Изменить: Codex" }).click();
  const edit = added.locator("form");
  await expect(
    edit.getByRole("radio", { name: /^Другая программа/ }),
  ).toBeChecked();
  await expect(
    edit.getByRole("radio", { name: "adehq", exact: true }),
  ).toBeEnabled();
  await edit.getByRole("radio", { name: /^Вы сами/ }).check();
  await edit.getByRole("button", { name: "Сохранить", exact: true }).click();
  await expect(
    added.getByText("ведёте вы сами, adehq туда не пишет", { exact: true }),
  ).toBeVisible();
});

test("creates an account in a folder adehq makes for it", async ({
  page,
  request,
}) => {
  const screen = await openAccounts(page, request);
  const codex = client(screen, "Codex");
  await addMenu(codex).click();
  await codex
    .getByRole("button", { name: "Новый аккаунт", exact: true })
    .click();
  const form = codex.locator("form");
  await form.getByLabel("Название", { exact: true }).fill("Codex рабочий");
  await form.getByRole("radio", { name: /^Проверено:/ }).check();
  // 1.4: what the answer allows: adehq moves a session only to such an account.
  await expect(
    form.getByText(
      "Проверьте это в настройках аккаунта у поставщика. adehq переносит сессии только на аккаунты с ответом «Проверено».",
      { exact: true },
    ),
  ).toBeVisible();
  await form.getByRole("button", { name: "Создать", exact: true }).click();

  const created = account(codex, "Codex рабочий");
  await openDetails(created);
  await expect(created.getByText("папка, созданная adehq")).toBeVisible();
  await expect(
    created.getByText("Подписка, сверх плана не тратит", { exact: true }),
  ).toBeVisible();
  await expect(created.locator(".path")).toContainText("/accounts/codex/");
  await expect(defaultBadge(created)).toBeVisible();
});

test("moves the default to another account and shows it beside the start", async ({
  page,
  request,
}, info) => {
  const screen = await openAccounts(page, request);
  const codex = client(screen, "Codex");
  const personal = account(codex, "Codex личный");
  const form = codex.locator("form");
  const label = form.getByLabel("Название", { exact: true });
  const holdRestore = async (hold: boolean) => {
    const reply = await request.post("/_phone-e2e/accounts/change", {
      data: {
        home: codexHome,
        change: hold ? "hold-codex-restore" : "release-codex-restore",
      },
    });
    expect(reply.ok()).toBe(true);
  };
  await holdRestore(true);
  try {
    await openFound(codex);
    await codex
      .getByRole("button", { name: `Добавить папку ${codexHome}`, exact: true })
      .click({ timeout: 30_000 });
    await label.fill("Codex личный");
    await form.getByRole("button", { name: "Добавить", exact: true }).click();
    await expect(defaultBadge(personal)).toBeVisible();
    await expect(
      form.getByRole("button", { name: "Отмена", exact: true }),
    ).toBeDisabled();

    // The account event arrived, but the restore reply is still pending.
    // The new form must use the default already shown in the account list.
    await openCreate(codex);
    await expect(
      form.getByRole("checkbox", { name: "Сделать аккаунтом по умолчанию" }),
    ).not.toBeChecked();
    await form.getByRole("button", { name: "Отмена", exact: true }).click();
    await openCreate(codex);
    await label.fill("Codex рабочий");
  } finally {
    await holdRestore(false);
  }

  await expect(
    codex
      .getByRole("status")
      .filter({ hasText: "«Codex личный» снова в списке" }),
  ).toBeVisible();
  await expect(label).toHaveValue("Codex рабочий");
  await form.getByRole("button", { name: "Создать", exact: true }).click();
  await expect(form).toHaveCount(0);
  const work = account(codex, "Codex рабочий");
  await expect(work).toBeVisible();
  await expect(defaultBadge(work)).toHaveCount(0);
  await accountMenu(work).click();
  await work
    .getByRole("button", { name: "Сделать по умолчанию: Codex рабочий" })
    .click();
  await expect(defaultBadge(work)).toBeVisible();
  await expect(defaultBadge(personal)).toHaveCount(0);
  await shots(page, screen, info, "accounts-default");

  // The project page names the account a new tab gets (3.1, 3.3).
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/");
  await page
    .locator("#projects .project-item")
    .filter({ has: page.getByText(fixture.projectName, { exact: true }) })
    .click({ timeout: 20_000 });
  await page.getByRole("tab", { name: "Терминалы" }).click();
  const starts = page.getByRole("list", { name: "Аккаунты для запуска" });
  await expect(starts.getByRole("listitem")).toHaveText([
    "Для Claude Code нет аккаунта. Программа возьмёт папку из вашего окружения.",
    "Codex: «Codex рабочий», по умолчанию",
  ]);
  await starts.scrollIntoViewIfNeeded();
  await page.screenshot({ path: info.outputPath("project-start-390.png") });
});

test("warns that new tabs get no account once the default is removed", async ({
  page,
  request,
}) => {
  const screen = await openAccounts(page, request);
  const codex = client(screen, "Codex");
  const first = await create(codex, "Codex первый");
  await expect(defaultBadge(first)).toBeVisible();
  await create(codex, "Codex второй");
  await accountMenu(first).click();
  await first
    .getByRole("button", { name: "Убрать из adehq: Codex первый" })
    .click();
  await first
    .getByRole("group", { name: "Убрать из adehq: Codex первый" })
    .getByRole("button", { name: "Да, убрать" })
    .click();
  await expect(first).toHaveCount(0);
  // 1.6: removing the default leaves the client without one.
  await expect(
    codex.getByText(
      "Аккаунта по умолчанию нет. Если для проекта аккаунт не выбран, новые вкладки откроются без аккаунта Codex. Сделайте один из аккаунтов аккаунтом по умолчанию.",
      { exact: true },
    ),
  ).toBeVisible();
});

test("removes an account from the list and keeps its folder", async ({
  page,
  request,
}, info) => {
  const screen = await openAccounts(page, request);
  const codex = client(screen, "Codex");
  const temporary = await create(codex, "Codex временный");
  const home = (await temporary.locator(".path").textContent())?.trim() ?? "";
  expect(home).toContain("/accounts/codex/");

  await accountMenu(temporary).click();
  await temporary
    .getByRole("button", { name: "Убрать из adehq: Codex временный" })
    .click();
  const question = temporary.getByRole("group", {
    name: "Убрать из adehq: Codex временный",
  });
  await expect(question).toContainText(
    `Папка ${home}, история и вход в ней останутся.`,
  );
  await shots(page, codex, info, "accounts-remove");
  await question.getByRole("button", { name: "Да, убрать" }).click();
  await expect(temporary).toHaveCount(0);

  // The folder is still there: adding it again brings the account back.
  await addMenu(codex).click();
  await codex
    .getByRole("button", { name: "Добавить папку", exact: true })
    .click();
  const form = codex.locator("form");
  await form.getByLabel("Абсолютный путь к папке Codex").fill(home);
  await form.getByLabel("Название", { exact: true }).fill("Codex временный");
  await form.getByRole("button", { name: "Добавить", exact: true }).click();
  // Review B4: the core saves this form's answers, and the notice says which.
  await expect(
    codex.getByRole("status").filter({
      hasText:
        "Аккаунт «Codex временный» снова в списке. Оплата: Подписка, траты сверх плана не проверены. Навыки и правила: ведёте вы сами, adehq туда не пишет.",
    }),
  ).toBeVisible();
  const back = account(codex, "Codex временный");
  await expect(back.locator(".path")).toHaveText(home);
  await openDetails(back);
  await expect(
    back.getByText("ведёте вы сами, adehq туда не пишет", { exact: true }),
  ).toBeVisible();
});

test("asks for the other-writer confirmation again when the folder changes", async ({
  page,
  request,
}) => {
  const screen = await openAccounts(page, request);
  const claude = client(screen, "Claude Code");
  await addMenu(claude).click();
  await claude
    .getByRole("button", { name: "Добавить папку", exact: true })
    .click();
  const form = claude.locator("form");
  const path = form.getByLabel("Абсолютный путь к папке Claude Code");
  await path.fill(claudeHome);
  await form.getByRole("radio", { name: "adehq", exact: true }).check();
  await expect(
    form.getByText("Эту папку adehq не проверял на следы других программ.", {
      exact: true,
    }),
  ).toBeVisible();
  const confirm = form.getByRole("checkbox", {
    name: "Ни Rulesync, ни другие программы больше не пишут в эту папку",
  });
  const add = form.getByRole("button", { name: "Добавить", exact: true });
  await confirm.check();
  await expect(add).toBeEnabled();

  // Review B2: the confirmation was for the previous folder.
  await path.fill(`${fixture.home}/.claude-work`);
  await expect(confirm).not.toBeChecked();
  await expect(add).toBeDisabled();
});

test("shows sign-in commands for the account's own folder on the computer running adehq", async ({
  page,
  request,
}, info) => {
  const screen = await openAccounts(page, request);
  const claude = client(screen, "Claude Code");
  await openFound(claude);
  await claude
    .getByRole("button", { name: `Добавить папку ${claudeHome}`, exact: true })
    .click({ timeout: 30_000 });
  await claude
    .locator("form")
    .getByRole("button", { name: "Добавить", exact: true })
    .click();
  const plain = account(claude, "Claude Code");
  await openDetails(plain);
  await plain.getByText("Как войти", { exact: true }).click();
  // Review B3: the default home with its variable removed (3.2), and for a
  // subscription the variables that outrank its sign-in (1.7).
  await expect(plain.locator(".accounts-command")).toHaveText(
    "env -u CLAUDE_CONFIG_DIR -u ANTHROPIC_AUTH_TOKEN -u ANTHROPIC_API_KEY -u CLAUDE_CODE_OAUTH_TOKEN -u ANTHROPIC_PROFILE -u CLAUDE_CODE_USE_BEDROCK -u CLAUDE_CODE_USE_VERTEX -u CLAUDE_CODE_USE_FOUNDRY claude auth login",
  );
  // This browser is a paired phone: the command belongs to the computer.
  await expect(
    plain.getByText(
      "Выполните в терминале на компьютере, где работает adehq:",
      {
        exact: true,
      },
    ),
  ).toBeVisible();

  const codex = client(screen, "Codex");
  await openFound(codex);
  await codex
    .getByRole("button", { name: `Добавить папку ${codexHome}`, exact: true })
    .click();
  await codex
    .locator("form")
    .getByRole("button", { name: "Добавить", exact: true })
    .click();
  const personal = account(codex, "Codex");
  await openDetails(personal);
  await personal.getByText("Как войти", { exact: true }).click();
  await expect(personal.locator(".accounts-command")).toHaveText(
    "env -u CODEX_HOME codex login",
  );
  const work = await create(codex, "Codex рабочий");
  const home = (await work.locator(".path").textContent())?.trim() ?? "";
  await openDetails(work);
  await work.getByText("Как войти", { exact: true }).click();
  await expect(work.locator(".accounts-command")).toHaveText(
    `env CODEX_HOME=${home} codex login`,
  );
  await shots(page, screen, info, "accounts-commands");
});

test("keeps «Сохранить» off until the edit differs from the saved account", async ({
  page,
  request,
}) => {
  const screen = await openAccounts(page, request);
  const codex = client(screen, "Codex");
  const work = await create(codex, "Codex рабочий");
  await accountMenu(work).click();
  await work.getByRole("button", { name: "Изменить: Codex рабочий" }).click();
  const form = work.locator("form");
  const save = form.getByRole("button", { name: "Сохранить", exact: true });
  const name = form.getByLabel("Название", { exact: true });
  // Review B5: an update with nothing to change is refused by the core.
  await expect(save).toBeDisabled();
  await name.fill("Codex рабочий 2");
  await expect(save).toBeEnabled();
  await name.fill("Codex рабочий");
  await expect(save).toBeDisabled();
  await form.getByRole("radio", { name: /^Проверено:/ }).check();
  await expect(save).toBeEnabled();
  await form.getByRole("radio", { name: "Не проверено", exact: true }).check();
  await expect(save).toBeDisabled();
});

test("wraps a long unbroken account name at phone width", async ({
  page,
  request,
}, info) => {
  const screen = await openAccounts(page, request);
  const codex = client(screen, "Codex");
  const long = `Codex-${"рабочий".repeat(10)}`;
  const item = await create(codex, long);
  await page.setViewportSize({ width: 390, height: 844 });
  await accountMenu(item).click();
  await item.getByRole("button", { name: `Изменить: ${long}` }).click();
  const heading = item.locator("form h5");
  await expect(heading).toHaveText(`Изменить «${long}»`);
  // Review: the heading breaks the name instead of pushing the card wider
  // than the screen. An unbroken heading widens itself, so its own overflow
  // stays zero; the card's does not.
  expect(
    await item.evaluate((element) => element.scrollWidth - element.clientWidth),
  ).toBe(0);
  await item.screenshot({
    path: info.outputPath("accounts-long-name-390.png"),
  });
});

test("starts Claude in the home of the account shown beside the start", async ({
  page,
  request,
}, info) => {
  const screen = await openAccounts(page, request);
  await readTerminals(page);
  const claude = await create(client(screen, "Claude Code"), "Claude рабочий");
  const claudeHome = (await claude.locator(".path").textContent())?.trim();
  const codex = await create(client(screen, "Codex"), "Codex рабочий");
  const codexHome = (await codex.locator(".path").textContent())?.trim();
  expect(claudeHome).toContain("/accounts/claude_code/");
  expect(codexHome).toContain("/accounts/codex/");

  const terminals = await openProjectTerminals(page);
  await expect(
    terminals
      .getByRole("list", { name: "Аккаунты для запуска" })
      .getByRole("listitem"),
  ).toHaveText([
    "Claude Code: «Claude рабочий», по умолчанию",
    "Codex: «Codex рабочий», по умолчанию",
  ]);
  const screenText = terminals.locator(".xterm-accessibility-tree");

  // Review B1: the fake claude prints the home it was started with (3.2).
  await openLaunches(terminals);
  await terminals
    .getByRole("button", {
      name: "Запустить Claude Code отдельно от агента проекта",
      exact: true,
    })
    .click();
  await expect(screenText).toContainText(
    `ADE57 CLAUDE_CONFIG_DIR=${claudeHome}`,
  );
  await terminals.screenshot({
    path: info.outputPath("project-launch-390.png"),
  });
});

test("starts Codex in the home of the account shown beside the start", async ({
  page,
  request,
}) => {
  const screen = await openAccounts(page, request);
  await readTerminals(page);
  const codex = await create(client(screen, "Codex"), "Codex рабочий");
  const codexHome = (await codex.locator(".path").textContent())?.trim();
  expect(codexHome).toContain("/accounts/codex/");

  const terminals = await openProjectTerminals(page);
  await expect(
    terminals
      .getByRole("list", { name: "Аккаунты для запуска" })
      .getByRole("listitem")
      .last(),
  ).toHaveText("Codex: «Codex рабочий», по умолчанию");
  // The fake codex prints the home it was started with (3.2).
  await openLaunches(terminals);
  const launch = terminals.getByRole("button", {
    name: "Запустить Codex отдельно от агента проекта",
    exact: true,
  });
  // Review B2: the launch names the account it uses.
  await expect(launch.locator(".terminal-launch-hint")).toBeVisible();
  await expect(launch.locator(".terminal-launch-hint")).toHaveText(
    "«Codex рабочий», по умолчанию",
  );
  await launch.click();
  await expect(terminals.locator(".xterm-accessibility-tree")).toContainText(
    `ADE57 CODEX_HOME=${codexHome}`,
  );
  // Review B1: a plain Codex CLI tab; the project's role starts only from
  // «Обзор» or «Агенты».
  await expect(
    terminals.getByRole("region", { name: "Agent", exact: true }),
  ).toHaveCount(0);
});

// ADE-204 review: «Как в системе» on a paired phone. The app loads apart from
// the first page, so the open terminal and Codex's mark must follow the
// system's change too, both ways, on the same connection.
test("an open Codex terminal follows the system's scheme both ways without reconnecting", async ({
  page,
  request,
}) => {
  await page.addInitScript(() => (window.ADE_RENDERER = "dom"));
  const screen = await openAccounts(page, request);
  await readTerminals(page);
  await create(client(screen, "Codex"), "Codex рабочий");
  const terminals = await openProjectTerminals(page);
  await openLaunches(terminals);
  await terminals
    .getByRole("button", {
      name: "Запустить Codex отдельно от агента проекта",
      exact: true,
    })
    .click();
  await expect(terminals.locator(".xterm-accessibility-tree")).toContainText(
    "ADE57 CODEX_HOME=",
  );
  const tab = terminals.getByRole("tab", { selected: true });
  const mark = tab.locator("img.client-mark");
  const rows = terminals.locator(".xterm-rows");
  const colour = () =>
    rows.evaluate((element) => getComputedStyle(element).color);
  const theme = () =>
    page.evaluate(() => document.documentElement.dataset.theme);
  const terminal = await tab.getAttribute("data-terminal");
  await expect.poll(theme).toBe("dark");
  await expect.poll(colour).toBe("rgb(241, 241, 243)");
  const darkMark = await mark.getAttribute("src");
  expect(darkMark).toBeTruthy();
  const sockets: string[] = [];
  page.on("websocket", (socket) => sockets.push(socket.url()));

  await page.emulateMedia({ colorScheme: "light" });
  await expect.poll(theme).toBe("light");
  await expect.poll(colour).toBe("rgb(22, 26, 40)");
  await expect(mark).not.toHaveAttribute("src", darkMark ?? "");
  const lightMark = await mark.getAttribute("src");

  await page.emulateMedia({ colorScheme: "dark" });
  await expect.poll(theme).toBe("dark");
  await expect.poll(colour).toBe("rgb(241, 241, 243)");
  await expect(mark).toHaveAttribute("src", darkMark ?? "");
  expect(lightMark).not.toBe(darkMark);

  // The same terminal on the same connection: nothing reconnected.
  await expect(tab).toHaveAttribute("data-terminal", terminal ?? "");
  await expect(terminals.locator(".xterm-accessibility-tree")).toContainText(
    "ADE57 CODEX_HOME=",
  );
  expect(sockets).toEqual([]);
});

for (const state of ["running", "exited"] as const) {
  test(`starts plain Codex beside the ${state} Claude role`, async ({
    page,
    request,
  }, info) => {
    const screen = await openAccounts(page, request);
    await readTerminals(page);
    await create(client(screen, "Claude Code"), "Claude рабочий");
    const codex = await create(client(screen, "Codex"), "Codex рабочий");
    const codexHome = (await codex.locator(".path").textContent())?.trim();
    expect(codexHome).toContain("/accounts/codex/");

    const terminals = await openProjectTerminals(page);
    await startAgentFromCard(page);
    // ADE-73: the terminals are tabs; the selected one names its terminal.
    const tabs = terminals.getByRole("tablist", { name: "Активный терминал" });
    const current = tabs.getByRole("tab", { selected: true });
    const role = terminals.getByRole("region", { name: "Agent", exact: true });
    const roleState = role.locator(".role-tab-state");
    const output = terminals.locator(".xterm-accessibility-tree");
    await expect(output).toContainText("ADE65 ready");
    const roleTab = String(await current.getAttribute("data-terminal"));

    await terminals.locator("textarea.xterm-helper-textarea").focus();
    await page.keyboard.type("Keep this Claude session");
    await page.keyboard.press("Enter");
    await expect(output).toContainText("ADE65 working 1");
    await expect(roleState).toHaveAttribute("data-state", "running");

    if (state === "exited") {
      await role
        .getByRole("button", { name: "Остановить", exact: true })
        .click();
      await role.getByRole("button", { name: "Да, остановить" }).click();
      await expect(roleState).toHaveAttribute("data-state", "ended");
    }

    const before = await request.post("/_phone-e2e/agent/state");
    expect(before.ok()).toBe(true);
    const originalRole: unknown = await before.json();
    if (state === "exited") {
      await page.keyboard.press("Control+K");
      const palette = page.getByRole("dialog", { name: "Палитра команд" });
      await palette.getByRole("combobox").fill("Запустить Codex");
      await palette.getByRole("option", { name: "Запустить Codex" }).click();
      const question = page.getByRole("dialog", {
        name: "Запустить Codex отдельно от агента проекта?",
        exact: true,
      });
      await expect(
        question.getByRole("heading", {
          name: "Запустить Codex отдельно от агента проекта?",
          exact: true,
        }),
      ).toBeVisible();
      await expect(
        question.getByText(
          "Аккаунт может быть платным. Сверх подписки возможна доплата.",
          { exact: true },
        ),
      ).toBeVisible();
      await question
        .getByRole("button", { name: "Запустить Codex", exact: true })
        .click();
    } else {
      await openLaunches(terminals);
      await terminals
        .getByRole("button", {
          name: "Запустить Codex отдельно от агента проекта",
          exact: true,
        })
        .click();
    }

    await expect(current).not.toHaveAttribute("data-terminal", roleTab);
    await expect(role).toHaveCount(0);
    await expect(output).toContainText(`ADE57 CODEX_HOME=${codexHome}`);
    await shots(page, terminals, info, `codex-beside-${state}-role`);

    await tabs.locator(`[data-terminal="${roleTab}"]`).click();
    await expect(
      role.locator(".role-tab-who").getByText("Claude Code", { exact: true }),
    ).toBeVisible();
    await expect(roleState).toHaveAttribute(
      "data-state",
      state === "exited" ? "ended" : "running",
    );
    if (state === "exited") {
      await expect(
        terminals.getByRole("status").filter({
          hasText: /^Агент остановлен в \d{2}:\d{2}$/,
        }),
      ).toBeVisible();
      await expect(terminals.locator(".xterm")).toHaveCount(0);
      await terminals.getByRole("button", { name: "Показать вывод" }).click();
      await expect(
        terminals.getByRole("region", { name: "Запись терминала" }),
      ).toContainText("ADE65 working 1");
    } else {
      // xterm pauses rendering, including accessibility updates, offscreen.
      await terminals.locator(".xterm-screen").scrollIntoViewIfNeeded();
      await expect(output).toContainText("ADE65 working 1");
    }
    const after = await request.post("/_phone-e2e/agent/state");
    expect(after.ok()).toBe(true);
    expect(await after.json()).toEqual(originalRole);
  });
}

test("shows the accounts a new tab was given", async ({ page, request }) => {
  const screen = await openAccounts(page, request);
  await create(client(screen, "Claude Code"), "Claude рабочий");
  await create(client(screen, "Codex"), "Codex рабочий");

  // 3.3: any new tab carries one binding per client with an account, and
  // the tab shows them.
  const terminals = await openProjectTerminals(page);
  await terminals
    .getByRole("button", { name: "Новый терминал", exact: true })
    .click();
  // Review B2: the tab row's «Аккаунты» opens the list.
  await terminals
    .getByRole("button", { name: "Аккаунты", exact: true })
    .click();
  await expect(terminals.locator(".tab-accounts")).toBeVisible();
  await expect(terminals.locator(".tab-accounts")).toHaveText(
    "Аккаунты вкладки: Claude Code «Claude рабочий», Codex «Codex рабочий»",
  );
});

/** Takes a fake client off PATH, or puts it back, on the core's computer. */
async function setClient(
  request: APIRequestContext,
  program: "claude" | "codex",
  installed: boolean,
) {
  const change = await request.post("/_phone-e2e/accounts/change", {
    data: installed ? { restoreClient: program } : { removeClient: program },
  });
  expect(change.ok()).toBe(true);
}

const notInstalled =
  "Claude Code не установлен. Кнопка «Запустить Claude» не сможет запустить программу.";

test("disables a start button while its client's program is missing", async ({
  page,
  request,
}, info) => {
  const screen = await openAccounts(page, request);
  await create(client(screen, "Claude Code"), "Claude рабочий");
  // The owner removed claude from PATH; its account stays registered.
  await setClient(request, "claude", false);

  // Review 2, B1: the core needs the program to start the tab at all. Review
  // 3, B2: the line, the button's state and its reason fail on their own.
  const terminals = await openProjectTerminals(page);
  await expect
    .soft(
      terminals
        .getByRole("list", { name: "Аккаунты для запуска" })
        .getByRole("listitem")
        .first(),
    )
    .toHaveText(notInstalled);
  const start = terminals.getByRole("button", {
    name: "Запустить Claude Code отдельно от агента проекта",
    exact: true,
  });
  await openLaunches(terminals);
  await expect.soft(start).toBeDisabled();
  await expect.soft(start).toHaveAccessibleDescription(notInstalled);
  await expect
    .soft(
      terminals.getByRole("button", {
        name: "Запустить Codex отдельно от агента проекта",
        exact: true,
      }),
    )
    .toBeEnabled();
  await terminals.screenshot({
    path: info.outputPath("project-not-installed-390.png"),
  });
});

test("enables the start button again once the client's program is back", async ({
  page,
  request,
}) => {
  const screen = await openAccounts(page, request);
  await create(client(screen, "Claude Code"), "Claude рабочий");
  await setClient(request, "claude", false);
  const terminals = await openProjectTerminals(page);
  const line = terminals
    .getByRole("list", { name: "Аккаунты для запуска" })
    .getByRole("listitem")
    .first();
  const start = terminals.getByRole("button", {
    name: "Запустить Claude Code отдельно от агента проекта",
    exact: true,
  });
  await openLaunches(terminals);
  await expect(start).toBeDisabled();
  const ready = "Claude Code: «Claude рабочий», по умолчанию";

  // Review 3, B1: the owner installs it again; the same account and
  // connection, no reload. Showing the terminals again asks the core again.
  await setClient(request, "claude", true);
  await page.getByRole("tab", { name: "CI", exact: true }).click();
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
  await expect(line).toHaveText(ready);
  await openLaunches(terminals);
  await expect(start).toBeEnabled();
  // ADE-73 review 2, N2: described by the account it uses, no longer by the
  // line saying the program is missing.
  await expect(start).toHaveAccessibleDescription(
    "«Claude рабочий», по умолчанию Аккаунт может быть платным. Сверх подписки возможна доплата.",
  );

  // So does the window getting focus back.
  await setClient(request, "claude", false);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(line).toHaveText(notInstalled);
  await expect(start).toBeDisabled();
  await setClient(request, "claude", true);
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(line).toHaveText(ready);
  await expect(start).toBeEnabled();
});

/** A Codex account whose folder the harness then changes behind the core. */
async function brokenHome(
  page: Page,
  request: APIRequestContext,
  change: "delete" | "file",
): Promise<Locator> {
  const screen = await openAccounts(page, request);
  const item = await create(client(screen, "Codex"), "Codex рабочий");
  const home = (await item.locator(".path").textContent())?.trim() ?? "";
  expect(home).toContain("/accounts/codex/");
  const changed = await request.post("/_phone-e2e/accounts/change", {
    data: { home, change },
  });
  expect(changed.ok()).toBe(true);
  // A new connection's snapshot reads each folder's state again (1.3).
  await page.reload();
  return account(
    client(page.getByRole("region", { name: "Аккаунты агентов" }), "Codex"),
    "Codex рабочий",
  );
}

test("warns on the card when an account's folder is deleted", async ({
  page,
  request,
}, info) => {
  const item = await brokenHome(page, request, "delete");
  // Review 2, B2.
  await expect(
    item.getByText(
      "Папки нет на диске: новые вкладки откроются без этого аккаунта. Верните папку на место или уберите эту запись.",
      { exact: true },
    ),
  ).toBeVisible({ timeout: 20_000 });
  await shots(page, item, info, "accounts-home-missing");
});

test("warns on the card when a file replaces an account's folder", async ({
  page,
  request,
}) => {
  const item = await brokenHome(page, request, "file");
  await expect(
    item.getByText(
      "По этому пути теперь файл, а не папка: новые вкладки откроются без этого аккаунта. Верните папку на место или уберите эту запись.",
      { exact: true },
    ),
  ).toBeVisible({ timeout: 20_000 });
});

test("opens the tab without a signed-out account it picked itself", async ({
  page,
  request,
}, info) => {
  // The harness's fake claude reports this home signed out (1.5).
  const home = `${fixture.home}/claude-signed-out`;
  const screen = await openAccounts(page, request);
  await readTerminals(page);
  const claude = client(screen, "Claude Code");
  await addMenu(claude).click();
  await claude
    .getByRole("button", { name: "Добавить папку", exact: true })
    .click();
  const form = claude.locator("form");
  await form.getByLabel("Абсолютный путь к папке Claude Code").fill(home);
  await form.getByLabel("Название", { exact: true }).fill("Claude без входа");
  await form.getByRole("button", { name: "Добавить", exact: true }).click();
  const item = account(claude, "Claude без входа");
  await expect(defaultBadge(item)).toBeVisible();
  await expect(
    item.getByText("Вход не выполнен", { exact: true }),
  ).toBeVisible();

  // 3.3: an account the core picked itself and cannot use is skipped, and
  // the tab opens without it.
  const terminals = await openProjectTerminals(page);
  await expect(
    terminals
      .getByRole("list", { name: "Аккаунты для запуска" })
      .getByRole("listitem")
      .first(),
  ).toHaveText(
    "Вкладка откроется без аккаунта «Claude без входа» для Claude Code. Причина: вход не выполнен. Программа возьмёт папку из вашего окружения.",
  );
  // The launch itself: no account home for the program, no binding on the tab.
  await openLaunches(terminals);
  await terminals
    .getByRole("button", {
      name: "Запустить Claude Code отдельно от агента проекта",
      exact: true,
    })
    .click();
  await expect(terminals.locator(".xterm-accessibility-tree")).toContainText(
    "ADE57 CLAUDE_CONFIG_DIR=(unset)",
  );
  await expect(terminals.locator(".tab-accounts")).toHaveCount(0);
  // Review B2: the tab's «Аккаунты» says why it runs without one.
  await terminals
    .getByRole("button", { name: "Аккаунты", exact: true })
    .click();
  const without = terminals.locator(".tab-accounts-without").first();
  await expect(without).toBeVisible();
  await expect(without).toHaveText(
    "Claude Code: без аккаунта. «Claude без входа» пропускается, вход не выполнен",
  );
  await terminals.screenshot({ path: info.outputPath("project-skip-390.png") });
});

const signInClients = [
  {
    name: "Claude Code",
    program: "claude",
    variable: "CLAUDE_CONFIG_DIR",
    command: "claude auth login",
  },
  {
    name: "Codex",
    program: "codex",
    variable: "CODEX_HOME",
    command: "codex login",
  },
] as const;

async function addSignedOutHome(
  section: Locator,
  home: string,
  label: string,
  name: string,
) {
  await addMenu(section).click();
  await section
    .getByRole("button", { name: "Добавить папку", exact: true })
    .click();
  const form = section.locator("form");
  await form.getByLabel(`Абсолютный путь к папке ${name}`).fill(home);
  await form.getByLabel("Название", { exact: true }).fill(label);
  await form.getByRole("button", { name: "Добавить", exact: true }).click();
  const item = account(section, label);
  await expect(
    item.getByText("Вход не выполнен", { exact: true }),
  ).toBeVisible();
  return item;
}

for (const { name, program, variable, command } of signInClients) {
  const home = `${fixture.home}/${program}-signed-out`;
  const label = `${name} рабочий`;

  test(`${name} opens and refocuses sign-in, then shows the result on exit`, async ({
    page,
    request,
    browserName,
  }, info) => {
    // Headless WebKit's screenshot has a blank WebGL canvas (ADE-57).
    if (browserName === "webkit") {
      await page.addInitScript(() => (window.ADE_RENDERER = "dom"));
    }
    const screen = await openAccounts(page, request);
    await readTerminals(page);
    const item = await addSignedOutHome(
      client(screen, name),
      home,
      label,
      name,
    );
    await openDetails(item);
    await expect
      .soft(
        item.getByText("Вход выполняется на компьютере, где работает adehq.", {
          exact: true,
        }),
      )
      .toBeVisible();
    const steps = item.getByText("Как войти", { exact: true });
    await steps.click();
    await expect
      .soft(item.locator(".accounts-command"))
      .toContainText(`${variable}=${home} ${command}`);
    await steps.click();

    const signIn = item.getByRole("button", { name: "Войти", exact: true });
    await accountMenu(item).click();
    await signIn.click();
    const terminalName = `Терминал входа: ${label}`;
    const tab = item.getByRole("region", { name: terminalName });
    await expect(tab).toBeVisible();
    const output = tab.locator(".xterm-accessibility-tree");
    await expect.soft(output).toContainText("Complete sign-in in the browser");
    await expect.soft(output).toContainText(`${variable}=${home}`);
    await shots(page, tab, info, `${program}-sign-in-terminal`);

    // A second press goes through the core's sign_in_running conflict reply.
    await accountMenu(item).click();
    await signIn.focus();
    await signIn.click();
    await expect
      .soft(tab.getByRole("heading", { name: terminalName }))
      .toBeFocused();
    await expect.soft(item.getByRole("alert")).toHaveCount(0);

    // Finish outside adehq, as the owner would in a vendor browser flow.
    const callback = await request.post("/_phone-e2e/accounts/change", {
      data: { home, change: "complete-sign-in" },
    });
    expect(callback.ok()).toBe(true);
    await expect(tab).toHaveCount(0);
    const result = item.getByText("Вход выполнен, можно запускать агентов.", {
      exact: true,
    });
    await expect(result).toBeVisible();
    await expect(result).toHaveAttribute("role", "status");
    await expect(item).toBeFocused();
    await expect(
      item.getByText("Вход выполнен", { exact: true }),
    ).toBeVisible();
    await shots(page, item, info, `${program}-sign-in-result`);
  });

  test(`${name} checks sign-in after a change outside adehq`, async ({
    page,
    request,
  }) => {
    const screen = await openAccounts(page, request);
    const item = await addSignedOutHome(
      client(screen, name),
      home,
      label,
      name,
    );
    await setClient(request, program, false);
    await expect(
      item.getByText("Вход не выполнен", { exact: true }),
    ).toBeVisible();
    const check = item.getByRole("button", {
      name: "Проверить вход",
      exact: true,
    });
    const missing = item.getByText(`${name} не найден на этом компьютере.`, {
      exact: true,
    });
    await accountMenu(item).click();
    await check.click();
    await expect(missing).toBeVisible();
    await expect(
      item.getByText("Вход не выполнен", { exact: true }),
    ).toBeVisible();

    await setClient(request, program, true);
    const callback = await request.post("/_phone-e2e/accounts/change", {
      data: { home, change: "complete-sign-in" },
    });
    expect(callback.ok()).toBe(true);
    await accountMenu(item).click();
    await check.click();
    await expect(
      item.getByText("Вход выполнен", { exact: true }),
    ).toBeVisible();
    await expect(missing).toHaveCount(0);
  });
}

test("offers the sign-ins found in other folders before a new empty folder", async ({
  page,
  request,
}, info) => {
  const screen = await openAccounts(page, request);
  const claude = client(screen, "Claude Code");
  const work = claude.getByRole("button", {
    name: `Добавить папку ${workClaudeHome}`,
    exact: true,
  });
  await openFound(claude);
  await expect(work).toBeVisible({ timeout: 30_000 });
  // The documented default folder and the one only the scan found.
  await expect(
    claude.getByRole("button", { name: "Найдено: 2", exact: true }),
  ).toBeVisible();
  const found = claude
    .locator(".candidate")
    .filter({ hasText: workClaudeHome });
  // ADE-73: where it was found, and that nothing checked it yet, are the
  // add button's description, not lines on the screen.
  await expect(work).toHaveAccessibleDescription(
    /найдена поиском по вашим папкам/,
  );
  // Nothing asks a client before the owner taps «Проверить вход» on that row.
  await expect(work).toHaveAccessibleDescription(/Вход в ней не проверен/);
  // ADE-73: the two warnings once on the screen, behind its ⓘ.
  const about = screen.getByRole("button", {
    name: "О найденных и новых папках",
  });
  await about.click();
  await expect(
    screen.getByText(
      "Если папкой пользуется и другая программа, в ней останутся настройки и хуки той программы. adehq добавляет свои при каждом запуске.",
      { exact: true },
    ),
  ).toBeVisible();
  // Creating a folder without a sign-in is the last choice, and says so.
  await expect(
    screen.getByText(
      "Новая папка начнётся без входа: в ней придётся входить заново. Сначала добавьте найденную.",
      { exact: true },
    ),
  ).toBeVisible();
  await about.click();
  // Codex writes its state files where it runs, and the row says so first:
  // ADE-73: as the check's description and tooltip.
  const codex = client(screen, "Codex");
  await openFound(codex);
  const codexRow = codex
    .locator(".candidate")
    .filter({ hasText: workCodexHome });
  const codexCheck = codexRow.getByRole("button", {
    name: `Проверить вход в папке ${workCodexHome}`,
    exact: true,
  });
  await expect(codexCheck).toHaveAccessibleDescription(
    "«Проверить вход» запускает Codex в папке: он запишет в неё свои служебные файлы (базы состояния и журналы).",
  );
  await expect(
    codexRow.getByText("work-codex@example.invalid, plus"),
  ).toHaveCount(0);
  // The client's own status command answers after the tap; ADE-73: who is
  // signed in becomes the row's label, the state its chip.
  await found
    .getByRole("button", {
      name: `Проверить вход в папке ${workClaudeHome}`,
      exact: true,
    })
    .click();
  await expect(
    found.getByText("work-claude@example.invalid, max", { exact: true }),
  ).toBeVisible({ timeout: 30_000 });
  await expect(found.getByText("Вход выполнен", { exact: true })).toBeVisible();
  await codexCheck.click();
  await expect(
    codexRow.getByText("work-codex@example.invalid, plus", { exact: true }),
  ).toBeVisible({ timeout: 30_000 });
  await expect(
    codexRow.getByText("Вход выполнен", { exact: true }),
  ).toBeVisible();
  await shots(page, screen, info, "accounts-scan-found");
  // ADE-73: the whole window at the size of the owner's screenshot of it.
  await page.setViewportSize({ width: 1419, height: 1381 });
  await page.screenshot({ path: info.outputPath("accounts-window-1419.png") });
  await page.setViewportSize({ width: 1440, height: 900 });

  await work.click();
  const form = claude.locator("form");
  await expect(form.locator(".path")).toHaveText(workClaudeHome);
  // The check found a sign-in, so the form does not ask to sign in again.
  await expect(
    form.getByText("В этой папке вход уже выполнен: входить заново не нужно."),
  ).toBeVisible();
  await expect(
    form.getByText(/^Входите в этой папке аккаунтом подписки Claude/),
  ).toHaveCount(0);
  await form.getByLabel("Название", { exact: true }).fill("Claude рабочий");
  await shots(page, claude, info, "accounts-scan-add");
  await form.getByRole("button", { name: "Добавить", exact: true }).click();
  const added = account(claude, "Claude рабочий");
  // Registered in place: the folder stays where it is.
  await openDetails(added);
  await expect(added.getByText("своя папка", { exact: true })).toBeVisible();
  await expect(added.locator(".path")).toHaveText(workClaudeHome);
  await expect(added.getByText("Вход выполнен", { exact: true })).toBeVisible({
    timeout: 30_000,
  });
  await expect(work).toHaveCount(0);
});

test("links a start with no account to the accounts, where the found folders are", async ({
  page,
  request,
}, info) => {
  expect((await request.post("/_phone-e2e/accounts/reset")).ok()).toBe(true);
  const offer = await request.post("/_phone-e2e/offer");
  const { link } = (await offer.json()) as { link: string };
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(link);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await expect(
    page.getByText(fixture.projectName, { exact: true }).first(),
  ).toBeVisible({ timeout: 20_000 });
  const terminals = await openProjectTerminals(page);
  await expect(
    terminals.getByText(
      "Для Claude Code нет аккаунта. Программа возьмёт папку из вашего окружения.",
    ),
  ).toBeVisible({ timeout: 30_000 });
  // ADE-73: the agent's card on «Обзор» has one line and a link; the found
  // folders are offered only in Настройки › Аккаунты.
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  const overview = page.getByRole("tabpanel", { name: "Обзор" });
  const line = overview
    .locator('[data-block="agent-limits"] .no-account')
    .filter({ hasText: "Нет аккаунта для Claude Code." });
  await expect(line).toBeVisible({ timeout: 30_000 });
  await expect(overview.locator(".candidate")).toHaveCount(0);
  await expect(terminals.locator(".candidate")).toHaveCount(0);
  await shots(page, overview, info, "start-offer");

  // Adding the found folder there gives the start its account.
  await line
    .getByRole("link", { name: "Настройки аккаунтов", exact: true })
    .click();
  const claude = client(
    page.getByRole("region", { name: "Аккаунты агентов" }),
    "Claude Code",
  );
  await openFound(claude);
  await claude
    .getByRole("button", {
      name: `Добавить папку ${workClaudeHome}`,
      exact: true,
    })
    .click();
  const form = claude.locator("form.accounts-form");
  await form.getByLabel("Название", { exact: true }).fill("Claude рабочий");
  await form.getByRole("button", { name: "Добавить", exact: true }).click();
  await expect(account(claude, "Claude рабочий")).toBeVisible();
  const back = await openProjectTerminals(page);
  await expect(back.getByText(/^Claude Code: «Claude рабочий»/)).toBeVisible({
    timeout: 30_000,
  });
  // ADE-73: the project's tabs as whole windows, beside the owner's
  // screenshot of the Worktree tab (1952 wide) and on a phone.
  for (const [width, height] of [
    [1952, 1381],
    [390, 844],
  ] as const) {
    await page.setViewportSize({ width, height });
    for (const [tab, name] of [
      ["Обзор", "overview"],
      ["Терминалы", "terminals"],
      ["Worktree", "worktree"],
    ] as const) {
      await page.getByRole("tab", { name: tab, exact: true }).click();
      await page.screenshot({
        path: info.outputPath(`tab-${name}-window-${width}.png`),
      });
    }
  }
});

test("links to the accounts where the scan found nothing for a start", async ({
  page,
  request,
}, info) => {
  expect((await request.post("/_phone-e2e/accounts/reset")).ok()).toBe(true);
  // No folder for Claude Code: neither its default nor the scanned one.
  for (const home of [`${fixture.home}/.claude`, workClaudeHome]) {
    const removed = await request.post("/_phone-e2e/accounts/change", {
      data: { home, change: "delete" },
    });
    expect(removed.ok()).toBe(true);
  }
  const offer = await request.post("/_phone-e2e/offer");
  const { link } = (await offer.json()) as { link: string };
  await page.setViewportSize({ width: 1440, height: 900 });
  await page.goto(link);
  await expect(page).toHaveURL(`${fixture.origin}/`);
  await expect(
    page.getByText(fixture.projectName, { exact: true }).first(),
  ).toBeVisible({ timeout: 20_000 });
  const terminals = await openProjectTerminals(page);
  await expect(
    terminals.getByText(
      "Для Claude Code нет аккаунта. Программа возьмёт папку из вашего окружения.",
    ),
  ).toBeVisible({ timeout: 30_000 });
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  const overview = page.getByRole("tabpanel", { name: "Обзор" });
  const line = overview
    .locator('[data-block="agent-limits"] .no-account')
    .filter({ hasText: "Нет аккаунта для Claude Code." });
  const addLink = line.getByRole("link", {
    name: "Настройки аккаунтов",
    exact: true,
  });
  await expect(addLink).toBeVisible({ timeout: 30_000 });
  await expect(overview.locator(".candidate")).toHaveCount(0);
  await shots(page, overview, info, "start-offer-none");

  // In Настройки › Аккаунты: no found list for this client, and the typed
  // path is the fallback in a browser: it takes a folder the scan missed.
  await addLink.click();
  const claude = client(
    page.getByRole("region", { name: "Аккаунты агентов" }),
    "Claude Code",
  );
  await expect(claude.getByRole("heading", { level: 4 })).toBeVisible();
  await expect(claude.getByRole("button", { name: /^Найдено: / })).toHaveCount(
    0,
  );
  await addMenu(claude).click();
  await claude
    .getByRole("button", { name: "Добавить папку", exact: true })
    .click();
  await expect(claude.locator("form.accounts-form")).toBeVisible();
});

test("ADE-914 a typed phone folder can replace a paid default and a new key does not replace the subscription", async ({
  page,
  request,
}) => {
  const screen = await openAccounts(page, request);
  await page.setViewportSize({ width: 390, height: 844 });
  const codex = client(screen, "Codex");
  const form = codex.locator("form.accounts-form");
  const create = async () => {
    await addMenu(codex).click();
    await codex
      .getByRole("button", { name: "Новый аккаунт", exact: true })
      .click();
  };
  const paidLabel =
    "Рабочий аккаунт с оплатой по использованию для общей команды";
  await create();
  await form
    .getByRole("textbox", { name: "Название", exact: true })
    .fill(paidLabel);
  await form
    .getByRole("radio", { name: "Ключ API, оплата по использованию" })
    .check();
  await form.getByRole("button", { name: "Создать", exact: true }).click();
  await expect(defaultBadge(account(codex, paidLabel))).toBeVisible();

  await addMenu(codex).click();
  await codex
    .getByRole("button", { name: "Добавить папку", exact: true })
    .click();
  await form
    .getByRole("textbox", { name: "Абсолютный путь к папке Codex" })
    .fill(codexHome);
  const included = "Подписка команды";
  await form
    .getByRole("textbox", { name: "Название", exact: true })
    .fill(included);
  const makeDefault = form.getByRole("checkbox", {
    name: "Сделать аккаунтом по умолчанию",
  });
  await expect(makeDefault).toBeChecked();
  await expect(makeDefault).toHaveAccessibleDescription(
    `Сейчас по умолчанию «${paidLabel}», этот аккаунт платный.`,
  );
  await form.getByRole("button", { name: "Добавить", exact: true }).click();
  await expect(defaultBadge(account(codex, included))).toBeVisible();
  await expect(defaultBadge(account(codex, paidLabel))).toHaveCount(0);

  await create();
  await expect(makeDefault).not.toBeChecked();
  await form
    .getByRole("radio", { name: "Ключ API, оплата по использованию" })
    .check();
  await expect(makeDefault).not.toBeChecked();
  await expect(form.getByText(/этот аккаунт платный/)).toHaveCount(0);
  await form.getByRole("button", { name: "Создать", exact: true }).click();
  await expect(form).toHaveCount(0);
  await expect(defaultBadge(account(codex, included))).toBeVisible();
});
