// ADE-751: «Аккаунты» looks for the clients on every opening and after every
// change. The search shows on its button and moves nothing, so a press on an
// account that is under way when it begins or ends is not lost. The core is a
// bridge in the page.
import { expect, test, type Locator, type Page } from "@playwright/test";
import { addControlCore, mainAccount } from "./support/control-core";
import { shot } from "./support/core-build";
import {
  addLateAnswers,
  answerIsLate,
  holdAnswers,
  pressThroughAnswer,
  refuseFromLoad,
  releaseAnswers,
} from "./support/late-answer";
import type { Common_AccountClientInfo } from "../src/ipc/wire.generated";

const sentence = "Ищем клиентов и их папки…";
const looking = "Ищем…";

const clients = (
  ["claude_code", "codex", "qwen_code", "antigravity"] as const
).map((client): Common_AccountClientInfo => ({
  client,
  installed: true,
  program: `/home/user/.local/bin/${client}`,
  version: "1.0.0",
  home_variable: null,
  default_home: `~/.${client}`,
  multi_account: client !== "antigravity",
  checked_at: new Date().toISOString(),
}));

async function open(
  page: Page,
  width: number,
  options: { accounts?: []; held?: string; refused?: string[] } = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addLateAnswers(page, options.held);
  if (options.refused) await refuseFromLoad(page, options.refused);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    clients,
    ...(options.accounts ? { accounts: options.accounts } : {}),
  });
  await page.goto("/?section=settings&settings=accounts");
  const screen = page.getByRole("region", { name: "Аккаунты агентов" });
  await expect(screen).toBeVisible();
  return {
    screen,
    button: screen.getByRole("button", { name: "Найти снова", exact: true }),
    said: screen.getByRole("status").filter({ hasText: sentence }),
    toggle: screen.locator(
      `.account[data-account-id="${mainAccount}"] .account-toggle`,
    ),
  };
}

const place = async (element: Locator) => {
  const box = await element.boundingBox();
  if (!box) throw new Error("Not on the page");
  return box;
};

for (const width of [390, 1440])
  test(`a search leaves the accounts where they are at ${String(width)}px`, async ({
    page,
  }, info) => {
    const { screen, button, said, toggle } = await open(page, width);
    await expect(
      screen.getByText("Установлен, версия 1.0.0", { exact: true }),
    ).toHaveCount(clients.length);
    await expect(button).toBeEnabled();
    await expect(said).toHaveCount(0);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const row = await place(toggle);
    const look = await place(button);
    await shot(page, {
      path: info.outputPath(`accounts-idle-${String(width)}.png`),
    });

    await holdAnswers(page, "account.detect");
    await button.click();
    await answerIsLate(page);
    await expect(button).toBeDisabled();
    // The place comes first: this is what a press depends on.
    expect(await place(toggle)).toEqual(row);
    await expect(button.locator(".status-glyph")).toBeVisible();
    await expect(said).toHaveCount(1);
    // What is known of a client stays in sight.
    await expect(
      screen.getByText("Установлен, версия 1.0.0", { exact: true }),
    ).toHaveCount(clients.length);
    // A press draws the button smaller for a moment.
    await expect.poll(() => place(button)).toEqual(look);
    await shot(page, {
      path: info.outputPath(`accounts-searching-${String(width)}.png`),
    });

    await releaseAnswers(page);
    await expect(button).toBeEnabled();
    await expect(button.locator(".status-glyph")).toBeHidden();
    await expect(said).toHaveCount(0);
    expect(await place(toggle)).toEqual(row);
    await expect.poll(() => place(button)).toEqual(look);
  });

for (const width of [390, 1440])
  test(`the first result leaves the accounts where they are at ${String(width)}px`, async ({
    page,
  }) => {
    const { screen, button } = await open(page, width, {
      held: "account.detect",
    });
    await answerIsLate(page);
    await expect(button).toBeDisabled();
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const rows = await screen.locator(".account-toggle").all();
    // Accounts of two clients: each client above adds its own line.
    await expect(screen.locator(".accounts-list")).toHaveCount(2);
    const before = await Promise.all(rows.map(place));
    await releaseAnswers(page);
    await expect(
      screen.getByText("Установлен, версия 1.0.0", { exact: true }),
    ).toHaveCount(clients.length);
    expect(await Promise.all(rows.map(place))).toEqual(before);
  });

test("a press on an account holds while a search ends at 390px", async ({
  page,
}) => {
  const { button, toggle } = await open(page, 390);
  await expect(button).toBeEnabled();
  await holdAnswers(page, "account.detect");
  await button.click();
  await answerIsLate(page);
  const moved = await pressThroughAnswer(page, toggle, () =>
    expect(button).toBeEnabled(),
  );
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  expect(moved).toBeLessThan(1);
});

for (const width of [390, 1440])
  test(`the first search stands beside clients without accounts at ${String(width)}px`, async ({
    page,
  }, info) => {
    const { screen, button, said } = await open(page, width, {
      accounts: [],
      held: "account.detect",
    });
    await answerIsLate(page);
    // The clients are on the page before anything is found.
    await expect(
      screen.getByText("Аккаунтов пока нет.", { exact: true }),
    ).toHaveCount(clients.length);
    await expect(button).toBeDisabled();
    await expect(said).toHaveCount(1);
    await expect(screen.getByText(looking, { exact: true })).toHaveCount(
      clients.length,
    );
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await shot(page, {
      path: info.outputPath(`accounts-first-search-${String(width)}.png`),
    });
    await releaseAnswers(page);
    await expect(button).toBeEnabled();
    await expect(said).toHaveCount(0);
    await expect(screen.getByText(looking, { exact: true })).toHaveCount(0);
  });

test("a search that fails leaves no client waiting at 390px", async ({
  page,
}) => {
  const { screen, button } = await open(page, 390, {
    refused: ["account.detect"],
  });
  await expect(
    screen.getByText("Не удалось проверить клиентов и их папки.", {
      exact: true,
    }),
  ).toBeVisible();
  await expect(button).toBeEnabled();
  await expect(screen.getByText(looking, { exact: true })).toHaveCount(0);
});
