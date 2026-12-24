// A probe, never merged (ADE-654): the refusals' lines as the person sees them.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";

const lines = {
  version:
    "Сессия не продолжена: версия Claude Code слишком старая или не определена. Обновите Claude Code и повторите.",
  hooks:
    "Сессия не продолжена: в настройках Claude Code отключены хуки, а без них adehq не видит, что делает агент. Включите хуки и повторите.",
  provider:
    "Агент не запущен: в этой версии Antigravity ваша настройка modelProvider перевела бы его с подписки на оплату по ключу API. Обновите Antigravity до 1.5.32 или новее либо уберите modelProvider.",
  cloud:
    "Агент не запущен: в этой версии Antigravity вход через Google Cloud (настройка enableAdc) перевёл бы его с подписки на оплату через Google Cloud. Обновите Antigravity до 1.5.32 или новее либо выключите enableAdc.",
  both: "Агент не запущен: в этой версии Antigravity ваши настройки modelProvider и enableAdc (вход через Google Cloud) перевели бы его с подписки на оплату по ключу API или через Google Cloud. Обновите Antigravity до 1.5.32 или новее либо уберите обе настройки.",
};

/** The worker's stopped tab, whose session can go on. */
function worker(): Pick<ControlSetup, "roles" | "terminals"> {
  const source = terminals.find((item) => item.id === workerTerminal)!;
  const tab: Common_Terminal = {
    ...source,
    state: "exited",
    exit: {
      status: { kind: "unix_code", code: 0 },
      reason: "closed",
      forced: false,
      at: ago(1),
    },
    agent: {
      ...source.agent!,
      state: "ended",
      session: {
        ...source.agent!.session,
        verification: "verified",
        resumable: true,
      },
      notes: [],
    },
  };
  return {
    terminals: [tab],
    roles: roles
      .filter((item) => item.project_id === teamId)
      .map((item) =>
        item.id === workerRole
          ? {
              ...item,
              state: "ended",
              control: { ...item.control!, launch: null },
            }
          : item,
      ),
  };
}

async function open(page: Page, path: string, setup: Partial<ControlSetup>) {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...worker(),
    ...setup,
  });
  await page.goto(path);
}

for (const width of [390, 1440]) {
  const frame = async (page: Page, info: TestInfo, name: string) => {
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await shot(page, {
      path: info.outputPath(`ade-654-${name}-ru-${String(width)}.png`),
      animations: "disabled",
    });
  };
  test.describe(String(width), () => {
    test.use({
      locale: "ru-RU",
      viewport: { width, height: width === 390 ? 844 : 950 },
    });

    for (const [name, reason, message] of [
      [
        "version",
        "client_too_old",
        "The session was not resumed: the Claude Code version is too old or unknown. Update Claude Code and try again.",
      ],
      [
        "hooks",
        "hooks_disabled",
        "The session was not resumed: hooks are switched off in the Claude Code settings, and without them adehq cannot see what the agent does. Switch them on and try again.",
      ],
    ] as const)
      test(`resume, ${name}`, async ({ page }, info) => {
        await open(
          page,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          {
            launches: [
              {
                code: "not_resumable",
                message,
                details: { reason, client: "claude_code" },
              },
            ],
          },
        );
        await page
          .locator(".project-terminals")
          .getByRole("button", { name: "Запустить", exact: true })
          .click();
        // The one a person can meet: the closed «Агенты» draws the same error, hidden.
        const refusal = page
          .getByRole("alert")
          .filter({ hasText: lines[name] });
        await expect(refusal).toHaveCount(1);
        await expect(refusal).toBeVisible();
        const stands = await page.evaluate(
          (text) => ({
            window: [innerWidth, innerHeight, scrollY],
            copies: [...document.querySelectorAll(".core-error > p")]
              .filter((item) => item.textContent === text)
              .map((item) => {
                const { top, bottom } = item.getBoundingClientRect();
                const panel = item.closest("[role=tabpanel]");
                return {
                  panel: panel?.className,
                  hidden: panel?.hasAttribute("hidden"),
                  top,
                  bottom,
                };
              }),
            button: document
              .querySelector(".stopped-role button")
              ?.getBoundingClientRect().top,
          }),
          lines[name],
        );
        console.log(
          `STANDS ${String(width)} ${name} ${JSON.stringify(stands)}`,
        );
        await expect(refusal.locator(".core-error-detail")).toHaveText(
          `Код ответа: not_resumable · ${reason}`,
        );
        await frame(page, info, `${name}-as-pressed`);
        await refusal.scrollIntoViewIfNeeded();
        await frame(page, info, name);
      });

    for (const [name, routes] of [
      ["provider", ["model_provider"]],
      ["cloud", ["google_cloud"]],
      ["both", ["model_provider", "google_cloud"]],
    ] as const)
      test(`start of Antigravity, ${name}`, async ({ page }, info) => {
        await open(page, `/?project=${teamId}&tab=agents`, {
          launches: [
            {
              code: "unsupported",
              message:
                "Antigravity subscription launch refused: the owner's settings set a model provider, and this agy version cannot override it; update agy to 1.5.32 or later, or remove the setting",
              details: {
                what: "billing_route",
                reason: "billing_route",
                client: "antigravity",
                routes,
                min_version: "1.5.32",
              },
            },
          ],
        });
        const panel = page.getByRole("tabpanel", { name: "Агенты" });
        await panel
          .getByRole("button", { name: "Добавить роль", exact: true })
          .click();
        const form = panel.getByRole("form", { name: "Добавить роль" });
        await form
          .getByRole("textbox", { name: "Название роли" })
          .fill("Ревьюер");
        const field = form.getByRole("combobox", {
          name: "Клиент",
          exact: true,
        });
        await field.click();
        await form.getByRole("option", { name: /^Antigravity/ }).click();
        await expect(field).toHaveText("Antigravity");
        await form
          .getByRole("button", { name: "Запустить", exact: true })
          .click();
        const line = page.getByText(lines[name], { exact: true }).first();
        await expect(line).toBeVisible();
        await line.scrollIntoViewIfNeeded();
        await expect(page.locator(".core-error-detail:visible")).toHaveText(
          "Код ответа: unsupported · billing_route",
        );
        await frame(page, info, name);
      });
  });
}
