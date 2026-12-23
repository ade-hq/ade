// ADE-452: a press on a desktop notice reaches the open window as the address
// of a row. The page here is the window's own, with a bridge in place of
// Tauri; the press itself is the core's part (ade-platform's notices.rs).
import { expect, test, type Page } from "@playwright/test";
import {
  addControlCore,
  controlRequests,
  teamId,
  waitingCore,
} from "./support/control-core";
import {
  approvalsWait,
  everythingWaits,
  newProposal,
  newQuestion,
  oldQuestion,
} from "./support/waiting-core";

const row = (page: Page, id: string) => page.locator(`[data-waiting="${id}"]`);
const opener = (page: Page, id: string) =>
  row(page, id).getByRole("button").first();

/** Opens the window at `url` and keeps the channel it listens on. */
async function open(
  page: Page,
  setup: ReturnType<typeof everythingWaits>,
  url: string,
) {
  await page.setViewportSize({ width: 1440, height: 900 });
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.addInitScript(() => {
    const bridge = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          transformCallback(callback: (message: unknown) => void): number;
          invoke(command: string, args: unknown): Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const callbacks = new Map<number, (message: unknown) => void>();
    const { transformCallback, invoke } = bridge;
    bridge.transformCallback = (callback) => {
      const id = transformCallback(callback);
      callbacks.set(id, callback);
      return id;
    };
    bridge.invoke = (command, args) => {
      if (command === "editor_options") return Promise.resolve([]);
      if (command !== "window_watch_opens") return invoke(command, args);
      const { channel } = args as { channel: { id: number } };
      let index = 0;
      Object.assign(window, {
        ADE_PRESS: (message: string) =>
          callbacks.get(channel.id)?.({ index: index++, message }),
      });
      return Promise.resolve(null);
    };
  });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page.waitForFunction(() => "ADE_PRESS" in window);
}

const press = (page: Page, id: string) =>
  page.evaluate(
    (address) =>
      (window as unknown as { ADE_PRESS(address: string): void }).ADE_PRESS(
        address,
      ),
    `?section=overview&waiting=${id}`,
  );

test("each press opens its own row, and answers nothing", async ({ page }) => {
  await open(page, everythingWaits(), `/?project=${teamId}`);
  await press(page, newQuestion);
  await expect(opener(page, newQuestion)).toBeFocused();
  await expect(opener(page, newQuestion)).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await expect(opener(page, oldQuestion)).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  // The page is on «Обзор» already, and its lists do not change.
  await press(page, newProposal);
  await expect(opener(page, newProposal)).toBeFocused();
  await expect(opener(page, newProposal)).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await expect(row(page, newProposal)).toBeInViewport();
  // The same notice again, after the owner has closed the row and gone on.
  await opener(page, newProposal).click();
  await opener(page, oldQuestion).focus();
  await press(page, newProposal);
  await expect(opener(page, newProposal)).toBeFocused();
  await expect(opener(page, newProposal)).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  const answers = new Set([
    "proposal.verdict",
    "mail.send",
    "dialogue.turn",
    "control.approval.decide",
    "control.overage.set",
  ]);
  const sent = await controlRequests(page);
  expect(sent.filter(({ op }) => answers.has(op))).toEqual([]);
});

test("a press opens the row over an open palette", async ({ page }) => {
  await open(page, everythingWaits(), "/");
  await page.keyboard.press("Control+K");
  await expect(page.locator(".command-palette[open]")).toBeVisible();
  await press(page, newQuestion);
  await expect(page.locator("dialog[open]")).toHaveCount(0);
  await expect(opener(page, newQuestion)).toBeFocused();
});

test("a dialog with typed text stays, and the last row waits for it", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.assign(window, { __ADE_DESKTOP__: { editorSupported: true } }),
  );
  await open(page, everythingWaits(), `/?project=${teamId}`);
  await page.locator(".project-head-ide").click();
  const dialog = page.locator(".editor-dialog");
  await dialog.getByRole("combobox").click();
  await dialog.getByRole("option", { name: "Другой", exact: true }).click();
  const command = dialog.getByRole("textbox", { name: "Команда" });
  await command.fill("code --reuse-window");
  await press(page, newQuestion);
  await press(page, newProposal);
  await expect(command).toHaveValue("code --reuse-window");
  await expect(command).toBeVisible();
  await expect(page.locator(".waiting-page")).toHaveCount(0);
  await dialog.getByRole("button", { name: "Отмена", exact: true }).click();
  await expect(opener(page, newProposal)).toBeFocused();
  await expect(opener(page, newProposal)).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await expect(opener(page, newQuestion)).toHaveAttribute(
    "aria-expanded",
    "false",
  );
});

test("a task being written is there again after a press", async ({ page }) => {
  await open(page, everythingWaits(), `/?project=${teamId}&tab=tasks`);
  const create = page.getByRole("button", { name: "Новая задача" });
  const title = page.getByRole("textbox", { name: "Название" });
  const body = page.getByRole("textbox", { name: "Описание" });
  await create.click();
  await title.fill("Проверить текст квитанции");
  await body.fill("Уточнить дату возврата.");
  await press(page, newQuestion);
  await expect(opener(page, newQuestion)).toBeFocused();
  await page.goBack();
  await create.click();
  await expect(title).toHaveValue("Проверить текст квитанции");
  await expect(body).toHaveValue("Уточнить дату возврата.");
  // A form the owner cancels keeps nothing.
  await page
    .locator(".board-form")
    .getByRole("button", { name: "Отмена", exact: true })
    .click();
  await create.click();
  await expect(title).toHaveValue("");
});

test("an approval past the first five is on the page and open", async ({
  page,
}) => {
  const setup = approvalsWait(10);
  const last = setup.approvals.at(-1)!.id;
  await open(page, setup, "/?section=overview");
  await expect(page.locator(".approval[data-waiting]")).toHaveCount(5);
  await press(page, last);
  await expect(opener(page, last)).toBeFocused();
  await expect(opener(page, last)).toHaveAttribute("aria-expanded", "true");
});

test("the list stays as it is when the row is already answered", async ({
  page,
}) => {
  await open(page, everythingWaits(), "/?section=overview");
  await expect(opener(page, newQuestion)).toBeVisible();
  await waitingCore(page, "answer", newQuestion);
  // Eight of the fixture's nine rows are left.
  const rows = page.locator("[data-waiting]");
  await expect(rows).toHaveCount(8);
  await press(page, newQuestion);
  // A second press is taken after the first, so by then nothing is on its way.
  await press(page, oldQuestion);
  await expect(opener(page, oldQuestion)).toBeFocused();
  await expect(rows).toHaveCount(8);
  await expect(page.locator('.waiting-page [role="alert"]')).toHaveCount(0);
});

test("a row that comes after the owner has gone on takes no focus", async ({
  page,
}) => {
  const setup = everythingWaits();
  setup.waiting.failing = [`mail.list:${teamId}`];
  await open(page, setup, "/?section=overview");
  const questions = page.locator('.waiting-kind[data-kind="questions"]');
  await expect(questions.getByRole("alert")).toBeVisible();
  await press(page, newQuestion);
  await waitingCore(page, "recover");
  await questions
    .getByRole("button", { name: "Повторить", exact: true })
    .click();
  await expect(opener(page, newQuestion)).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await expect(opener(page, newQuestion)).not.toBeFocused();
});
