// ADE-452: a press on a desktop notice reaches the open window as the address
// of a row. The page here is the window's own, with a bridge in place of
// Tauri; the press itself is the core's part (ade-platform's notices.rs).
import { expect, test, type Locator, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  agentTerminal,
  controlRequests,
  keyAccount,
  publishTerminal,
  teamId,
  terminals,
  waitingCore,
  workerTerminal,
} from "./support/control-core";
import {
  approvalsWait,
  everythingWaits,
  newProposal,
  newQuestion,
  oldQuestion,
  readyTask,
  nothingWaits,
} from "./support/waiting-core";
import type { Common_Sprint } from "../src/ipc/wire.generated";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";

const row = (page: Page, id: string) => page.locator(`[data-waiting="${id}"]`);
const opener = (page: Page, id: string) =>
  row(page, id).getByRole("button").first();

/** The shared core has no sprints: its refusal of the list becomes this list. */
const addSprints = (page: Page, sprints: Common_Sprint[]) =>
  page.addInitScript((sprints) => {
    type Deliver = (message: unknown) => void;
    const bridge = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          transformCallback(callback: Deliver): number;
          invoke(command: string, args: unknown): Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const { transformCallback, invoke } = bridge;
    const asked = new Set<number>();
    const read = (bytes: Uint8Array) =>
      JSON.parse(new TextDecoder().decode(bytes.subarray(1))) as {
        t: string;
        id: number;
        ev: number;
        op?: string;
      };
    bridge.transformCallback = (callback) =>
      transformCallback((sent) => {
        const { index, message } = sent as { index: number; message: unknown };
        if (!(message instanceof Uint8Array) || message[0] !== 0)
          return callback(sent);
        const { t, id, ev } = read(message);
        if (t !== "res" || !asked.delete(id)) return callback(sent);
        const body = new TextEncoder().encode(
          JSON.stringify({
            t,
            id,
            ev,
            ok: true,
            result: { sprints, next_before: null },
          }),
        );
        const answer = new Uint8Array(body.length + 1);
        answer.set(body, 1);
        callback({ index, message: answer });
      });
    bridge.invoke = (command, args) => {
      if (command === "core_send") {
        const { id, op } = read(args as Uint8Array);
        if (op === "sprint.list") asked.add(id);
      }
      return invoke(command, args);
    };
  }, sprints);

/** Opens the window at `url` and keeps the channel it listens on. */
async function open(
  page: Page,
  setup: ReturnType<typeof everythingWaits>,
  url: string,
  sprints?: Common_Sprint[],
  { width = 1440, language = "ru" } = {},
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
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
  if (sprints) await addSprints(page, sprints);
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page.waitForFunction(() => "ADE_PRESS" in window);
}

const pressAddress = (page: Page, address: string) =>
  page.evaluate(
    (address) =>
      (window as unknown as { ADE_PRESS(address: string): void }).ADE_PRESS(
        address,
      ),
    address,
  );
/** `wait` names the one wait of an agent's tab that the notice was about. */
const press = (page: Page, id: string, wait?: string) =>
  pressAddress(
    page,
    `?section=overview&waiting=${id}${wait ? `&wait=${encodeURIComponent(wait)}` : ""}`,
  );
/** The core's id of the agent's request (docs/contracts/waiting.md). */
const request = (number: number) => `permission:1:request-${String(number)}`;

for (const settingsOpen of [false, true]) {
  test(`a rejected-key notice opens and focuses the account key with settings ${settingsOpen ? "open" : "closed"}`, async ({
    page,
  }) => {
    const fixture = accounts.find(({ id }) => id === keyAccount)!;
    const account = {
      ...fixture,
      key: {
        state: "stored",
        added_at: fixture.created_at,
        checked_at: fixture.updated_at,
      },
    } as const;
    const setup = { ...everythingWaits(), accounts: [account] };
    await open(
      page,
      setup,
      settingsOpen
        ? "/?section=settings&settings=accounts"
        : "/?section=overview",
    );
    const details = page.getByRole("button", {
      name: `Подробнее: ${account.label}`,
    });
    const key = page.getByRole("region", { name: "Ключ", exact: true });
    if (settingsOpen) await expect(details).toBeVisible();
    await expect(key).toHaveCount(0);

    await pressAddress(
      page,
      `?section=settings&settings=accounts&account_key=${keyAccount}`,
    );

    await expect(details).toHaveAttribute("aria-expanded", "true");
    await expect(key).toBeFocused();
  });
}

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

test("a person's name not added yet is there again after a press", async ({
  page,
}) => {
  await open(page, everythingWaits(), `/?project=${teamId}&tab=tasks`);
  const create = page.getByRole("button", { name: "Новая задача" });
  const person = page.getByRole("textbox", { name: "Имя", exact: true });
  await create.click();
  // Nothing else is typed: the name alone keeps the form.
  await person.fill("Бухгалтер");
  await press(page, newQuestion);
  await expect(opener(page, newQuestion)).toBeFocused();
  await page.goBack();
  await create.click();
  await expect(person).toHaveValue("Бухгалтер");
});

test("a kept task takes the sprint it is opened in, unless one was chosen", async ({
  page,
}) => {
  const sprint = (id: string, name: string): Common_Sprint => ({
    id,
    project_id: teamId,
    state: "planned",
    name,
    start_date: "2026-12-24",
    end_date: "2027-01-05",
    goal: "",
  });
  await open(page, everythingWaits(), `/?project=${teamId}&tab=tasks`, [
    sprint("01a254bc-f780-7008-8008-000000000001", "Возвраты"),
    sprint("01a254bc-f780-7008-8008-000000000002", "Квитанции"),
  ]);
  const create = page.getByRole("button", { name: "Новая задача" });
  const title = page.getByRole("textbox", { name: "Название" });
  // The board's list of sprints, and the form's own field.
  const picker = page.getByRole("combobox", { name: "Спринт", exact: true });
  const choose = async (name: string) => {
    await picker.click();
    await page.getByRole("option", { name, exact: true }).click();
    await expect(picker).toContainText(name);
  };
  const leave = async () => {
    await press(page, newQuestion);
    await expect(opener(page, newQuestion)).toBeFocused();
    await page.goBack();
    await expect(create).toBeVisible();
  };
  await choose("Возвраты");
  await create.click();
  await expect(picker).toContainText("Возвраты");
  await title.fill("Проверить текст квитанции");
  await leave();
  await choose("Квитанции");
  await create.click();
  await expect(title).toHaveValue("Проверить текст квитанции");
  await expect(picker).toContainText("Квитанции");
  // Now the owner's own choice, which the board's sprint does not replace.
  await choose("Возвраты");
  await leave();
  await choose("Квитанции");
  await create.click();
  await expect(title).toHaveValue("Проверить текст квитанции");
  await expect(picker).toContainText("Возвраты");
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

test(
  "the list stays as it is when the row is already answered",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    // From a project's page, where a press that is ignored opens no list.
    await open(page, everythingWaits(), `/?project=${teamId}`);
    const count = page.locator(".workspace > .sections .section-count");
    await expect(count).toContainText("9");
    await waitingCore(page, "answer", newQuestion);
    await expect(count).toContainText("8");
    await press(page, newQuestion);
    // Eight of the fixture's nine rows are left, and none of them is opened.
    const rows = page.locator(".waiting-page [data-waiting]");
    await expect(rows).toHaveCount(8);
    await expect(row(page, newQuestion)).toHaveCount(0);
    await expect(rows.locator('[aria-expanded="true"]')).toHaveCount(0);
    await expect(page.locator('.waiting-page [role="alert"]')).toHaveCount(0);
  },
);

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

test("a window started on a late row leaves the focus to the owner's typing", async ({
  page,
}) => {
  const setup = everythingWaits();
  setup.waiting.failing = [`mail.list:${teamId}`];
  await open(page, setup, `/?section=overview&waiting=${newQuestion}`);
  const questions = page.locator('.waiting-kind[data-kind="questions"]');
  const retry = questions.getByRole("button", {
    name: "Повторить",
    exact: true,
  });
  await expect(retry).toBeVisible();
  await opener(page, oldQuestion).click();
  const reply = row(page, oldQuestion).getByRole("textbox");
  await reply.pressSequentially("Печать");
  await waitingCore(page, "recover");
  // Without a pointer: the owner is still in the field as the row comes.
  await retry.dispatchEvent("click");
  await expect(opener(page, newQuestion)).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await expect(reply).toBeFocused();
  await expect(reply).toHaveValue("Печать");
});

/** The page's lines about its notice channel, and the errors nothing caught. */
function watchFailures(page: Page) {
  const lines: string[] = [];
  const uncaught: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error" && message.text().includes("notice channel"))
      lines.push(message.text());
  });
  page.on("pageerror", (error) => uncaught.push(error.message));
  return { lines, uncaught };
}

/** Chooses an editor in the project's header and opens the project in it. */
async function openInIde(page: Page) {
  await page.locator(".project-head-ide").click();
  const dialog = page.locator(".editor-dialog");
  await dialog.getByRole("combobox").click();
  await dialog.getByRole("option", { name: "Visual Studio Code" }).click();
  await dialog.getByRole("button", { name: "Открыть в IDE" }).click();
  await expect(dialog).toHaveCount(0);
}

const windowCalls = (page: Page) =>
  page.evaluate(() => (window as unknown as { ADE_CALLS: string[] }).ADE_CALLS);

test(
  "a refused notice channel leaves the window working and one line in the log",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { lines, uncaught } = watchFailures(page);
    await page.setViewportSize({ width: 1440, height: 900 });
    await addControlCore(page, {
      available: true,
      sessions: [],
      consents: [],
      ...everythingWaits(),
    });
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "ru");
      const calls: string[] = [];
      Object.assign(window, {
        ADE_CALLS: calls,
        __ADE_DESKTOP__: {
          locale: "ru-RU",
          ownFrame: true,
          editorSupported: true,
        },
      });
      const bridge = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke(command: string, args: unknown): Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const { invoke } = bridge;
      bridge.invoke = async (command, args) => {
        if (command === "window_watch_opens")
          throw new Error("refused by the fixture");
        if (command === "window_maximized") return false;
        if (command === "editor_options")
          return [{ id: "code", label: "Visual Studio Code" }];
        if (command === "open_editor")
          calls.push(`editor ${(args as { id: string }).id}`);
        if (command === "window_action")
          calls.push(`window ${(args as { action: string }).action}`);
        return invoke(command, args);
      };
    });
    await page.goto(`/?project=${teamId}`);
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    await expect.poll(() => lines.length).toBe(1);
    await openInIde(page);
    await page
      .locator(".window-controls")
      .getByRole("button", { name: "Свернуть", exact: true })
      .click();
    await expect
      .poll(() => windowCalls(page))
      .toEqual(["editor code", "window minimize"]);
    // The core's own channel still works: the list is there and a row opens.
    await page
      .locator(".workspace > .sections")
      .getByRole("link", { name: "Обзор", exact: true })
      .click();
    await opener(page, newQuestion).click();
    await expect(opener(page, newQuestion)).toHaveAttribute(
      "aria-expanded",
      "true",
    );
    expect(lines).toHaveLength(1);
    expect(uncaught).toEqual([]);
  },
);

test(
  "a notice channel that cannot be made leaves the window working and one line in the log",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const { lines, uncaught } = watchFailures(page);
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "ru");
      const calls: string[] = [];
      // No `transformCallback`: `new Channel` throws.
      Object.assign(window, {
        ADE_CALLS: calls,
        isTauri: true,
        __ADE_DESKTOP__: {
          locale: "ru-RU",
          ownFrame: true,
          editorSupported: true,
        },
        __TAURI_INTERNALS__: {
          async invoke(command: string, args: { id: string }) {
            if (command === "editor_options")
              return [{ id: "code", label: "Visual Studio Code" }];
            if (command === "open_editor") calls.push(`editor ${args.id}`);
            if (command === "window_maximized") return false;
            return null;
          },
        },
      });
    });
    await page.goto("/?data=demo&project=demo-lotos&tab=overview");
    await openInIde(page);
    await expect.poll(() => windowCalls(page)).toEqual(["editor code"]);
    expect(lines).toHaveLength(1);
    expect(uncaught).toEqual([]);
  },
);

const historyLength = (page: Page) => page.evaluate(() => history.length);
const marks = (page: Page) => page.locator("[data-from-notice]");

for (const width of [390, 1440]) {
  // What no width changes runs at one width.
  if (width === 390)
    test(`Back from a pressed notice returns to where the app stood, ${String(width)}`, async ({
      page,
    }) => {
      const url = `/?project=${teamId}&tab=tasks`;
      await open(page, everythingWaits(), url, undefined, { width });
      const before = { url: page.url(), length: await historyLength(page) };
      await press(page, newQuestion);
      await expect(opener(page, newQuestion)).toBeFocused();
      const list = page.url();
      expect(await historyLength(page)).toBe(before.length + 1);
      // On from the list to a task: one more step, and one Back to the list.
      await opener(page, readyTask).click();
      await expect(page.locator(".project-page")).toBeVisible();
      expect(await historyLength(page)).toBe(before.length + 2);
      await page.goBack();
      await expect(opener(page, readyTask)).toBeFocused();
      expect(page.url()).toBe(list);
      await page.goBack();
      await expect(page.locator(".project-page")).toBeVisible();
      expect(page.url()).toBe(before.url);
      await page.goForward();
      await expect(row(page, newQuestion)).toBeVisible();
      expect(page.url()).toBe(list);
      expect(await historyLength(page)).toBe(before.length + 2);
    });

  for (const [language, words] of [
    ["ru", "Из уведомления"],
    ["en", "From the notification"],
  ] as const)
    test(`the row a notice opened is marked among open ones, ${language}-${String(width)}`, async ({
      page,
    }, info) => {
      await open(page, everythingWaits(), "/?section=overview", undefined, {
        width,
        language,
      });
      await opener(page, oldQuestion).click();
      await expect(marks(page)).toHaveCount(0);
      await press(page, newQuestion);
      await expect(opener(page, newQuestion)).toBeFocused();
      await expect(marks(page)).toHaveCount(1);
      await expect(row(page, newQuestion)).toHaveAttribute(
        "data-from-notice",
        "",
      );
      // Said in words, also to a screen reader.
      await expect(opener(page, newQuestion)).toContainText(words);
      await expect(opener(page, oldQuestion)).toHaveAttribute(
        "aria-expanded",
        "true",
      );
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(
          `ade-479-marked-row-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
        fullPage: true,
      });
    });
}

test("the mark stays while the owner answers in the row, and goes when they go on", async ({
  page,
}) => {
  await open(page, everythingWaits(), "/?section=overview");
  await opener(page, oldQuestion).click();
  await press(page, newQuestion);
  await expect(marks(page)).toHaveCount(1);
  const reply = row(page, newQuestion).getByRole("textbox");
  await reply.click();
  await reply.pressSequentially("14 дней");
  await expect(marks(page)).toHaveCount(1);
  // A press on another row, and what is pressed does not move from under it.
  await row(page, oldQuestion).getByRole("textbox").click();
  await expect(row(page, oldQuestion).getByRole("textbox")).toBeFocused();
  await expect(marks(page)).toHaveCount(0);
  // The keyboard out of the row.
  await press(page, newQuestion);
  await expect(opener(page, newQuestion)).toBeFocused();
  await expect(marks(page)).toHaveCount(1);
  await page.keyboard.press("Shift+Tab");
  await expect(marks(page)).toHaveCount(0);
  // The next notice takes the mark over.
  await press(page, newQuestion);
  await press(page, newProposal);
  await expect(marks(page)).toHaveCount(1);
  await expect(row(page, newProposal)).toHaveAttribute("data-from-notice", "");
  // Another page and back.
  await opener(page, readyTask).click();
  await expect(page.locator(".project-page")).toBeVisible();
  await page.goBack();
  await expect(row(page, newProposal)).toBeVisible();
  await expect(marks(page)).toHaveCount(0);
});

test("an approval that a notice opened has the mark too", async ({ page }) => {
  const setup = approvalsWait(3);
  const id = setup.approvals[1]!.id;
  await open(page, setup, "/?section=overview");
  await press(page, id);
  await expect(opener(page, id)).toBeFocused();
  await expect(marks(page)).toHaveCount(1);
  await expect(opener(page, id)).toContainText("Из уведомления");
});

test(
  "the mark goes with its request, not with a list still being read",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    const setup = everythingWaits();
    const terminal = setup.waiting.terminals.find(
      ({ id }) => id === agentTerminal,
    )!;
    const asks = (state_since: string) => ({
      ...terminal,
      agent: { ...terminal.agent!, state_since },
    });
    // A window started on the notice has the mark before its lists are read.
    await open(
      page,
      setup,
      `/?section=overview&waiting=${agentTerminal}&wait=${request(1)}`,
    );
    const asked = row(page, agentTerminal);
    const command = asked.locator(".managed-approval pre");
    await expect(command).toContainText("npm run build");
    await expect(page.locator('.waiting-page[aria-busy="true"]')).toHaveCount(
      0,
    );
    await expect(asked).toHaveAttribute("data-from-notice", "");

    // The next request takes the place of the one answered elsewhere.
    await waitingCore(page, "next", agentTerminal);
    await expect(command).toContainText("npm test");
    await expect(marks(page)).toHaveCount(0);

    // Its own notice marks it; it goes, and the agent asks again later.
    await press(page, agentTerminal, request(2));
    await expect(asked).toHaveAttribute("data-from-notice", "");
    await waitingCore(page, "answer", agentTerminal);
    await expect(asked).toHaveCount(0);
    await waitingCore(page, "next", agentTerminal);
    await publishTerminal(page, asks(new Date().toISOString()));
    await expect(asked).toBeVisible();
    await expect(marks(page)).toHaveCount(0);
  },
);

test("a notice pressed late does not mark the agent's next request", async ({
  page,
}) => {
  await open(page, everythingWaits(), "/?section=overview");
  const asked = row(page, agentTerminal);
  // The row is open already, and its first request is answered elsewhere.
  await opener(page, agentTerminal).click();
  await waitingCore(page, "next", agentTerminal);
  await expect(asked.locator(".managed-approval pre")).toContainText(
    "npm test",
  );
  await press(page, agentTerminal, request(1));
  await expect(opener(page, agentTerminal)).toBeFocused();
  await expect(marks(page)).toHaveCount(0);
  await press(page, agentTerminal, request(2));
  await expect(asked).toHaveAttribute("data-from-notice", "");
  await waitingCore(page, "next", agentTerminal);
  await expect(marks(page)).toHaveCount(0);
});

test("a notice marks the request or the refused move of one tab, not both", async ({
  page,
}) => {
  const setup = everythingWaits();
  const worker = setup.waiting.terminals.find(
    ({ id }) => id === workerTerminal,
  )!;
  const agent = worker.agent!;
  worker.agent = { ...agent, state: "waiting_approval" };
  await open(page, setup, "/?section=overview");
  await expect(row(page, workerTerminal)).toHaveCount(2);
  const [asks, move] = ["permissions", "moves"].map((kind) =>
    page.locator(`[data-kind="${kind}"] [data-waiting="${workerTerminal}"]`),
  ) as [Locator, Locator];
  await press(page, workerTerminal, worker.account_move_blocked!.block_id);
  await expect(move.getByRole("button")).toBeFocused();
  await expect(move).toHaveAttribute("data-from-notice", "");
  await expect(marks(page)).toHaveCount(1);
  await press(page, workerTerminal, `permission:1:${agent.state_since}`);
  await expect(asks.getByRole("button")).toBeFocused();
  await expect(asks).toHaveAttribute("data-from-notice", "");
  await expect(marks(page)).toHaveCount(1);
});

test("the notice of a finished turn opens its tab, and Back returns, 390", async ({
  page,
}) => {
  await open(page, everythingWaits(), "/?section=overview", undefined, {
    width: 390,
  });
  await expect(row(page, newQuestion)).toBeVisible();
  const before = { url: page.url(), length: await historyLength(page) };
  await pressAddress(
    page,
    `?project=${teamId}&tab=worktree&terminal=${workerTerminal}`,
  );
  await expect(
    page.locator('.terminal-tab[aria-selected="true"]'),
  ).toHaveAttribute("data-terminal", workerTerminal);
  expect(await historyLength(page)).toBe(before.length + 1);
  await page.goBack();
  await expect(row(page, newQuestion)).toBeVisible();
  expect(page.url()).toBe(before.url);
});

for (const width of [390, 1200] as const)
  for (const language of ["ru", "en"] as const)
    test(`ADE-996 undated limit row, tab and notice at ${width} ${language}`, async ({
      page,
    }, info) => {
      const source = terminals.find(
        (terminal) => terminal.id === workerTerminal,
      )!;
      const agent = source.agent!;
      const since = new Date().toISOString();
      const pending = {
        ...source,
        generation: source.generation + 1,
        unread_mail: true,
        unread_mail_count: 1,
        agent: {
          ...agent,
          session_mode: "resume" as const,
          state: "at_limit" as const,
          state_since: since,
        },
        waits: { id: "limit_dispatch:1:1000", reason: "limit" as const, since },
      };
      const handedOff = {
        ...pending,
        waits: { ...pending.waits, id: "limit_undated:1:1000" },
      };
      const readerless = {
        ...handedOff,
        waits: { ...handedOff.waits, id: "limit_undated:manual:1:1000" },
      };
      const other = terminals.find(
        (terminal) => terminal.id === agentTerminal,
      )!;
      const otherWaiting = {
        ...other,
        agent: {
          ...other.agent!,
          state: "at_limit" as const,
          state_since: since,
        },
        waits: { ...handedOff.waits, id: "limit_undated:1:1001" },
      };
      const context = everythingWaits().waiting;
      const setup = nothingWaits();
      setup.waiting.terminals = [pending, other];
      setup.waiting.tasks = context.tasks.filter(({ id }) => id === readyTask);
      setup.waiting.checks = { [readyTask]: context.checks[readyTask]! };
      setup.waiting.thread = [
        {
          ...context.questions[0]!,
          from: { kind: "owner" },
          to: { kind: "role", role_id: agent.role_id },
          task_id: readyTask,
          kind: "note",
          text:
            language === "ru" ? "Проверьте результат." : "Check the result.",
          delivery: { ...context.questions[0]!.delivery, reach: "waiting" },
        },
      ];
      await open(page, setup, "/?section=overview", undefined, {
        width,
        language,
      });
      await expect(row(page, workerTerminal)).toHaveCount(0);

      const tabLine =
        language === "ru"
          ? "1 письмо ждёт: лимит аккаунта кончился, когда сбросится, неизвестно. adehq проверяет сам."
          : "1 letter is waiting: the account has reached its limit and the reset time is unknown. adehq keeps checking.";
      const readerlessTabLine =
        language === "ru"
          ? "1 письмо ждёт: лимит аккаунта кончился, когда сбросится, неизвестно. Продолжите в этой вкладке сами."
          : "1 letter is waiting: the account has reached its limit and the reset time is unknown. Continue in this tab yourself.";
      const rowLine =
        language === "ru"
          ? "Лимит Claude Code исчерпан, время сброса неизвестно. Письма ждут, adehq проверяет сам. Можно продолжить и раньше, во вкладке агента."
          : "The Claude Code limit is used up and its reset time is unknown. Letters are waiting, and adehq keeps checking. You can also go on earlier, in the agent's tab.";
      const readerlessLine =
        language === "ru"
          ? "Лимит Claude Code исчерпан, время сброса неизвестно. Письма ждут. Продолжите сами, во вкладке агента."
          : "The Claude Code limit is used up and its reset time is unknown. Letters are waiting. Go on yourself, in the agent's tab.";
      const senderLine =
        language === "ru"
          ? "Письмо ждёт: агент на лимите Claude Code, время сброса неизвестно."
          : "The letter is waiting: the agent is at its Claude Code limit and the reset time is unknown.";
      const copy = language === "ru" ? ru : en;
      const action = copy.overview.waiting.openTerminal;
      const terminalPanel = page.getByRole("tabpanel", {
        name: language === "ru" ? "Терминалы" : "Terminals",
        exact: true,
      });
      const undatedNote = terminalPanel.getByText(tabLine, { exact: true });
      const address = `?project=${teamId}&tab=worktree&terminal=${workerTerminal}`;
      await pressAddress(page, address);
      await expect(undatedNote).toBeVisible();
      const frame = (kind: string) =>
        shot(page, {
          path: info.outputPath(`ade-996-${kind}-${language}-${width}.png`),
          animations: "disabled",
        });
      await frame("manual-start-held-mail");

      await page.goBack();
      await publishTerminal(page, handedOff);
      await expect(
        row(page, workerTerminal).getByText(`${rowLine} · ${action}`, {
          exact: true,
        }),
      ).toBeVisible();
      await frame("row");
      await pressAddress(page, address);
      await expect(
        page.locator('.terminal-tab[aria-selected="true"]'),
      ).toHaveAttribute("data-terminal", workerTerminal);
      await expect(undatedNote).toBeVisible();
      await frame("tab-with-reader");

      await page.goBack();
      await publishTerminal(page, readerless);
      await expect(
        row(page, workerTerminal).getByText(`${readerlessLine} · ${action}`, {
          exact: true,
        }),
      ).toBeVisible();
      await frame("readerless-row");
      await pressAddress(page, address);
      await expect(
        terminalPanel.getByText(readerlessTabLine, { exact: true }),
      ).toBeVisible();
      await frame("tab-without-reader");

      await page.goBack();
      await publishTerminal(page, handedOff);
      await publishTerminal(page, otherWaiting);
      const many = language === "ru" ? "Агенты ждут: 2" : "Agents waiting: 2";
      await expect(page.getByText(many, { exact: true })).toHaveCount(1);
      await expect(page.getByText(many, { exact: true })).toBeVisible();
      await expect(
        page.getByText(`${rowLine} · ${action}`, { exact: true }),
      ).toBeVisible();
      await frame("account-group");

      await expect(opener(page, readyTask)).toBeVisible();
      await opener(page, readyTask).click();
      const thread = page.getByRole("region", {
        name: copy.team.task.messages,
        exact: true,
      });
      if (width === 390) await thread.getByRole("button").click();
      const sender = thread.getByText(senderLine, { exact: true });
      await expect(sender).toBeVisible();
      await sender.scrollIntoViewIfNeeded();
      await frame("sender-thread");

      const reset = new Date(Date.now() + 60 * 60_000).toISOString();
      const dated = {
        ...pending,
        agent: {
          ...pending.agent,
          limit: {
            kind: "usage_limit" as const,
            source: "forwarder" as const,
            resets_at: reset,
          },
        },
      };
      await publishTerminal(page, dated);
      await expect(
        thread.getByText(
          copy.waiting.undatedLimit.sender("Claude Code", reset),
          {
            exact: true,
          },
        ),
      ).toBeVisible();
      await expect(sender).toHaveCount(0);
      await pressAddress(page, address);
      const limitLine = copy.terminal.role.limitLine;
      const resetWords = limitLine(null, reset).slice(
        limitLine(null, null).length - 1,
      );
      await expect(
        terminalPanel
          .getByText(copy.waiting.undatedLimit.lettersWaiting, { exact: false })
          .filter({ hasText: resetWords }),
      ).toBeVisible();
      await expect(undatedNote).toHaveCount(0);
    });

for (const width of [390, 1440]) {
  for (const language of ["en", "ru"] as const) {
    test(
      `ADE-1127 the tab counts two letters held at an undated limit, ${language} at ${width}px`,
      { tag: "@webkit" },
      async ({ browser, baseURL }, info) => {
        for (const manual of [false, true]) {
          const kind = manual ? "manual" : "reader";
          await test.step(`${kind}, ${language} at ${width}px`, async () => {
            const page = await browser.newPage({
              baseURL,
              colorScheme: "dark",
            });
            try {
              const source = terminals.find(
                (terminal) => terminal.id === workerTerminal,
              )!;
              const since = new Date().toISOString();
              const held = {
                ...source,
                generation: source.generation + 1,
                unread_mail: true,
                unread_mail_count: 2,
                agent: {
                  ...source.agent!,
                  session_mode: "resume" as const,
                  state: "at_limit" as const,
                  state_since: since,
                },
                waits: {
                  id: manual
                    ? "limit_dispatch:manual:1:1000"
                    : "limit_dispatch:1:1000",
                  reason: "limit" as const,
                  since,
                },
              };
              const setup = nothingWaits();
              setup.waiting.terminals = [held];
              const address = `/?project=${teamId}&tab=worktree&terminal=${workerTerminal}`;
              await open(page, setup, address, undefined, { width, language });
              const note = page
                .getByRole("tabpanel", {
                  name: language === "ru" ? "Терминалы" : "Terminals",
                  exact: true,
                })
                .locator(".role-tab-limit > p");
              await expect(note).toBeVisible();
              await shot(page, {
                path: info.outputPath(
                  `ade-1127-held-${kind}-${language}-${width}.png`,
                ),
                animations: "disabled",
              });
              const expected =
                language === "ru"
                  ? `2 письма ждут: лимит аккаунта кончился, когда сбросится, неизвестно. ${manual ? "Продолжите в этой вкладке сами." : "adehq проверяет сам."}`
                  : `2 letters are waiting: the account has reached its limit and the reset time is unknown. ${manual ? "Continue in this tab yourself." : "adehq keeps checking."}`;
              expect.soft(await note.innerText()).toBe(expected);
            } finally {
              await page.close();
            }
          });
        }
      },
    );
  }
}
