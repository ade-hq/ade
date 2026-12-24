// ADE-663, a trial: the same checks with a page of their own for each width,
// and with one page that is resized.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Args, Result } from "../src/ipc/wire";
import { shot } from "./support/core-build";
import {
  addControlCore,
  agentRole,
  agentTerminal,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import { addLateAnswers, answerWith } from "./support/late-answer";
import { atEachWidth } from "./support/widths";

const OP = "agent.client_prompts";

type Asked = Args<typeof OP>;

type Prompts = Result<typeof OP>["prompts"];

const words = {
  ru: { locale: "ru-RU", all: ru },
  en: { locale: "en-US", all: en },
} as const;

const said = ["does_not_ask", "reviews", "unknown"] as const;

/** Keeps the arguments of every question; the late answers keep only its name. */
async function keepQuestions(page: Page) {
  await page.evaluate((op) => {
    type Bridge = {
      invoke: (command: string, args: unknown) => Promise<unknown>;
    };
    const host = window as unknown as {
      __TAURI_INTERNALS__: Bridge;
      ADE_QUESTIONS: unknown[];
    };
    host.ADE_QUESTIONS = [];
    const bridge = host.__TAURI_INTERNALS__;
    const invoke = bridge.invoke.bind(bridge);
    bridge.invoke = (command, args) => {
      if (command === "core_send") {
        const frame = JSON.parse(
          new TextDecoder().decode((args as Uint8Array).subarray(1)),
        ) as { op?: string; args?: unknown };
        if (frame.op === op) host.ADE_QUESTIONS.push(frame.args);
      }
      return invoke(command, args);
    };
  }, OP);
}

const lastQuestion = (page: Page) =>
  page.evaluate(
    () =>
      (window as unknown as { ADE_QUESTIONS: Asked[] }).ADE_QUESTIONS.at(-1) ??
      null,
  );

/** The settings changed elsewhere, and the person comes back to the window. */
async function answerNow(page: Page, prompts: Prompts) {
  await answerWith(page, OP, { prompts });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
}

async function open(page: Page, path: string, setup: Partial<ControlSetup>) {
  await addLateAnswers(page);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto(path);
  await keepQuestions(page);
}

/** The single project's agent was never started, so its form is offered. */
const noAgent = {
  terminals: terminals.filter(({ id }) => id !== agentTerminal),
  roles: roles.filter(({ id }) => id !== agentRole),
  launches: ["started" as const],
};

test.describe("apart", () => {
  for (const language of ["ru", "en"] as const) {
    const { locale, all } = words[language];
    const text = all.rolePermission;
    const lines = {
      does_not_ask: text.clientDoesNotAsk,
      reviews: text.clientReviews,
      unknown: text.clientUnknown,
    };

    const openTeamForm = async (page: Page) => {
      await open(page, `/?project=${teamId}&tab=agents`, {
        launches: ["started"],
      });
      const add = all.team.roleForm.title;
      await page.getByRole("button", { name: add, exact: true }).click();
      return page.getByRole("form", { name: add });
    };
    const openSingleForm = async (page: Page) => {
      await open(page, `/?project=${singleId}`, noAgent);
      await page
        .getByRole("button", { name: all.terminal.single.open, exact: true })
        .click();
      return page.locator(".single-agent-start:visible");
    };
    const openMenu = async (page: Page) => {
      const more = all.terminal.role.more;
      const header = page.locator(".project-terminals .role-tab-header");
      await header.getByRole("button", { name: more, exact: true }).click();
      const menu = header.getByRole("group", { name: more, exact: true });
      return {
        header,
        menu,
        row: menu.getByRole("button", { name: text.label, exact: true }),
      };
    };
    const choiceIn = (form: Locator) =>
      form
        .locator(".role-permission-field")
        .getByRole("combobox", { name: text.label, exact: true });

    for (const width of [390, 1024, 1200, 1440]) {
      test.describe(`what the client will ask, ${language} at ${String(width)}px`, () => {
        test.use({
          locale,
          viewport: { width, height: width === 390 ? 844 : 950 },
        });

        const frame = async (page: Page, info: TestInfo, name: string) => {
          await page.evaluate(() => document.fonts.ready);
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth),
          ).toBeLessThanOrEqual(width);
          await shot(page, {
            path: info.outputPath(
              `ade-550-${name}-${language}-${String(width)}.png`,
            ),
            animations: "disabled",
          });
        };

        for (const [name, openForm] of [
          ["form", openTeamForm],
          ["single", openSingleForm],
        ] as const)
          test(`the ${name} says it under the permission`, async ({
            page,
          }, info) => {
            const form = await openForm(page);
            const choice = choiceIn(form);
            await expect(choice).toHaveText(text.asClient);
            for (const prompts of said) {
              await answerNow(page, prompts);
              await expect(choice).toHaveAccessibleDescription(lines[prompts]);
              const line = form.getByText(lines[prompts], { exact: true });
              await line.scrollIntoViewIfNeeded();
              await expect(line).toBeInViewport({ ratio: 1 });
              await expect(choice).toBeInViewport({ ratio: 1 });
              await frame(page, info, `${name}-${prompts}`);
            }
            await answerNow(page, "asks");
            await expect(choice).toHaveAccessibleDescription("");
          });

        test("the role's menu says it beside the saved value", async ({
          page,
        }, info) => {
          await open(
            page,
            `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
            {},
          );
          const { header, row } = await openMenu(page);
          await expect(row).toHaveAccessibleDescription(text.asClient);
          for (const prompts of said) {
            await answerNow(page, prompts);
            await expect(row).toHaveAccessibleDescription(
              `${text.asClient}. ${lines[prompts]}`,
            );
            await row.scrollIntoViewIfNeeded();
            await frame(page, info, `menu-${prompts}`);
          }
          expect(await lastQuestion(page)).toEqual({
            client: "claude_code",
            project_id: teamId,
            role_id: workerRole,
          });
          await row.click();
          const choice = choiceIn(header);
          await expect(choice).toHaveAccessibleDescription(lines.unknown);
          await answerNow(page, "does_not_ask");
          await expect(choice).toHaveAccessibleDescription(lines.does_not_ask);
          await frame(page, info, "menu-field");
        });
      });
    }
  }
});

const allWidths = [390, 1024, 1200, 1440] as const;

/** The widths of one page, in the order in which it takes them. */
const orders = {
  "one page": [[390, 1024, 1200, 1440]],
  "two pages": [[390], [1440, 1200, 1024]],
} as const;

for (const [form, pages] of Object.entries(orders))
  for (const each of pages)
    test.describe(`${form}, from ${String(each[0])}`, () => {
      for (const language of ["ru", "en"] as const) {
        const { locale, all } = words[language];
        const text = all.rolePermission;
        const lines = {
          does_not_ask: text.clientDoesNotAsk,
          reviews: text.clientReviews,
          unknown: text.clientUnknown,
        };

        const openTeamForm = async (page: Page) => {
          await open(page, `/?project=${teamId}&tab=agents`, {
            launches: ["started"],
          });
          const add = all.team.roleForm.title;
          await page.getByRole("button", { name: add, exact: true }).click();
          return page.getByRole("form", { name: add });
        };
        const openSingleForm = async (page: Page) => {
          await open(page, `/?project=${singleId}`, noAgent);
          await page
            .getByRole("button", {
              name: all.terminal.single.open,
              exact: true,
            })
            .click();
          return page.locator(".single-agent-start:visible");
        };
        const openMenu = async (page: Page) => {
          const more = all.terminal.role.more;
          const header = page.locator(".project-terminals .role-tab-header");
          await header.getByRole("button", { name: more, exact: true }).click();
          const menu = header.getByRole("group", { name: more, exact: true });
          return {
            header,
            menu,
            row: menu.getByRole("button", { name: text.label, exact: true }),
          };
        };
        const choiceIn = (form: Locator) =>
          form
            .locator(".role-permission-field")
            .getByRole("combobox", { name: text.label, exact: true });

        test.describe(language, () => {
          test.use({
            locale,
            viewport: { width: each[0], height: each[0] === 390 ? 844 : 900 },
          });
          const frame = async (
            page: Page,
            info: TestInfo,
            name: string,
            width: number,
          ) => {
            await page.evaluate(() => document.fonts.ready);
            expect(
              await page.evaluate(() => document.documentElement.scrollWidth),
            ).toBeLessThanOrEqual(width);
            await shot(page, {
              path: info.outputPath(
                `ade-550-${name}-${language}-${String(width)}.png`,
              ),
              animations: "disabled",
            });
          };
          for (const [name, openForm] of [
            ["form", openTeamForm],
            ["single", openSingleForm],
          ] as const)
            test(`the ${name} says it under the permission`, async ({
              page,
            }, info) => {
              const form = await openForm(page);
              const choice = choiceIn(form);
              await expect(choice).toHaveText(text.asClient);
              for (const prompts of said) {
                await answerNow(page, prompts);
                await expect(choice).toHaveAccessibleDescription(
                  lines[prompts],
                );
                const line = form.getByText(lines[prompts], { exact: true });
                await atEachWidth(page, each, async (width) => {
                  await line.scrollIntoViewIfNeeded();
                  await expect(line).toBeInViewport({ ratio: 1 });
                  await expect(choice).toBeInViewport({ ratio: 1 });
                  await frame(page, info, `${name}-${prompts}`, width);
                });
              }
              await answerNow(page, "asks");
              await expect(choice).toHaveAccessibleDescription("");
            });

          test("the role's menu says it beside the saved value", async ({
            page,
          }, info) => {
            await open(
              page,
              `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
              {},
            );
            const { header, row } = await openMenu(page);
            await expect(row).toHaveAccessibleDescription(text.asClient);
            for (const prompts of said) {
              await answerNow(page, prompts);
              await expect(row).toHaveAccessibleDescription(
                `${text.asClient}. ${lines[prompts]}`,
              );
              await atEachWidth(page, each, async (width) => {
                await row.scrollIntoViewIfNeeded();
                await frame(page, info, `menu-${prompts}`, width);
              });
            }
            expect(await lastQuestion(page)).toEqual({
              client: "claude_code",
              project_id: teamId,
              role_id: workerRole,
            });
            await row.click();
            const choice = choiceIn(header);
            await expect(choice).toHaveAccessibleDescription(lines.unknown);
            await answerNow(page, "does_not_ask");
            await expect(choice).toHaveAccessibleDescription(
              lines.does_not_ask,
            );
            await atEachWidth(page, each, (width) =>
              frame(page, info, "menu-field", width),
            );
          });
        });
      }
    });

test.describe("a fault at 390 and 1440 px", () => {
  test.use({ locale: "ru-RU", viewport: { width: 390, height: 844 } });
  const text = ru.rolePermission;
  const wrong =
    "@media (width: 390px), (width: 1440px) { .role-permission-warning { block-size: 0 !important; min-block-size: 0 !important; padding: 0 !important; overflow: hidden !important; } }";
  const openForm = async (page: Page) => {
    await open(page, `/?project=${singleId}`, noAgent);
    await page
      .getByRole("button", { name: ru.terminal.single.open, exact: true })
      .click();
    const form = page.locator(".single-agent-start:visible");
    await answerNow(page, "does_not_ask");
    const line = form.getByText(text.clientDoesNotAsk, { exact: true });
    await expect(line).toBeAttached();
    await page.addStyleTag({ content: wrong });
    return line;
  };
  for (const width of allWidths)
    test(`apart, ${String(width)}`, async ({ page }) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
      const line = await openForm(page);
      await line.scrollIntoViewIfNeeded();
      await expect(line).toBeInViewport({ ratio: 1 });
    });
  for (const [form, pages] of Object.entries(orders))
    for (const each of pages)
      test(`${form}, from ${String(each[0])}`, async ({ page }) => {
        await page.setViewportSize({
          width: each[0],
          height: each[0] === 390 ? 844 : 900,
        });
        const line = await openForm(page);
        await atEachWidth(page, each, async () => {
          await line.scrollIntoViewIfNeeded();
          await expect(line).toBeInViewport({ ratio: 1 });
        });
      });
});
