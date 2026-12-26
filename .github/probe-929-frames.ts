
import { shot } from "./support/core-build";
import { keyAccount, publishTerminal, teamProject } from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

async function openFrame(page: Page, launch: Common_ControlLaunch) {
  const codex = launch.reason === "no_source";
  const source = terminals.find((terminal) => terminal.id === workerTerminal)!;
  const terminal = {
    ...source,
    accounts: codex ? [{ client: "codex", account_id: keyAccount, resolved_by: "role" }] : source.accounts,
    agent: codex ? {
      ...source.agent!,
      client: "codex",
      model: "gpt-5.6",
      state: "running",
      session: { ...source.agent!.session, client: "codex", verification: "verified" },
    } : source.agent,
  } satisfies (typeof terminals)[number];
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    dialogueTurn: null,
    dialogueRead: {
      state: "available",
      client: terminal.agent!.client,
      session_id: terminal.agent!.session.id!,
      generation: terminal.generation,
      items: [],
      start: 0,
      end: 0,
      size: 0,
      older: false,
      more: false,
    },
    waiting: {
      ...nothingWaits().waiting,
      projects: [{ ...teamProject, name: "Платежи" }],
      terminals: [terminal],
    },
    roles: roles
      .filter((role) => role.project_id === teamId)
      .map((role) => role.id === workerRole ? {
        ...role,
        client: terminal.agent!.client,
        control: { ...role.control!, launch },
      } : role),
    terminals: [terminal],
  });
  await page.addInitScript(() => localStorage.setItem("ade.ui.language.v1", "ru"));
  await page.goto(teamTab);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  return terminal;
}

for (const [width, height] of [[390, 844], [800, 600], [1200, 900]] as const) {
  test(`ADE-929 Russian frames at ${width}`, { tag: "@webkit" }, async ({ browser }, info) => {
    const context = await browser.newContext({ viewport: { width, height } });
    const opening = await context.newPage();
    const warned = await context.newPage();
    const frame = async (page: Page, state: string) => {
      const screen = page.locator(".terminal-screen").filter({ visible: true });
      await expect(screen).toHaveAttribute("data-attachment", "attached");
      await expect(screen.locator(".terminal-empty")).toHaveCount(0);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await expect(page.getByText("Не удалось подключить терминал.", { exact: true })).toHaveCount(0);
      await expect(page.getByText("Не удалось прочитать диалог.", { exact: true })).toHaveCount(0);
      await shot(page, {
        path: info.outputPath(`ade-929-ru-${width}-${state}.png`),
        animations: "disabled",
      });
    };
    try {
      await openFrame(opening, { ...unverified, reason: "no_source" });
      await expect(opening.locator(".role-tab-header").filter({ visible: true })).toBeVisible();
      await expect(opening.getByText(title, { exact: true })).toHaveCount(0);
      await frame(opening, "codex-first-turn");

      const terminal = await openFrame(warned, unverified);
      const header = warned.locator(".role-tab-header").filter({ visible: true });
      await expect(header).toBeVisible();
      if (width === 800) await header.getByRole("button", { name: "Об агенте" }).click();
      const warning = header.locator(`.role-launch${notice}`);
      await expect(warning).toContainText(title);
      await expect(warning.getByRole("button", { name: openTab })).toHaveCount(0);
      await frame(warned, "no-report");

      const worker = roles.find((role) => role.id === workerRole)!;
      await publishRole(warned, {
        ...worker,
        control: {
          ...worker.control!,
          launch: {
            generation: unverified.generation,
            state: "brief_running",
            evidence: "usage",
            spawned_at: unverified.spawned_at,
            at: unverified.at,
          },
        },
      });
      await publishTerminal(warned, {
        ...terminal,
        agent: {
          ...terminal.agent!,
          state: "running",
          session: { ...terminal.agent!.session, verification: "verified" },
        },
      });
      await expect(warning).toHaveCount(0);
      await expect(header.locator(".role-tab-state").filter({ visible: true }).first()).toHaveText("Работает");
      await frame(warned, "confirmed");
    } finally {
      await context.close();
    }
  });
}
