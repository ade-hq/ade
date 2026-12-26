
import { shot } from "./support/core-build";
import { leadRole, teamProject } from "./support/control-core";

async function openMailFrame(
  page: Page,
  terminal: Common_Terminal,
  seat: "lead" | "worker",
) {
  const title = seat === "lead" ? "Лид" : "Исполнитель";
  const lead = roles.find((role) => role.id === leadRole)!;
  const worker = roles.find((role) => role.id === workerRole)!;
  const active = seat === "lead" ? lead : worker;
  const tab = {
    ...terminal,
    title,
    title_user: title,
    agent: { ...terminal.agent!, role_id: active.id },
  };
  await page.addInitScript(() => localStorage.setItem("ade.ui.language.v1", "ru"));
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
        state: "running",
        control: {
          ...active.control!,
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
      projects: [{ ...teamProject, name: "Платежи" }],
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

for (const [width, height] of [[390, 844], [800, 600], [1024, 900], [1200, 900], [1440, 900]] as const) {
  test(`ADE-930 Russian unread frames at ${width}`, { tag: "@webkit" }, async ({ browser }, info) => {
    const context = await browser.newContext({ viewport: { width, height } });
    const leader = await context.newPage();
    const worker = await context.newPage();
    const frame = async (page: Page, state: string) => {
      const screen = page.locator(".terminal-screen").filter({ visible: true });
      await expect(screen).toHaveAttribute("data-attachment", "attached");
      await expect(screen.locator(".terminal-empty")).toHaveCount(0);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await expect(page.getByText("Не удалось подключить терминал.", { exact: true })).toHaveCount(0);
      await expect(page.getByText("Не удалось прочитать диалог.", { exact: true })).toHaveCount(0);
      await shot(page, {
        path: info.outputPath(`ade-930-ru-${width}-${state}.png`),
        animations: "disabled",
      });
    };
    try {
      const headerFor = (page: Page) => page.locator(".role-tab-header").filter({ visible: true });
      const leadTab = await openMailFrame(leader, queued, "lead");
      const leadHeader = headerFor(leader);
      await expect(leadHeader).toBeVisible();
      await expect(leadHeader.locator(".unread-mail-mark")).toHaveCount(0);
      await frame(leader, "lead-working");

      await publishTerminal(leader, {
        ...leadTab,
        agent: { ...leadTab.agent!, state: "waiting_input" },
        waits: unread.waits,
      });
      await expect(leadHeader.getByRole("img", { name: mark, exact: true })).toBeVisible();
      await frame(leader, "lead-unread");

      const { waits: _routedToDispatcher, ...routed } = unread;
      await openMailFrame(worker, { ...routed, deaf: true }, "worker");
      const workerHeader = headerFor(worker);
      await expect(workerHeader).toBeVisible();
      await expect(workerHeader.locator(".unread-mail-mark")).toHaveCount(0);
      await expect(workerHeader.getByText(/Напишите ей в терминале/)).toHaveCount(0);
      await frame(worker, "worker-routed");
    } finally {
      await context.close();
    }
  });
}
