import { expect, test, type Page } from "@playwright/test";
import type {
  Common_TaskMail,
  Common_TaskNotice,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { ru } from "../src/i18n/ru";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  controlRequests,
  leadRole,
  mainAccount,
  roles,
  teamId,
  terminals,
  waitingCore,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import {
  everythingWaits,
  pendingTask,
  readyTask,
} from "./support/waiting-core";

const mailbox = (role_id: string) => ({ kind: "role", role_id }) as const;
const mailId = (n: number) =>
  "01a254bc-f780-7041-8041-" + String(n).padStart(12, "0");
const leadTerminal = "01a254bc-f780-7002-8002-5eed00001147";
const engineer = "Разработчик поиска, архива и резервных копий";
const reviewer = "Ревьюер поиска, архива и резервных копий";
const coordinator = "Координатор поиска, архива и резервных копий";
const reviewRole = "01a254bc-f780-7003-8003-5eed00001147";

const sent = "Проверил поиск по архиву. Дубликатов больше нет.";
const previous = "Приложил результаты проверки поиска.";
const otherRole = "Это письмо адресовано координатору.";
const missingTask = "Задача отсутствует, но письмо сохранилось.";
const notice: Common_TaskNotice = {
  event: "verdict",
  result: "approve",
  assignment_id: null,
  receipt_id: null,
  n: null,
};

function letter(n: number, fields: Partial<Common_TaskMail>): Common_TaskMail {
  return {
    id: mailId(n),
    project_id: teamId,
    origin: { installation_id: mailId(1) },
    task_id: readyTask,
    kind: "note",
    notice: null,
    from: mailbox(reviewRole),
    to: mailbox(workerRole),
    text: sent,
    sent_at: ago(120 - n),
    reply_to: null,
    delivery: {
      state: "delivered",
      reach: "on_read",
      deliveries: 1,
      delivered_at: ago(118 - n),
      acked_at: null,
      failed: null,
      nudge: null,
    },
    ...fields,
  };
}

function review(n: number, task_id: string): Common_TaskMail {
  const item = letter(n, {
    kind: "notice",
    from: { kind: "core" },
    notice,
    task_id,
    text: "Review event text should not be interpreted or copied.",
  });
  return {
    ...item,
    delivery: { ...item.delivery, state: "queued", delivered_at: null },
  };
}

async function open(
  page: Page,
  { holdOlder = false, onlyWorker = false } = {},
) {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const source = terminals.find((item) => item.id === workerTerminal)!;
  const stopped: Common_Terminal = {
    ...source,
    state: "exited",
    title: engineer,
    title_user: engineer,
    unread_mail: true,
    unread_mail_count: 2,
    agent: { ...source.agent!, state: "ended" },
    exit: {
      reason: "closed",
      at: ago(4),
      forced: false,
      status: { kind: "unix_code", code: 0 },
    },
  };
  const lead = {
    ...stopped,
    id: leadTerminal,
    title: coordinator,
    title_user: coordinator,
    agent: { ...stopped.agent!, role_id: leadRole },
  };
  const scene = everythingWaits().waiting;
  const queued = review(102, readyTask);
  const failed = letter(99, { task_id: mailId(400), text: missingTask });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    unreadWait: "unread_wait_routing",
    launches: ["started"],
    limits: {
      [mainAccount]: {
        source: "claude_usage_command",
        read_at: ago(1),
        verdict: "room",
        windows: [
          {
            name: "seven_day",
            window_minutes: 10080,
            used_percent: 25,
            resets_at: null,
            reached: false,
          },
        ],
      },
    },
    roles: [
      ...roles.map((role) =>
        role.id === leadRole
          ? {
              ...role,
              title: coordinator,
              state: "ended" as const,
              terminal_id: leadTerminal,
            }
          : role.id === workerRole
            ? { ...role, title: engineer, state: "ended" as const }
            : role,
      ),
      {
        ...roles.find((role) => role.id === leadRole)!,
        id: reviewRole,
        key: "archive-review",
        title: reviewer,
        control: undefined,
      },
    ].filter(
      (role) =>
        !onlyWorker || role.project_id !== teamId || role.id === workerRole,
    ),
    waiting: {
      ...scene,
      terminals: onlyWorker ? [stopped] : [stopped, lead],
      proposals: [],
      questions: [],
      thread: [
        letter(106, { text: otherRole, to: mailbox(leadRole) }),
        letter(103, {}),
        queued,
        review(101, pendingTask),
        letter(100, {
          from: mailbox(workerRole),
          to: { kind: "owner" },
          text: previous,
          delivery: { ...queued.delivery, reach: "owner" },
        }),
        { ...failed, delivery: { ...failed.delivery, state: "failed" } },
      ],
      roleMail: {
        pageSize: 3,
        ...(holdOlder ? { holdBefore: mailId(101) } : {}),
        updates: [
          {
            ...queued,
            delivery: { ...queued.delivery, state: "acked", acked_at: ago(1) },
          },
        ],
      },
    },
  });
  await page.goto(
    "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
  );
  await expect(page.locator(".terminal-tab.is-active")).toHaveAttribute(
    "data-terminal",
    workerTerminal,
  );
}

const title = ru.terminal.letters.title;
const view = (page: Page) =>
  page.getByRole("region", { name: title, exact: true });
const lettersButton = (page: Page) =>
  page.getByRole("button", { name: title, exact: true });

test("ADE-1147 Letters controls and cards fit the window @webkit", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page);
  for (const width of [390, 1200, 1024, 1440, 800]) {
    await page.setViewportSize({
      width,
      height: width === 390 ? 844 : width === 800 ? 600 : 950,
    });
    await expect(lettersButton(page)).toBeVisible();
    await expect(lettersButton(page)).toHaveAttribute("aria-pressed", "false");
    await expect(page.locator(".unread-mail-mark")).toHaveCount(0);
    await page.evaluate(() => document.fonts.ready);
    await shot(page, {
      path: info.outputPath("ade-1147-ru-terminal-" + width + ".png"),
      animations: "disabled",
    });

    await lettersButton(page).click();
    const groups = page.getByRole("group", {
      name: ru.terminal.dialogue.views,
    });
    const group = groups.filter({ has: lettersButton(page), visible: true });
    await expect(group).toBeVisible();
    await expect(
      group.getByRole("button", { name: "Терминал", exact: true }),
    ).toBeVisible();
    await expect(
      group.getByRole("button", { name: "Диалог", exact: true }),
    ).toBeVisible();
    await expect(lettersButton(page)).toHaveAttribute("aria-pressed", "true");
    await expect(view(page).getByRole("listitem")).toHaveCount(3);
    await expect(view(page).getByText(reviewer, { exact: true })).toBeVisible();
    await expect(view(page).getByText(engineer, { exact: true })).toHaveCount(
      3,
    );
    await expect(view(page).getByText("Ревью PAY-7: одобрено.")).toBeVisible();
    await expect(view(page).getByText("Ревью PAY-8: одобрено.")).toBeVisible();
    await expect(
      view(page).getByRole("button", { name: "Показать предыдущие" }),
    ).toBeVisible();
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    expect(
      await view(page)
        .getByRole("listitem")
        .evaluateAll((cards) =>
          cards.every((card) => card.scrollWidth <= card.clientWidth + 1),
        ),
    ).toBe(true);
    if (width === 390) {
      await expect(view(page).getByText(sent, { exact: true })).toBeInViewport({
        ratio: 1,
      });
      await expect(group).toBeInViewport({ ratio: 1 });
    }
    await shot(page, {
      path: info.outputPath("ade-1147-ru-letters-" + width + ".png"),
      animations: "disabled",
      fullPage: false,
    });
    await group.getByRole("button", { name: "Терминал", exact: true }).click();
    await expect(view(page)).toHaveCount(0);
  }
});

test(
  "ADE-1147 switching to one agent clears the selected Letters view",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, { onlyWorker: true });
    await lettersButton(page).click();
    await expect(view(page).getByText(sent, { exact: true })).toBeVisible();

    await page.getByRole("tab", { name: "Настройки", exact: true }).click();
    const mode = page.getByRole("combobox", { name: "Режим проекта" });
    await mode.click();
    await page.getByRole("option", { name: /^Один агент/ }).click();
    await expect(mode).toContainText("Один агент");
    await expect(
      page.getByRole("tab", { name: "Агенты", exact: true }),
    ).toHaveCount(0);
    await page.getByRole("tab", { name: "Терминалы", exact: true }).click();
    await expect(view(page)).toHaveCount(0);
    await expect(lettersButton(page)).toHaveCount(0);
    await expect(page.locator(".role-view-terminal")).toBeVisible();
  },
);

test(
  "ADE-1147 an Agents row opens its terminal after reading Letters",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 950 });
    await open(page);
    await lettersButton(page).click();
    await expect(view(page).getByText(sent, { exact: true })).toBeVisible();

    await page.getByRole("tab", { name: "Агенты", exact: true }).click();
    await page.locator(`[data-opener="roster:${leadTerminal}"]`).click();
    await expect(page.locator(".terminal-tab.is-active")).toHaveAttribute(
      "data-terminal",
      leadTerminal,
    );
    await expect(view(page)).toHaveCount(0);
    await expect(page.locator(".role-view-terminal")).toBeVisible();
  },
);

test(
  "ADE-1147 the palette can open Dialogue from Letters",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page);
    await lettersButton(page).click();
    await expect(view(page).getByText(sent, { exact: true })).toBeVisible();

    await page
      .getByRole("button", { name: ru.shell.palette.title, exact: true })
      .click();
    const palette = page.locator("dialog.command-palette");
    const label = "Открыть диалог";
    await palette.getByRole("combobox").fill(label);
    const options = palette.getByRole("option", { name: label, exact: true });
    await options.filter({ hasText: engineer }).click();
    await expect(palette).toBeHidden();
    await expect(view(page)).toHaveCount(0);
    await expect(page.locator(".role-view-dialogue")).toBeVisible();
    await expect(page.locator(".role-view-terminal")).toBeHidden();
  },
);

test(
  "ADE-1147 starting the stopped role from Letters shows its terminal",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 950 });
    await open(page);
    await lettersButton(page).click();
    await expect(view(page).getByText(sent, { exact: true })).toBeVisible();

    const header = page.locator(".terminal-head .role-tab-header");
    await header
      .getByRole("button", { name: "Запустить", exact: true })
      .click();
    await expect(header.locator(".role-tab-state")).toHaveAttribute(
      "data-state",
      "waiting_input",
    );
    await expect(view(page)).toHaveCount(0);
    await expect(page.locator(".role-view-terminal")).toBeVisible();
  },
);

test(
  "ADE-1147 Letters page and refresh within the selected role",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 950 });
    await open(page, { holdOlder: true });
    await lettersButton(page).click();
    const panel = view(page);
    const older = panel.getByRole("button", { name: "Показать предыдущие" });
    await expect(panel.getByRole("listitem")).toHaveCount(3);
    const first = panel.getByRole("listitem").first();
    await expect(first.getByText(reviewer, { exact: true })).toBeVisible();
    await expect(first.getByText(engineer, { exact: true })).toBeVisible();
    await expect(first.getByText(sent, { exact: true })).toBeVisible();
    await expect(first.locator("time")).toHaveAttribute("datetime", ago(17));
    await expect(first.getByText("Доставлено", { exact: true })).toBeVisible();
    await expect(panel.getByText("Ждёт агента", { exact: true })).toHaveCount(
      2,
    );
    await expect(panel.getByRole("textbox")).toHaveCount(0);

    const reads = async () =>
      (await controlRequests(page)).filter(({ op }) => op === "mail.list");
    await older.click();
    await expect.poll(reads).toEqual([
      {
        op: "mail.list",
        args: { project_id: teamId, holder: mailbox(workerRole), limit: 30 },
      },
      {
        op: "mail.list",
        args: {
          project_id: teamId,
          holder: mailbox(workerRole),
          limit: 30,
          before: mailId(101),
        },
      },
    ]);
    const tab = (id: string) =>
      page.locator('.terminal-tab[data-terminal="' + id + '"]');
    await tab(leadTerminal).click();
    await expect(panel.getByText(otherRole, { exact: true })).toBeVisible();
    await waitingCore(page, "release");
    await expect(panel.getByRole("listitem")).toHaveCount(1);
    await expect(panel.getByText(sent, { exact: true })).toHaveCount(0);
    await expect(panel.getByText(previous, { exact: true })).toHaveCount(0);

    await tab(workerTerminal).click();
    await expect(panel.getByRole("listitem")).toHaveCount(3);
    await older.click();
    await expect(panel.getByRole("listitem")).toHaveCount(5);
    await expect(older).toHaveCount(0);
    const outgoing = panel.getByRole("listitem").filter({ hasText: previous });
    await expect(outgoing.getByText(engineer, { exact: true })).toBeVisible();
    await expect(
      outgoing.getByText(ru.team.owner, { exact: true }),
    ).toBeVisible();
    await expect(
      outgoing.getByText(ru.team.task.delivery.queued.owner, { exact: true }),
    ).toBeVisible();
    const failed = panel.getByRole("listitem").filter({ hasText: missingTask });
    await expect(
      failed.getByText("Не доставлено", { exact: true }),
    ).toBeVisible();
    await expect(failed.getByRole("button")).toHaveCount(0);

    const review = panel
      .getByRole("listitem")
      .filter({ hasText: "Ревью PAY-7: одобрено." });
    await waitingCore(page, "mail", mailId(102));
    await expect(review.getByText("Доставлено", { exact: true })).toBeVisible();
    await expect(review).toHaveCount(1);
    await expect(panel.getByRole("listitem")).toHaveCount(5);
    await review
      .getByRole("button", { name: ru.overview.waiting.openTask("PAY-7") })
      .click();
    await expect(
      page.getByRole("heading", { name: "Проверка срока карты", exact: true }),
    ).toBeVisible();
    expect(
      (await controlRequests(page)).filter(({ op }) =>
        ["mail.ack", "mail.inbox", "mail.send", "event.wait"].includes(op),
      ),
    ).toEqual([]);
  },
);
