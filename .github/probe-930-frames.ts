
import { shot } from "./support/core-build";
import { teamProject } from "./support/control-core";

async function openMailFrame(
  page: Page,
  terminal: Common_Terminal,
  seat: "pm" | "lead" | "worker",
  language: "ru" | "en" = "ru",
) {
  const title = language === "en" ? "Lead" : seat === "pm" ? "Руководитель проекта" : seat === "lead" ? "Лид" : "Исполнитель";
  const lead = roles.find((role) => role.id === leadRole)!;
  const worker = roles.find((role) => role.id === workerRole)!;
  const active = seat === "worker" ? worker : lead;
  const tab = {
    ...terminal,
    title,
    title_user: title,
    agent: { ...terminal.agent!, role_id: active.id },
  };
  await page.addInitScript((value) => localStorage.setItem("ade.ui.language.v1", value), language);
  await addControlCore(page, {
    available: true,
    approvals: [],
    consents: [],
    sessions: [],
    unreadWait: "unread_wait_routing",
    roles: [
      ...roles.filter((role) => role.id !== active.id && role.id !== workerRole),
      {
        ...active,
        title,
        terminal_id: tab.id,
        state: tab.agent.state,
        control: {
          ...active.control!,
          set: seat,
          launch: {
            generation: tab.generation,
            state: "brief_running",
            evidence: "report",
            spawned_at: tab.created_at,
            at: tab.created_at,
          },
        },
      },
    ],
    waiting: {
      ...nothingWaits().waiting,
      projects: [{ ...teamProject, name: language === "en" ? "Payments" : "Платежи" }],
      terminals: [tab],
    },
    terminals: [tab],
    dialogueTurn: null,
    dialogueRead: {
      state: "available",
      client: tab.agent!.client,
      session_id: tab.agent!.session.id!,
      generation: tab.generation,
      items: [],
      start: 0,
      end: 0,
      size: 0,
      older: false,
      more: false,
    },
  });
  await page.goto(tabUrl);
  return tab;
}

test("ADE-930 stopped PM roster frame at 800", { tag: "@webkit" }, async ({ browser }, info) => {
  const context = await browser.newContext({ viewport: { width: 800, height: 600 } });
  const page = await context.newPage();
  const ended: Common_Terminal = {
    ...queued,
    state: "exited",
    agent: { ...queued.agent!, state: "ended" },
    exit: {
      status: { kind: "unix_code", code: 0 },
      reason: "closed",
      forced: false,
      at: ago(1),
    },
  };
  try {
    await openMailFrame(page, ended, "pm");
    await page.goto(`/?project=${teamId}&tab=agents`);
    const row = page
      .getByRole("tabpanel", { name: "Агенты", exact: true })
      .getByRole("button", { name: "Открыть вкладку «Руководитель проекта»", exact: true });
    await expect(row).toBeVisible();
    await expect(row.getByRole("img", { name: "1 непрочитанное сообщение", exact: true })).toHaveText("1 непрочитанное");
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await shot(page, {
      path: info.outputPath("ade-930-ru-800-stopped-pm-roster.png"),
      animations: "disabled",
    });
  } finally {
    await context.close();
  }
});

test("ADE-930 compact both marks frame at 800", { tag: "@webkit" }, async ({ browser }, info) => {
  const context = await browser.newContext({ viewport: { width: 800, height: 600 } });
  const page = await context.newPage();
  try {
    await openMailFrame(page, { ...unread, deaf: true }, "lead");
    const summary = page.getByRole("tabpanel", { name: "Терминалы", exact: true })
      .locator(".terminal-head[data-compact] .role-summary")
      .filter({ has: page.getByRole("img", { name: mark, exact: true }), visible: true });
    await expect(summary.locator(":scope > .deaf-mark")).toHaveCount(1);
    await expect(summary.locator(":scope > .role-tab-state")).toHaveText("Свободен");
    await expect(page.locator(".terminal-screen").filter({ visible: true })).toHaveAttribute("data-attachment", "attached");
    await expect(page.locator(".terminal-screen .terminal-empty")).toHaveCount(0);
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    await shot(page, {
      path: info.outputPath("ade-930-ru-800-compact-both-marks.png"),
      animations: "disabled",
    });
  } finally {
    await context.close();
  }
});
