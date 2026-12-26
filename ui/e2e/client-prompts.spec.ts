// ADE-550 (adapters.md 2.1.3): beside «Как у агента» both start forms, the role's menu and the
// replacement say that the client will not ask, that its own model decides, or that adehq cannot
// tell. A client that asks has no line. The core's answers come through the late answers, so the
// fake core stays as it is: by itself it does not know the question, like an older core.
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
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  agentRole,
  agentTerminal,
  ago,
  keyAccount,
  mainAccount,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  holdAnswers,
  pressThroughAnswer,
  releaseAnswers,
} from "./support/late-answer";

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

/** The worker's agent has ended, so nothing holds the replacement back. */
const stoppedWorker = {
  terminals: terminals.map((tab): Common_Terminal =>
    tab.id === workerTerminal
      ? {
          ...tab,
          state: "exited",
          exit: {
            status: { kind: "unix_code", code: 0 },
            reason: "closed",
            forced: false,
            at: ago(1),
          },
          agent: { ...tab.agent!, state: "ended", notes: [] },
        }
      : tab,
  ),
  roles: roles.map((item): Common_AdapterRole =>
    item.id === workerRole
      ? {
          ...item,
          state: "ended",
          control: { ...item.control!, launch: null },
        }
      : item,
  ),
};

/** The same worker on Codex, with a session that can go on. */
const stoppedCodex = {
  terminals: stoppedWorker.terminals.map((tab): Common_Terminal =>
    tab.id === workerTerminal
      ? {
          ...tab,
          accounts: [
            { client: "codex", account_id: keyAccount, resolved_by: "role" },
          ],
          agent: {
            ...tab.agent!,
            client: "codex",
            session: {
              ...tab.agent!.session,
              client: "codex",
              verification: "verified",
              resumable: true,
            },
          },
        }
      : tab,
  ),
  roles: stoppedWorker.roles.map((item): Common_AdapterRole =>
    item.id === workerRole ? { ...item, client: "codex" } : item,
  ),
};

for (const language of ["ru", "en"] as const) {
  const { locale, all } = words[language];
  const text = all.rolePermission;
  const lines = {
    does_not_ask: text.clientDoesNotAsk("Claude Code"),
    reviews: text.clientReviews("Claude Code"),
    unknown: text.clientUnknown("Claude Code"),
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

      // The same field in one more form: the phone's width is enough.
      if (width === 390)
        test("the replace form says it too", async ({ page }, info) => {
          await open(
            page,
            `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
            stoppedWorker,
          );
          const { header, menu } = await openMenu(page);
          await menu
            .getByRole("button", { name: all.handover.menu, exact: true })
            .click();
          const form = header.getByRole("form", { name: all.handover.title });
          const choice = choiceIn(form);
          await expect(choice).toHaveText(text.asClient);
          for (const prompts of said) {
            await answerNow(page, prompts);
            await expect(choice).toHaveAccessibleDescription(lines[prompts]);
          }
          await answerNow(page, "does_not_ask");
          const line = form.getByText(lines.does_not_ask, { exact: true });
          await line.scrollIntoViewIfNeeded();
          await expect(line).toBeInViewport({ ratio: 1 });
          await frame(page, info, "replace-does_not_ask");
        });
    });
  }
}

test.describe("what the client will ask, the rules of the line", () => {
  test.use({ locale: "ru-RU", viewport: { width: 1440, height: 950 } });
  const text = ru.rolePermission;
  const choiceIn = (form: Locator) =>
    form
      .locator(".role-permission-field")
      .getByRole("combobox", { name: text.label, exact: true });
  const openForm = async (page: Page) => {
    await open(page, `/?project=${singleId}`, noAgent);
    await page
      .getByRole("button", { name: ru.terminal.single.open, exact: true })
      .click();
    return page.locator(".single-agent-start:visible");
  };

  test("a core that does not know the question leaves the form as it was", async ({
    page,
  }) => {
    const choice = choiceIn(await openForm(page));
    await expect.poll(() => lastQuestion(page)).not.toBeNull();
    await expect(choice).toHaveText(text.asClient);
    await expect(choice).toHaveAccessibleDescription("");
  });

  test("full access has its own words, and the account named is the one asked about", async ({
    page,
  }) => {
    const form = await openForm(page);
    const choice = choiceIn(form);
    await answerNow(page, "does_not_ask");
    await expect(choice).toHaveAccessibleDescription(
      text.clientDoesNotAsk("Claude Code"),
    );
    await choice.click();
    await form.getByRole("option", { name: text.full, exact: true }).click();
    await expect(choice).toHaveAccessibleDescription(
      text.fullNote("Claude Code"),
    );
    await form.locator(".start-account").getByRole("combobox").click();
    await form.getByRole("option").nth(1).click();
    await expect
      .poll(() => lastQuestion(page))
      .toMatchObject({
        client: "claude_code",
        project_id: singleId,
        account_id: mainAccount,
        cwd: { kind: "project" },
      });
  });

  // Event: a Codex role goes on with the permission of its session, so the core cannot tell for the
  // role. A replacement that starts a new session is a start like any other.
  test("a replacement with a new Codex session is not asked about as the old one", async ({
    page,
  }) => {
    await open(
      page,
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
      stoppedCodex,
    );
    const header = page.locator(".project-terminals .role-tab-header");
    await header
      .getByRole("button", { name: ru.terminal.role.more, exact: true })
      .click();
    await page
      .getByRole("button", { name: ru.handover.menu, exact: true })
      .click();
    const form = header.getByRole("form", { name: ru.handover.title });
    const asked = {
      client: "codex",
      project_id: teamId,
      account_id: keyAccount,
    };
    await form
      .getByRole("radio", { name: ru.handover.resume, exact: true })
      .check();
    await expect
      .poll(() => lastQuestion(page))
      .toEqual({ ...asked, role_id: workerRole });
    await form
      .getByRole("radio", { name: ru.handover.fresh, exact: true })
      .check();
    await expect
      .poll(() => lastQuestion(page))
      .toEqual({ ...asked, cwd: { kind: "project" } });
  });

  // Event: on a phone the menu opens above its button, and the answer comes a moment later. A menu
  // that grew then put «Удалить роль» under the finger that had just opened it.
  test("an answer in the role's open menu moves none of its rows", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(
      page,
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
      {},
    );
    await answerWith(page, OP, { prompts: "does_not_ask" });
    await holdAnswers(page, OP);
    const name = ru.terminal.role.more;
    const header = page.locator(".project-terminals .role-tab-header");
    const more = header.getByRole("button", { name, exact: true });
    await more.click();
    const menu = header.getByRole("group", { name, exact: true });
    const row = menu.getByRole("button", { name: text.label, exact: true });
    await answerIsLate(page);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await expect(row).toHaveAccessibleDescription(text.asClient);
    const places = () =>
      menu.getByRole("button").evaluateAll((buttons) =>
        buttons.map((button) => {
          const { top, bottom } = button.getBoundingClientRect();
          return [Math.round(top), Math.round(bottom)];
        }),
      );
    const before = await places();
    await releaseAnswers(page);
    for (const prompts of [...said, "asks"] as const) {
      await answerNow(page, prompts);
      const line = {
        does_not_ask: text.clientDoesNotAsk("Claude Code"),
        reviews: text.clientReviews("Claude Code"),
        unknown: text.clientUnknown("Claude Code"),
        asks: undefined,
      }[prompts];
      await expect(row).toHaveAccessibleDescription(
        line ? `${text.asClient}. ${line}` : text.asClient,
      );
      expect(await places()).toEqual(before);
    }
    const [button, panel] = await Promise.all([
      more.boundingBox(),
      menu.boundingBox(),
    ]);
    if (!button || !panel) throw new Error("No menu or its button");
    expect(
      panel.y + panel.height <= button.y || panel.y >= button.y + button.height,
    ).toBe(true);

    // Closed, the settings change, opened again: the old line is not said while the core reads.
    await answerNow(page, "reviews");
    await expect(row).toHaveAccessibleDescription(
      `${text.asClient}. ${text.clientReviews("Claude Code")}`,
    );
    await more.click();
    await expect(menu).toBeHidden();
    await answerWith(page, OP, { prompts: "does_not_ask" });
    await holdAnswers(page, OP);
    await more.click();
    await answerIsLate(page);
    await expect(row).toHaveAccessibleDescription(text.asClient);
    await releaseAnswers(page);
    await expect(row).toHaveAccessibleDescription(
      `${text.asClient}. ${text.clientDoesNotAsk("Claude Code")}`,
    );
  });

  // Event: the core reads the client's version for the first time while the person presses.
  test("an answer during a press does not move the button away", async ({
    page,
  }) => {
    const form = await openForm(page);
    const choice = choiceIn(form);
    await expect(choice).toHaveAccessibleDescription("");
    await holdAnswers(page, OP);
    await answerNow(page, "does_not_ask");
    await answerIsLate(page);
    const moved = await pressThroughAnswer(
      page,
      form.getByRole("button", { name: "Запустить Claude Code", exact: true }),
      () => expect(choice).toHaveAccessibleDescription(""),
    );
    expect(moved).toBeLessThan(1);
  });
});
