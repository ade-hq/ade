import { shot } from "./support/core-build";
import { expect, test, type Page } from "@playwright/test";
import {
  addControlCore,
  ago,
  singleId,
  type ControlSetup,
} from "./support/control-core";

const address = "http://nas:11434/v1";
const listed = {
  minimum: 6044,
  models: [
    { id: "tiny", context: 6043, tools: true },
    { id: "chat", context: 64000, tools: false },
    { id: "work", context: 24000, tools: null },
    { id: "unknown", context: null, tools: true },
  ],
};

async function form(
  page: Page,
  answer: ControlSetup["localModels"],
  platform: "linux" | "macos" | "windows" = "linux",
  english = false,
) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    terminals: [],
    roles: [],
    localModels: answer,
    launches: ["started"],
    clients: [
      {
        client: "open_code2",
        installed: platform === "linux",
        program: null,
        version: null,
        home_variable: null,
        default_home: "/home/user/.config/opencode",
        multi_account: true,
        checked_at: ago(1),
        local_server: {
          platform,
          qualified: platform === "linux",
          versions: "2.4.1 / 2.5.1",
        },
      },
    ],
  });
  await page.goto(`/?project=${singleId}`);
  await page
    .getByRole("button", {
      name: english ? "Start the agent" : "Запустить агента",
      exact: true,
    })
    .click();
  const fields = page.locator(".single-agent-start:visible");
  await fields
    .getByRole("switch", {
      name: english ? "Your model server" : "Ваш сервер моделей",
    })
    .click();
  const start = fields.locator('button[type="submit"]');
  return {
    fields,
    start,
    check: fields.getByRole("button", {
      name: english ? "Check server" : "Проверить сервер",
    }),
  };
}

// PM review frames. The same form at the actual project breakpoints and in each language.
for (const [width, english] of [
  [390, false],
  [1024, false],
  [1200, false],
  [1440, false],
  [1440, true],
] as const) {
  test.describe(`@webkit local server frames ${width} ${english ? "en" : "ru"}`, () => {
    test.use({
      viewport: { width, height: width === 390 ? 844 : 960 },
      locale: english ? "en-US" : "ru-RU",
      hasTouch: width === 390,
      isMobile: width === 390,
    });
    for (const state of [
      "checked",
      "short",
      "list",
      "manual",
      "unknown",
      "platform",
      "silent",
    ] as const) {
      test(state, async ({ page }, info) => {
        const answer =
          state === "checked" || state === "short" || state === "list"
            ? { ...listed, address, models: listed.models.slice(0, 3) }
            : state === "manual"
              ? { models: null, minimum: listed.minimum }
              : state === "silent"
                ? "silent"
                : listed;
        const { fields, check, start } = await form(
          page,
          answer,
          state === "platform" ? "macos" : "linux",
          english,
        );
        if (state !== "platform") {
          await fields
            .getByLabel(english ? "Server address" : "Адрес сервера")
            .fill(
              state === "checked" || state === "short" || state === "list"
                ? "http://nas:11434"
                : address,
            );
          await check.click();
          if (state === "checked" || state === "short" || state === "list") {
            await expect(
              fields.getByLabel(english ? "Server address" : "Адрес сервера"),
            ).toHaveValue(address);
            await expect(
              fields.getByText(
                english
                  ? "The server answered. Models: 3."
                  : "Сервер ответил. Моделей: 3.",
              ),
            ).toBeVisible();
          }
          if (state === "silent")
            await expect(fields.getByRole("alert")).toBeVisible();
          else if (state === "checked")
            await expect(
              fields.getByRole("combobox", {
                name: english ? "Model" : "Модель",
                exact: true,
              }),
            ).toBeVisible();
          else if (state === "manual")
            await fields
              .getByRole("textbox", { name: english ? "Model" : "Модель" })
              .fill("own/model");
          else {
            await fields
              .getByRole("combobox", {
                name: english ? "Model" : "Модель",
                exact: true,
              })
              .click();
            await page
              .getByRole("option", {
                name:
                  state === "list"
                    ? "work"
                    : state === "short"
                      ? "tiny"
                      : "unknown",
                exact: true,
              })
              .click();
          }
        }
        if (state === "short" || state === "list") {
          await expect(
            fields.locator(
              state === "short" ? "p.core-error" : "p.local-warning",
            ),
          ).toBeVisible();
        }
        if (width === 390) {
          const server =
            state === "platform"
              ? fields.getByRole("switch", {
                  name: english ? "Your model server" : "Ваш сервер моделей",
                })
              : fields.locator(".local-server-fields");
          await server.evaluate((el) => el.scrollIntoView({ block: "center" }));
          await page.evaluate(() => document.fonts.ready);
          await shot(page, {
            path: info.outputPath(
              `local-${state}-fields-${width}-${english ? "en" : "ru"}.png`,
            ),
            animations: "disabled",
          });
        }
        await start.evaluate((el) => el.scrollIntoView({ block: "nearest" }));
        await page.evaluate(() => document.fonts.ready);
        await shot(page, {
          path: info.outputPath(
            `local-${state}-${width}-${english ? "en" : "ru"}.png`,
          ),
          animations: "disabled",
        });
      });
    }
  });
}
