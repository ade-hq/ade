// ADE-417 (control.md 4.1 and section 10): the owner chooses the language a
// role answers in, in both start forms, in the role's menu and when the agent
// is replaced.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_AccountClient,
  Common_AdapterHandover,
  Common_AdapterRole,
  Common_AnswerLanguage,
  Common_RoleProfileInput,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  controlRequests,
  releaseLanguage,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";

const labels = {
  ru: {
    locale: "ru-RU",
    label: "Язык общения с вами",
    client: "Русский, как в интерфейсе",
    ru: "Русский",
    en: "Английский",
    next: "Применится при следующем запуске",
    agents: "Агенты",
    add: "Добавить роль",
    name: "Название роли",
    role: "Ревьюер",
    pm: "PM",
    start: "Запустить",
    openStart: "Запустить агента",
    startClaude: "Запустить Claude Code",
    more: "Ещё действия",
    replace: "Заменить агента, модель или аккаунт…",
    replaceForm: "Заменить агента",
    submit: "Заменить",
    review: "Проверить и запустить",
    files: (client: string) => `Файлы для ${client}`,
  },
  en: {
    locale: "en-US",
    label: "Language used with you",
    client: "English, as in the interface",
    ru: "Russian",
    en: "English",
    next: "Applies on next start",
    agents: "Agents",
    add: "Add role",
    name: "Role name",
    role: "Reviewer",
    pm: "PM",
    start: "Start",
    openStart: "Start the agent",
    startClaude: "Start Claude Code",
    more: "More actions",
  },
} as const;

/** The worker's stopped tab on `client`, with the language saved and asked. */
function worker(
  client: Common_AccountClient,
  saved: Common_AnswerLanguage | null,
  handover?: Common_AdapterHandover,
  set: "pm" | "worker" = "pm",
): Pick<ControlSetup, "roles" | "terminals"> {
  const source = terminals.find((item) => item.id === workerTerminal);
  if (!source?.agent) throw new Error("Missing the worker's tab");
  const profile = saved ? { profile: { answer_language: saved } } : {};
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
      ...source.agent,
      client,
      state: "ended",
      session: {
        ...source.agent.session,
        client,
        verification: "verified",
        resumable: true,
      },
      notes: [],
      ...profile,
    },
  };
  return {
    terminals: [tab],
    roles: roles
      .filter((item) => item.project_id === teamId)
      .map((item): Common_AdapterRole =>
        item.id === workerRole
          ? {
              ...item,
              client,
              state: "ended",
              control: { ...item.control!, set, launch: null },
              ...profile,
              ...(handover ? { handover } : {}),
            }
          : item,
      ),
  };
}

/** The pack of a handover to `client` waits for the owner's check. */
function confirming(
  client: Common_AccountClient,
  profile?: Common_RoleProfileInput,
): Common_AdapterHandover {
  return {
    id: "01a254bc-f780-7010-8010-5eed00000417",
    kind: "other_client",
    phase: "confirming",
    phase_started_at: ago(1),
    deadline_at: null,
    input_held: false,
    confirm: true,
    from: {
      generation: 1,
      client: "claude_code",
      model: null,
      effort: null,
      account_id: null,
      session_id: null,
    },
    to: {
      generation: null,
      client,
      model: null,
      effort: null,
      account_id: null,
      ...(profile ? { profile } : {}),
    },
    note: { state: "skipped", reason: "not_requested", bytes: null },
    parts: [],
    pack_sha256: "b".repeat(64),
    pack_bytes: 640,
    pack_kept: true,
    failure: null,
    running: "none",
    created_at: ago(2),
    ended_at: null,
  };
}

const files = [{ name: "README.md", text: "# Handover\n" }];

async function open(page: Page, path: string, setup: Partial<ControlSetup>) {
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto(path);
}

/** What the page sent of the starts and the setter, in order. */
async function sent(page: Page, op: string) {
  return (await controlRequests(page))
    .filter((item) => item.op === op)
    .map((item) => item.args);
}

async function choose(field: Locator, name: string) {
  await field.getByRole("combobox").click();
  await field.getByRole("option", { name, exact: true }).click();
  await expect(field.getByRole("combobox")).toHaveText(name);
}

const workerTab = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  for (const width of [390, 1024, 1200, 1440]) {
    const frame = async (page: Page, info: TestInfo, name: string) => {
      // At 1024 the sections are behind the menu button; their column joins at 1200.
      if (width > 390) {
        const sections = page.locator(".workspace > .sections");
        await expect(sections).toBeVisible({ visible: width >= 1200 });
        await expect(page.locator(".topbar-menu")).toBeVisible({
          visible: width < 1200,
        });
        await expect(page.locator(".shell > .rail")).toBeVisible();
      }
      await page.evaluate(() => document.fonts.ready);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-417-${name}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
      });
    };

    test.describe(`answer language, ${language} at ${String(width)}px`, () => {
      test.use({
        locale: text.locale,
        viewport: { width, height: width === 390 ? 844 : 950 },
      });

      const openMenu = async (page: Page) => {
        const header = page.locator(".project-terminals .role-tab-header");
        await header
          .getByRole("button", { name: text.more, exact: true })
          .click();
        const menu = header.getByRole("group", {
          name: text.more,
          exact: true,
        });
        const row = menu.getByRole("button", { name: text.label, exact: true });
        await expect(row).toBeVisible();
        return { header, menu, row };
      };

      test("a new role starts with the language chosen", async ({
        page,
      }, info) => {
        await open(page, `/?project=${teamId}&tab=agents`, {
          ...worker("claude_code", null, undefined, "worker"),
          launches: ["started"],
          // As the core does: the client's default account answers `account.resolve`.
          resolveNoAccount: true,
        });
        const panel = page.getByRole("tabpanel", { name: text.agents });
        await panel
          .getByRole("button", { name: text.add, exact: true })
          .click();
        const form = panel.getByRole("form", { name: text.add });
        await form.getByRole("textbox", { name: text.name }).fill(text.role);
        await choose(form.locator(".team-role-field"), text.pm);
        const field = form.locator(".answer-language-field");
        await expect(
          field.getByRole("combobox", { name: text.label, exact: true }),
        ).toHaveText(text.client);
        await choose(field, text.ru);
        await field.scrollIntoViewIfNeeded();
        await expect(field).toBeInViewport({ ratio: 1 });
        await frame(page, info, "start");
        await form
          .getByRole("button", { name: text.start, exact: true })
          .click();
        await expect(form).toBeHidden();
        const [start, ...others] = await sent(page, "agent.start");
        expect(others).toEqual([]);
        expect(start).toMatchObject({ profile: { answer_language: "ru" } });
      });

      test("the single agent's form offers the language too", async ({
        page,
      }, info) => {
        await open(page, `/?project=${singleId}`, {
          ...worker("claude_code", null, undefined, "worker"),
          launches: ["started"],
        });
        await page
          .getByRole("button", { name: text.openStart, exact: true })
          .click();
        const form = page.locator(".single-agent-start:visible");
        const field = form.locator(".answer-language-field");
        await expect(field.getByRole("combobox")).toHaveText(text.client);
        await choose(field, text.en);
        await field.scrollIntoViewIfNeeded();
        await frame(page, info, "start-single");
        await form
          .getByRole("button", { name: text.startClaude, exact: true })
          .click();
        await expect
          .poll(() => sent(page, "agent.start"))
          .toEqual([
            expect.objectContaining({ profile: { answer_language: "en" } }),
          ]);
      });

      test("the role's menu saves the language for the next start", async ({
        page,
      }, info) => {
        await open(page, workerTab, worker("claude_code", "ru"));
        const { header, row } = await openMenu(page);
        await expect(row).toHaveAccessibleDescription(text.ru);
        await row.click();
        const field = header.locator(".answer-language-field");
        const choice = field.getByRole("combobox", {
          name: text.label,
          exact: true,
        });
        await expect(choice).toBeFocused();
        await expect(choice).toHaveText(text.ru);
        await expect(choice).toHaveAccessibleDescription("");
        await choose(field, text.en);
        await expect(choice).toHaveAccessibleDescription(text.next);
        await expect(field.getByText(text.next, { exact: true })).toBeVisible();
        expect(await sent(page, "role.set_profile")).toEqual([
          { role_id: workerRole, answer_language: "en" },
        ]);
        await frame(page, info, "menu-field");
        await choice.press("Escape");
        await expect(field).toHaveCount(0);
        await expect(
          header.getByRole("button", { name: text.more, exact: true }),
        ).toBeFocused();
        const again = await openMenu(page);
        await expect(again.row).toHaveAccessibleDescription(
          `${text.en}. ${text.next}`,
        );
        await again.row.scrollIntoViewIfNeeded();
        await frame(page, info, "menu");
      });

      test("a role on OpenCode takes another language and none", async ({
        page,
      }, info) => {
        await open(page, workerTab, worker("open_code2", "ru"));
        const { header, row } = await openMenu(page);
        await expect(row).toHaveAccessibleDescription(text.ru);
        await row.click();
        const field = header.locator(".answer-language-field");
        const choice = field.getByRole("combobox", {
          name: text.label,
          exact: true,
        });
        await expect(choice).toBeEnabled();
        await expect(choice).toHaveText(text.ru);
        await expect(choice).toHaveAccessibleDescription("");
        await choose(field, text.en);
        await expect(choice).toHaveAccessibleDescription(text.next);
        await frame(page, info, "opencode");
        await choose(field, text.client);
        const saved = [
          { role_id: workerRole, answer_language: "en" },
          { role_id: workerRole, answer_language: null },
        ];
        expect(await sent(page, "role.set_profile")).toEqual(saved);

        // Nothing is saved now, so choosing the same row sends nothing.
        await choose(field, text.client);
        expect(await sent(page, "role.set_profile")).toEqual(saved);
      });
    });
  }

  // What no language changes runs in one.
  if (language === "ru")
    test.describe(`answer language on a desktop, ${language}`, () => {
      test.use({
        locale: text.locale,
        viewport: { width: 1440, height: 950 },
      });

      // Only the page's keyboard here: a locator's press focuses its element
      // first and hides a focus that was lost.
      test("the keyboard stays in the panel while the language is saved", async ({
        page,
      }) => {
        await open(page, workerTab, {
          ...worker("claude_code", "ru"),
          holdLanguage: true,
        });
        const header = page.locator(".project-terminals .role-tab-header");
        const more = header.getByRole("button", {
          name: text.more,
          exact: true,
        });
        const field = header.locator(".answer-language-field");
        const choice = field.getByRole("combobox");
        const openField = async () => {
          await more.click();
          await header
            .getByRole("group", { name: text.more, exact: true })
            .getByRole("button", { name: text.label, exact: true })
            .click();
          await expect(choice).toBeFocused();
        };
        const pick = async (key: "ArrowDown" | "ArrowUp", requests: number) => {
          await expect(choice).toBeEnabled();
          await page.keyboard.press("Enter");
          await expect(choice).toHaveAttribute("aria-expanded", "true");
          await page.keyboard.press(key);
          await page.keyboard.press("Enter");
          await expect
            .poll(() => sent(page, "role.set_profile"))
            .toHaveLength(requests);
          await expect(choice).toBeDisabled();
          await expect(choice).toBeFocused();
        };

        // Escape during the save: the panel closes and the save goes on.
        await openField();
        await pick("ArrowDown", 1);
        await page.keyboard.press("Enter");
        await expect(choice).toHaveAttribute("aria-expanded", "false");
        await page.keyboard.press("Escape");
        await expect(field).toHaveCount(0);
        await expect(more).toBeFocused();
        expect(await releaseLanguage(page)).toBe(true);

        // Escape after the save.
        await openField();
        await expect(choice).toHaveText(text.en);
        await pick("ArrowUp", 2);
        expect(await releaseLanguage(page)).toBe(true);
        await expect(choice).toHaveText(text.ru);
        await expect(choice).toBeEnabled();
        await expect(choice).toBeFocused();
        await page.keyboard.press("Escape");
        await expect(field).toHaveCount(0);
        await expect(more).toBeFocused();
        expect(await sent(page, "role.set_profile")).toEqual([
          { role_id: workerRole, answer_language: "en" },
          { role_id: workerRole, answer_language: "ru" },
        ]);
      });

      test(
        "the replacement opens on the saved language and sends a new one",
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          await open(page, workerTab, {
            ...worker("claude_code", "ru"),
            launches: ["started"],
            handoverFiles: files,
          });
          const header = page.locator(".project-terminals .role-tab-header");
          await header
            .getByRole("button", { name: text.more, exact: true })
            .click();
          await header
            .getByRole("button", { name: labels.ru.replace, exact: true })
            .click();
          const form = header.getByRole("form", {
            name: labels.ru.replaceForm,
          });
          const field = form.locator(".answer-language-field");
          await expect(field.getByRole("combobox")).toHaveText(text.ru);
          await choose(field, text.en);
          await form
            .getByRole("button", { name: labels.ru.submit, exact: true })
            .click();
          await expect
            .poll(() => sent(page, "agent.relaunch"))
            .toEqual([
              expect.objectContaining({ profile: { answer_language: "en" } }),
            ]);
        },
      );

      for (const [name, client, title, patch, line] of [
        [
          "the new agent's language",
          "codex",
          "Codex",
          { answer_language: "en" },
          `${text.label}: ${text.en}`,
        ],
        [
          "the language the role keeps on OpenCode",
          "open_code2",
          "OpenCode",
          undefined,
          `${text.label}: ${text.ru}`,
        ],
      ] as const)
        test(
          `the pack's check says ${name}`,
          { tag: "@nightly-webkit" },
          async ({ page }) => {
            await open(page, workerTab, {
              ...worker("claude_code", "ru", confirming(client, patch)),
              handoverFiles: files,
            });
            await page
              .locator(".project-terminals .role-tab-header")
              .getByRole("button", { name: labels.ru.review, exact: true })
              .click();
            const pack = page.getByRole("region", {
              name: labels.ru.files(title),
            });
            await expect(pack.getByText(line, { exact: true })).toBeVisible();
          },
        );
    });
}

test(
  "a start sends no language the person did not touch",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const text = labels.ru;
    await page.setViewportSize({ width: 1440, height: 950 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await open(page, `/?project=${teamId}&tab=agents`, {
      ...worker("claude_code", null, undefined, "worker"),
      launches: ["started"],
      // As the core does: the client's default account answers `account.resolve`.
      resolveNoAccount: true,
    });
    const panel = page.getByRole("tabpanel", { name: text.agents });
    await panel.getByRole("button", { name: text.add, exact: true }).click();
    const form = panel.getByRole("form", { name: text.add });
    await form.getByRole("textbox", { name: text.name }).fill(text.role);
    await choose(form.locator(".team-role-field"), text.pm);
    await expect(
      form.getByRole("combobox", { name: text.label, exact: true }),
    ).toHaveText(text.client);
    await form.getByRole("button", { name: text.start, exact: true }).click();
    await expect(form).toBeHidden();
    const [start] = await sent(page, "agent.start");
    expect(start).not.toHaveProperty("profile");
  },
);
