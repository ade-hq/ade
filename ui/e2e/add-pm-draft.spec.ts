import { expect, test } from "@playwright/test";
import { introductions } from "../src/i18n/introductions/en";
import { addControlCore, ago, teamId } from "./support/control-core";

test.use({ viewport: { width: 390, height: 844 }, locale: "ru-RU" });

test("@webkit Add PM opens its own draft and Add Role restores the role draft", async ({
  page,
}) => {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    clients: [
      {
        client: "open_code2",
        installed: true,
        program: null,
        version: null,
        home_variable: null,
        default_home: "/home/user/.config/opencode",
        multi_account: true,
        checked_at: ago(1),
        local_server: {
          platform: "linux",
          qualified: true,
          versions: "2.4.1 / 2.5.1",
        },
      },
    ],
    localModels: {
      minimum: 6044,
      models: [{ id: "work", context: 32000, tools: null }],
    },
  });
  await page.goto(`/?project=${teamId}&tab=agents`);
  const addRole = page.getByRole("button", {
    name: "Добавить роль",
    exact: true,
  });
  const form = page.getByRole("form", { name: "Добавить роль", exact: true });
  const task = form.getByLabel("Первое задание", { exact: true });
  const roleName = form.getByRole("textbox", {
    name: "Название роли",
    exact: true,
  });
  const overviewTab = page.getByRole("tab", { name: "Обзор", exact: true });
  const addPm = page
    .getByRole("tabpanel", { name: "Обзор", exact: true })
    .getByRole("button", { name: "Добавить ПМ", exact: true });
  const draft = "Проверьте форму оплаты после входа.";
  const address = "http://localhost:11434/v1";
  const local = form.getByRole("switch", { name: "Ваш сервер моделей" });
  const server = form.getByLabel("Адрес сервера", { exact: true });
  const model = form.getByRole("combobox", { name: "Модель", exact: true });
  await addRole.click();
  await roleName.fill("Проверка оплаты");
  await task.fill(draft);
  await local.click();
  await server.fill(address);
  await form
    .getByRole("button", { name: "Проверить сервер", exact: true })
    .click();
  await model.click();
  await page.getByRole("option", { name: "work", exact: true }).click();
  await overviewTab.click();
  await addPm.click();
  await expect(roleName).toHaveValue("PM");
  await expect(task).toHaveValue(introductions.pm);
  await expect(server).toHaveCount(0);
  await form.getByRole("button", { name: "Отмена", exact: true }).click();
  await addRole.click();
  await expect(roleName).toHaveValue("Проверка оплаты");
  await expect(task).toHaveValue(draft);
  await expect(server).toHaveValue(address);
  await expect(model).toHaveText("work");

  await overviewTab.click();
  await addPm.click();
  const pmTask = "Уточните порядок приёмки проекта.";
  await roleName.fill("ПМ проекта");
  await task.fill(pmTask);
  await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
  await page
    .getByRole("tabpanel", { name: "Терминалы", exact: true })
    .getByRole("button", { name: "Добавить роль", exact: true })
    .click();
  await expect(roleName).toHaveValue("Проверка оплаты");
  await expect(task).toHaveValue(draft);
  await expect(server).toHaveValue(address);
  await expect(model).toHaveText("work");

  await page.reload();
  await expect(roleName).toHaveValue("Проверка оплаты");
  await expect(task).toHaveValue(draft);
  await expect(server).toHaveCount(0);

  await overviewTab.click();
  await addPm.click();
  await expect(roleName).toHaveValue("ПМ проекта");
  await expect(task).toHaveValue(pmTask);

  await page.reload();
  await expect(roleName).toHaveValue("ПМ проекта");
  await expect(task).toHaveValue(pmTask);
  await addRole.click();
  await expect(roleName).toHaveValue("Проверка оплаты");
  await expect(task).toHaveValue(draft);
});
