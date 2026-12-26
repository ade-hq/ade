import { expect, test } from "@playwright/test";
import { introductions } from "../src/i18n/introductions/ru";
import { addControlCore, teamId } from "./support/control-core";

test.use({ viewport: { width: 390, height: 844 }, locale: "ru-RU" });

test("@webkit Add PM opens its own draft and Add Role restores the role draft", async ({
  page,
}) => {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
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
  const draft = "Проверьте форму оплаты после входа.";
  await addRole.click();
  await roleName.fill("Проверка оплаты");
  await task.fill(draft);
  await page.getByRole("tab", { name: "Обзор", exact: true }).click();
  const overview = page.getByRole("tabpanel", { name: "Обзор", exact: true });
  await overview
    .getByRole("button", { name: "Добавить ПМ", exact: true })
    .click();
  await expect(roleName).toHaveValue("ПМ");
  await expect(task).toHaveValue(introductions.pm);
  await form.getByRole("button", { name: "Отмена", exact: true }).click();
  await addRole.click();
  await expect(roleName).toHaveValue("Проверка оплаты");
  await expect(task).toHaveValue(draft);
});
