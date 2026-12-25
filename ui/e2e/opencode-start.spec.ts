// ADE-572: where a person picks the client of an agent, OpenCode 2 stands by what this computer
// has: with an account it can be chosen, installed without one it is named with what is missing,
// and on a system where adehq does not start it, it is not in the list.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Common_Account,
  Common_AccountClientInfo,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  accounts,
  addAccount,
  addControlCore,
  ago,
  controlRequests,
  detectClients,
  mainAccount,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";

/** The same words as in `ui/src/i18n`, so that a change there is seen here. */
const labels = {
  ru: {
    locale: "ru-RU",
    reason: "Сначала добавьте аккаунт OpenCode: «Настройки» → «Аккаунты».",
    client: "Клиент",
    wizardClient: "CLI агента",
    team: /^Команда/,
    account: "Аккаунт",
    agents: "Агенты",
    add: "Добавить роль",
    name: "Название роли",
    modelId: "Идентификатор модели",
    role: "Ревьюер",
    start: "Запустить",
    openStart: "Запустить агента",
    more: "Ещё действия",
    replace: "Заменить агента…",
    replaceForm: "Заменить агента",
    now: "сейчас",
    noIntroduction:
      "OpenCode эту вводную пока не получает. Важное напишите агенту первым сообщением.",
    introduction:
      "Агент прочитает этот текст вместе с вашим первым сообщением. До него агент ничего не делает и не тратит лимит. Текст можно изменить или очистить.",
    notChosen:
      "План сам не выбирает OpenCode 2: adehq не знает его расхода и остатка",
  },
  en: {
    locale: "en-US",
    reason: "Add an OpenCode account first: Settings → Accounts.",
    client: "Client",
    wizardClient: "Agent CLI",
    team: /^Team/,
    account: "Account",
    agents: "Agents",
    add: "Add role",
    name: "Role name",
    modelId: "Model ID",
    role: "Reviewer",
    start: "Start",
    openStart: "Start the agent",
    more: "More actions",
    replace: "Replace agent…",
    replaceForm: "Replace agent",
    noIntroduction:
      "OpenCode does not get this introduction yet. Put anything important in your first message.",
    introduction:
      "The agent reads this text with your first message. Until then it does nothing and uses none of your limit. You can edit the text or clear it.",
    notChosen:
      "The plan does not choose OpenCode 2 by itself: adehq does not know its cost or what is left",
  },
} as const;

const openCode = "OpenCode 2";
const claude = accounts.find((item) => item.id === mainAccount)!;
const openCodeAccount: Common_Account = {
  ...claude,
  id: "01a254bc-f780-7006-8006-1c0000000572",
  client: "open_code2",
  label: openCode,
  home: {
    ...claude.home,
    path: "/accounts/open_code2",
    canonical_path: "/accounts/open_code2",
  },
};

/** The core's word on OpenCode: where it starts, and on macOS and Windows. */
function found(state: "installed" | "missing" | "off"): {
  clients: Common_AccountClientInfo[];
} {
  return {
    clients: [
      {
        client: "open_code2",
        installed: state === "installed",
        program: state === "installed" ? "/usr/local/bin/opencode2" : null,
        version: null,
        home_variable: null,
        default_home: "/home/user/.config/opencode",
        multi_account: true,
        checked_at: ago(1),
        ...(state === "off" && {
          launch_available: false,
          home_variables: [
            "XDG_CONFIG_HOME",
            "XDG_DATA_HOME",
            "XDG_CACHE_HOME",
            "XDG_STATE_HOME",
          ],
        }),
      },
    ],
  };
}

/** The worker's stopped tab on `client`. */
function worker(
  client: "claude_code" | "open_code2",
): Pick<ControlSetup, "roles" | "terminals"> {
  const source = terminals.find((item) => item.id === workerTerminal);
  if (!source?.agent) throw new Error("Missing the worker's tab");
  const tab: Common_Terminal = {
    ...source,
    state: "exited",
    exit: {
      status: { kind: "unix_code", code: 0 },
      reason: "closed",
      forced: false,
      at: ago(1),
    },
    agent: { ...source.agent, client, state: "ended", notes: [] },
  };
  return {
    terminals: [tab],
    roles: roles
      .filter((item) => item.project_id === teamId)
      .map((item) =>
        item.id === workerRole
          ? {
              ...item,
              client,
              state: "ended",
              control: { ...item.control!, launch: null },
            }
          : item,
      ),
  };
}

async function open(page: Page, path: string, setup: Partial<ControlSetup>) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [claude],
    ...worker("claude_code"),
    ...setup,
  });
  await page.goto(path);
}

/** How often the page has read what is installed. */
const detections = (page: Page) =>
  page.evaluate(() => Number(Reflect.get(window, "ADE_CONTROL_DETECTIONS")));

/** The field's list, open, with every client that was always there. */
async function openList(form: Locator, name: string) {
  const field = form.getByRole("combobox", { name, exact: true });
  await field.scrollIntoViewIfNeeded();
  await field.click();
  const list = form.getByRole("listbox", { name, exact: true });
  for (const other of [/^Claude/, /^Codex/, /^Qwen Code/, /^Antigravity/])
    await expect(list.getByRole("option", { name: other })).toHaveCount(1);
  return {
    field,
    list,
    option: list.getByRole("option", { name: /^OpenCode 2/ }),
  };
}

/** The row names the client and what is missing, and a press on it chooses nothing. */
async function expectNeedsAccount(
  { field, list, option }: Awaited<ReturnType<typeof openList>>,
  reason: string,
) {
  await expect(option).toHaveAttribute("aria-disabled", "true");
  await expect(option.locator(".dropdown-option-hint")).toHaveText(reason);
  const before = await field.innerText();
  // Playwright waits for an enabled element; a person can press this one.
  await option.click({ force: true });
  await expect(list).toBeVisible();
  await expect(field).toHaveText(before);
}

/** The row can be chosen, and nothing stands beside it. */
async function expectCanBeChosen({
  option,
}: Awaited<ReturnType<typeof openList>>) {
  await expect(option).not.toHaveAttribute("aria-disabled", "true");
  await expect(option.locator(".dropdown-option-hint")).toHaveCount(0);
}

/** How many starts the page has sent. */
const starts = async (page: Page) =>
  (await controlRequests(page)).filter((item) => item.op === "agent.start");

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  for (const width of language === "ru" ? [390, 1440] : [390]) {
    test.describe(`OpenCode 2 in the forms, ${language} at ${String(width)}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 950 },
      });
      test.beforeEach(async ({ page }) => {
        await page.addInitScript((value) => {
          localStorage.setItem("ade.ui.language.v1", value);
        }, language);
      });

      const frame = async (page: Page, path: string) => {
        await page.evaluate(() => document.fonts.ready);
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, { path, animations: "disabled" });
      };
      const picture = (name: string) =>
        `opencode-start-${name}-${language}-${String(width)}.png`;

      const roleForm = async (page: Page, setup: Partial<ControlSetup>) => {
        await open(page, `/?project=${teamId}&tab=agents`, setup);
        const panel = page.getByRole("tabpanel", { name: text.agents });
        await panel
          .getByRole("button", { name: text.add, exact: true })
          .click();
        return panel.getByRole("form", { name: text.add });
      };

      test("a role starts on OpenCode 2 once it has an account", async ({
        page,
      }, info) => {
        const form = await roleForm(page, {
          accounts: [claude, openCodeAccount],
          ...found("installed"),
          launches: ["started"],
        });
        await form.getByRole("textbox", { name: text.name }).fill(text.role);
        const { field, option } = await openList(form, text.client);
        await expect(option).not.toHaveAttribute("aria-disabled", "true");
        await expect(option.locator(".dropdown-option-hint")).toHaveCount(0);
        await frame(page, info.outputPath(picture("role-account")));
        await option.click();
        await expect(field).toHaveText(openCode);
        // Only the one agent of a project has the introduction that OpenCode does not get.
        await expect(form.getByText(text.noIntroduction)).toHaveCount(0);
        await frame(page, info.outputPath(picture("role-chosen")));
        const account = form.getByRole("combobox", {
          name: text.account,
          exact: true,
        });
        await account.click();
        await expect(
          form.getByRole("option", { name: /^OpenCode 2/ }),
        ).toHaveCount(1);
        await account.press("Escape");
        // The account says it all: only the model is asked.
        expect(await detections(page)).toBeNaN();
        const start = form.getByRole("button", {
          name: text.start,
          exact: true,
        });
        await expect(start).toBeDisabled();
        await form
          .getByRole("textbox", { name: text.modelId, exact: true })
          .fill("anthropic/claude-sonnet-5-6");
        await start.click();
        await expect(form).toBeHidden();
        expect(
          (await controlRequests(page))
            .filter((item) => item.op === "agent.start")
            .map((item) => item.args),
        ).toEqual([
          expect.objectContaining({
            client: "open_code2",
            model: "anthropic/claude-sonnet-5-6",
          }),
        ]);
      });

      test("a role's form lets OpenCode 2 be chosen without an account", async ({
        page,
      }, info) => {
        const form = await roleForm(page, found("installed"));
        const opened = await openList(form, text.client);
        await expectCanBeChosen(opened);
        await frame(page, info.outputPath(picture("role-can-be-chosen")));
        // The keys reach it, too.
        await opened.field.press("End");
        await opened.field.press("Enter");
        await expect(opened.field).toHaveText(openCode);
        expect(await detections(page)).toBe(1);
      });

      // What neither a width nor a language changes runs once.
      if (language === "ru" && width === 390)
        test("a role's form has no OpenCode 2 where adehq does not start it", async ({
          page,
        }) => {
          const form = await roleForm(page, found("off"));
          await expect.poll(() => detections(page)).toBe(1);
          const { option } = await openList(form, text.client);
          await expect(option).toHaveCount(0);
        });

      // ADE-549: the forms, the wizard and the accounts call it the same.
      test("a role's form calls Google's client Antigravity", async ({
        page,
      }, info) => {
        const form = await roleForm(page, found("installed"));
        const { field, list } = await openList(form, text.client);
        const option = list.getByRole("option", { name: /^Antigravity/ });
        await expect(option).not.toContainText("CLI");
        await option.click();
        await expect(field).toHaveText("Antigravity");
        await frame(page, info.outputPath(picture("549-antigravity")));
      });

      if (language === "ru" && width === 390)
        test("OpenCode 2 that is not installed stands as every other client", async ({
          page,
        }) => {
          const form = await roleForm(page, found("missing"));
          const { option } = await openList(form, text.client);
          await expect(option).toHaveCount(1);
          await expect(option).not.toHaveAttribute("aria-disabled", "true");
          await expect(option.locator(".dropdown-option-hint")).toHaveCount(0);
        });

      test("the single agent's form names what OpenCode 2 lacks", async ({
        page,
      }, info) => {
        await open(page, `/?project=${singleId}`, {
          ...found("installed"),
          launches: ["started"],
        });
        await page
          .getByRole("button", { name: text.openStart, exact: true })
          .click();
        const form = page.locator(".single-agent-start:visible");
        await expectNeedsAccount(
          await openList(form, text.client),
          text.reason,
        );
        await frame(page, info.outputPath(picture("single-needs-account")));
        expect(await detections(page)).toBe(1);
      });

      if (language === "ru" && width === 390)
        test("opened again, a form reads anew what is installed", async ({
          page,
        }) => {
          await open(page, `/?project=${singleId}`, found("missing"));
          const toggle = page.getByRole("button", {
            name: text.openStart,
            exact: true,
            expanded: false,
          });
          const form = page.locator(".single-agent-start:visible");
          await toggle.click();
          await expect.poll(() => detections(page)).toBe(1);
          const { field, option } = await openList(form, text.client);
          await expect(option).not.toHaveAttribute("aria-disabled", "true");
          await field.press("Escape");

          // The person closes the form, installs OpenCode and opens the form again.
          await page
            .getByRole("button", {
              name: text.openStart,
              exact: true,
              expanded: true,
            })
            .click();
          await expect(form).toHaveCount(0);
          await detectClients(page, found("installed").clients);
          await toggle.click();
          await expect.poll(() => detections(page)).toBe(2);
          await expectNeedsAccount(
            await openList(form, text.client),
            text.reason,
          );
          expect(await detections(page)).toBe(2);
        });

      /** The agents step of a new project, whose agents were all picked on `client`. */
      const wizard = async (
        page: Page,
        mode: "team" | "single",
        client: "claude_code" | "open_code2",
        setup: Partial<ControlSetup>,
      ) => {
        await page.addInitScript(
          (draft) => {
            sessionStorage.setItem("ade.newProject", JSON.stringify(draft));
          },
          {
            title: "Shop",
            folder: "shop",
            mode,
            agents: Object.fromEntries(
              ["pm", "lead", "agent"].map((agent) => [
                agent,
                { client, account: "", model: "", prompt: null },
              ]),
            ),
          },
        );
        await open(page, "/?new=agents", { ...setup, createProject: true });
        return async (agent: "pm" | "lead" | "agent") => {
          const row = page.locator(`[data-agent="${agent}"]`);
          await row.locator("button[aria-expanded]").first().click();
          return row.locator(".wizard-agent-fields");
        };
      };

      test("the new project's rows let OpenCode 2 be chosen without an account, read once", async ({
        page,
      }, info) => {
        const fields = await wizard(
          page,
          "team",
          "claude_code",
          found("installed"),
        );
        for (const agent of ["pm", "lead"] as const) {
          const opened = await openList(await fields(agent), text.wizardClient);
          await expectCanBeChosen(opened);
          if (agent === "pm")
            await frame(page, info.outputPath(picture("wizard-can-be-chosen")));
          await opened.field.press("Escape");
        }
        expect(await detections(page)).toBe(1);
      });

      test("only a new project's one agent is said to read its introduction later", async ({
        page,
      }, info) => {
        const setup = {
          accounts: [claude, openCodeAccount],
          ...found("installed"),
        };
        const fields = await wizard(page, "single", "open_code2", setup);
        const own = await fields("agent");
        await expect(own.getByText(text.introduction)).toBeVisible();
        await expect(own.getByText(text.noIntroduction)).toHaveCount(0);
        await frame(page, info.outputPath(picture("wizard-single-chosen")));
        // On a phone the introduction stands below the first screen.
        if (width === 390) {
          await own.getByText(text.introduction).scrollIntoViewIfNeeded();
          const name = "wizard-single-introduction";
          await frame(page, info.outputPath(picture(name)));
        }
        // The widths between: the projects list stands from 1024, the section column from 1200.
        for (const between of width === 1440 ? [1200, 1024] : []) {
          await page.setViewportSize({ width: between, height: 950 });
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth),
          ).toBeLessThanOrEqual(between);
          const name = `wizard-single-chosen-at-${String(between)}`;
          await frame(page, info.outputPath(picture(name)));
        }
        if (width === 1440) await page.setViewportSize({ width, height: 950 });

        // A team's agents get theirs as the first message.
        await page.getByRole("radio", { name: text.team }).check();
        for (const agent of ["pm", "lead"] as const) {
          const field = await fields(agent);
          await expect(
            field.getByRole("combobox", {
              name: text.wizardClient,
              exact: true,
            }),
          ).toHaveText(openCode);
          await expect(field.getByText(text.introduction)).toHaveCount(0);
          await expect(field.getByText(text.noIntroduction)).toHaveCount(0);
        }
      });

      test("a role's tab says why the plan passes OpenCode 2 over", async ({
        page,
      }, info) => {
        const reason = "client_not_chosen";
        await open(
          page,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          {
            accounts: [claude, openCodeAccount],
            planPreviews: {
              [workerRole]: {
                outcome: null,
                active: null,
                next: null,
                reason,
                retry_at: null,
                limits: [],
                auto_move: true,
                skipped: [
                  { account_id: claude.id, reason: "vendor_limit_reached" },
                  { account_id: openCodeAccount.id, reason },
                ],
              },
            },
          },
        );
        const line = page.locator(".account-plan-status:visible");
        await expect(line).toContainText(text.notChosen);
        await line.scrollIntoViewIfNeeded();
        await frame(page, info.outputPath(picture("plan-passes-over")));
      });

      // ADE-817: «Добавить роль» has no start later, so a press without an account leads to one.
      // What neither a width nor a language changes runs once.
      if (language === "ru" && width === 390) {
        const missing = (client: string) => `Для ${client} нет аккаунта`;
        const addButton = (form: Locator) =>
          form.getByRole("button", { name: "Добавить аккаунт", exact: true });

        test("@chromium a role without an account leads to one, and what is filled in stays", async ({
          page,
        }, info) => {
          await roleForm(page, {
            ...found("installed"),
            launches: ["no_account", "started"],
          });
          const form = page.locator(".core-role-form");
          const name = form.getByRole("textbox", { name: text.name });
          await name.fill(text.role);
          const opened = await openList(form, text.client);
          await expectCanBeChosen(opened);
          await opened.option.click();
          const start = form.getByRole("button", {
            name: text.start,
            exact: true,
          });
          await start.click();
          await expect(form.getByText(missing(openCode))).toBeVisible();
          // The words say it, so no code line stands beside them.
          await expect(form.getByText("Код ответа")).toHaveCount(0);
          await addButton(form).click();
          await expect(form.locator(".wizard-setup")).toBeVisible();
          await expect(name).toHaveValue(text.role);
          await expect(opened.field).toHaveText(openCode);

          await addAccount(page, openCodeAccount);
          await expect(form.locator(".wizard-setup")).toHaveCount(0);
          await expect(form.getByText(missing(openCode))).toHaveCount(0);
          await expect(form.locator(".core-error")).toHaveCount(0);
          await expect(name).toHaveValue(text.role);
          await expect(opened.field).toHaveText(openCode);
          // With the account there, a start waits for a provider and a model.
          const identifier = form.getByRole("textbox", {
            name: text.modelId,
            exact: true,
          });
          const why = form.getByText("Выберите модель", { exact: true });
          await expect(identifier).toHaveValue("");
          await expect(start).toBeDisabled();
          await expect(why).toBeVisible();
          await identifier.scrollIntoViewIfNeeded();
          await shot(page, {
            path: info.outputPath("role-model-field-390.png"),
          });
          await page.setViewportSize({ width: 390, height: 1900 });
          await start.scrollIntoViewIfNeeded();
          await shot(page, {
            path: info.outputPath("role-model-whole-390.png"),
          });
          await page.setViewportSize({ width: 390, height: 844 });
          await identifier.fill("claude-sonnet-5-6");
          await expect(start).toBeDisabled();
          await identifier.fill("anthropic/claude-sonnet-5-6");
          await start.click();
          await expect(page.locator(".core-role-form")).toHaveCount(0);
          const sentRole = expect.objectContaining({
            client: "open_code2",
            role: expect.objectContaining({ title: text.role }),
          });
          const args = (await starts(page)).map((item) => item.args);
          expect(args).toEqual([sentRole, sentRole]);
          expect(args[0]).not.toHaveProperty("model");
          expect(args[1]).toMatchObject({
            model: "anthropic/claude-sonnet-5-6",
          });
        });

        test("@chromium with a plan, a role without an account leads to one and nothing starts", async ({
          page,
        }) => {
          const preview = {
            outcome: null,
            active: null,
            next: null,
            reason: "no_account_in_plan",
            retry_at: null,
            limits: [],
            auto_move: true,
            skipped: [],
          } as const;
          await roleForm(page, {
            accounts: [claude],
            ...found("installed"),
            launches: ["started"],
            // The plan is on by the worker's answer; a new agent has no role id.
            planPreviews: {
              [workerRole]: { ...preview, limits: [], skipped: [] },
              undefined: { ...preview, limits: [], skipped: [] },
            },
          });
          const form = page.locator(".core-role-form");
          const name = form.getByRole("textbox", { name: text.name });
          await name.fill(text.role);
          const field = form.getByRole("combobox", {
            name: text.client,
            exact: true,
          });
          await field.click();
          await form.getByRole("option", { name: /^Codex/ }).click();
          await form
            .getByRole("button", { name: text.start, exact: true })
            .click();
          await expect(form.getByText(missing("Codex"))).toBeVisible();
          await addButton(form).click();
          await expect(form.locator(".wizard-setup")).toBeVisible();
          await addAccount(page, {
            ...openCodeAccount,
            id: "01a254bc-f780-7006-8006-1c0000000817",
            client: "codex",
            label: "Codex",
          });
          await expect(form.getByText(missing("Codex"))).toHaveCount(0);
          await expect(name).toHaveValue(text.role);
          await expect(field).toHaveText(/^Codex/);
          expect(await starts(page)).toEqual([]);
        });
      }

      if (language === "ru" && width === 390) {
        for (const named of [false, true]) {
          test(`@chromium with a plan that names ${named ? "a" : "no"} model, a new OpenCode role ${named ? "asks for nothing" : "asks for one"}`, async ({
            page,
          }) => {
            const preview = {
              outcome: null,
              active: null,
              next: {
                account_id: openCodeAccount.id,
                client: "open_code2" as const,
                model: named ? "standin/preset" : "",
                transition: "start" as const,
              },
              reason: null,
              retry_at: null,
              limits: [],
              auto_move: true,
              skipped: [],
            };
            await roleForm(page, {
              accounts: [claude, openCodeAccount],
              ...found("installed"),
              launches: ["started"],
              planPreviews: { [workerRole]: preview, undefined: preview },
            });
            const form = page.locator(".core-role-form");
            await form
              .getByRole("textbox", { name: text.name })
              .fill(text.role);
            const { field, option } = await openList(form, text.client);
            await option.click();
            await expect(field).toHaveText(openCode);
            const identifier = form.getByRole("textbox", {
              name: text.modelId,
              exact: true,
            });
            const start = form.getByRole("button", {
              name: text.start,
              exact: true,
            });
            if (named) {
              await expect(start).toBeEnabled();
              await expect(identifier).toHaveCount(0);
            } else {
              await expect(start).toBeDisabled();
              await identifier.fill("anthropic/claude-sonnet-5-6");
            }
            await start.click();
            await expect(page.locator(".core-role-form")).toHaveCount(0);
            const [sent] = await starts(page);
            expect(sent?.args).toMatchObject({
              client: "open_code2",
              expect_account_id: openCodeAccount.id,
              ...(named ? {} : { model: "anthropic/claude-sonnet-5-6" }),
            });
            if (named) expect(sent?.args).not.toHaveProperty("model");
          });
        }
      }

      const replaceForm = async (page: Page, setup: Partial<ControlSetup>) => {
        await open(
          page,
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          { launches: ["started"], handoverFiles: [], ...setup },
        );
        const header = page.locator(".project-terminals .role-tab-header");
        await header
          .getByRole("button", { name: text.more, exact: true })
          .click();
        await header
          .getByRole("button", { name: text.replace, exact: true })
          .click();
        return header.getByRole("form", { name: text.replaceForm });
      };

      test("the replace panel names what OpenCode 2 lacks", async ({
        page,
      }, info) => {
        const form = await replaceForm(page, found("installed"));
        await expectNeedsAccount(
          await openList(form, text.client),
          text.reason,
        );
        await frame(page, info.outputPath(picture("replace-needs-account")));
        expect(await detections(page)).toBe(1);
      });

      // Its account may be gone, or the project may come from another system.
      if (language === "ru" && width === 390)
        for (const state of ["installed", "off"] as const)
          test(
            `a role on OpenCode 2 keeps its client in the replace panel, ${state}`,
            { tag: "@nightly-webkit" },
            async ({ page }) => {
              const form = await replaceForm(page, {
                ...worker("open_code2"),
                ...found(state),
              });
              await expect.poll(() => detections(page)).toBe(1);
              const { field, option } = await openList(form, text.client);
              await expect(field).toHaveText(openCode);
              await expect(option).toHaveAttribute("aria-selected", "true");
              await expect(option).not.toHaveAttribute("aria-disabled", "true");
              await expect(option.locator(".dropdown-option-hint")).toHaveText(
                labels.ru.now,
              );
            },
          );
    });
  }
}
