// ADE-549: the PM of the set has one name on every screen, in the language of
// the window; a name that a person gave stays as written. The core is the
// bridge of `control-core.ts`: no real core, client or account.
import { expect, test } from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  controlRequests,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";

const secondRole = "01a254bc-f780-7003-8003-5eed00000549";
const secondTerminal = "01a254bc-f780-7004-8004-5eed00000549";
const own = "PM проекта";

const worker = roles.find(({ id }) => id === workerRole)!;
const tab = terminals.find(({ id }) => id === workerTerminal)!;

/** Two PMs by their set: one with the name of the set, one with its own. */
function pms(stored: string, shown: string) {
  const role = (
    id: string,
    terminalId: string,
    key: string,
    title: string,
  ): Common_AdapterRole => ({
    ...worker,
    ...(key === "pm" && stored !== shown ? { legacy_title: shown } : {}),
    id,
    key,
    title,
    terminal_id: terminalId,
    control: { ...worker.control!, set: "pm", launch: null },
  });
  const terminal = (
    id: string,
    roleId: string,
    title: string,
    position: number,
  ): Common_Terminal => ({
    ...tab,
    id,
    title: roleId === workerRole ? shown : title,
    title_user: title,
    position,
    agent: { ...tab.agent!, role_id: roleId, state: "waiting_input" },
  });
  return {
    roles: [
      role(workerRole, workerTerminal, "pm", stored),
      role(secondRole, secondTerminal, "pm-2", own),
    ],
    terminals: [
      terminal(workerTerminal, workerRole, stored, 0),
      terminal(secondTerminal, secondRole, own, 1),
    ],
  };
}

for (const [language, width, stored, shown] of [
  ["ru", 390, "PM", "PM"],
  ["ru", 1440, "PM", "PM"],
  ["en", 390, "ПМ", "PM"],
] as const)
  test(`the PM has one name in every list and in its tab, ${language}-${String(width)}`, async ({
    page,
  }, info) => {
    const hidden = stored === shown ? "ПМ" : stored;
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.addInitScript(
      (value) => localStorage.setItem("ade.ui.language.v1", value),
      language,
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      ...pms(stored, shown),
    });
    const frame = async (name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-549-pm-${name}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
      });
    };

    for (const [name, path, row] of [
      ["project", `/?project=${teamId}&tab=agents`, ".project-body .agent-row"],
      ["global", "/?section=agents", ".global-roster .agent-row"],
    ] as const) {
      await page.goto(path);
      await expect(
        page.locator(row).locator(".agent-row-name").filter({ visible: true }),
      ).toHaveText([shown, own]);
      // The name that is stored stands nowhere beside the one that is shown.
      await expect(page.locator(row).first()).not.toContainText(hidden);
      await frame(name);
    }

    for (const [id, name] of [
      [workerTerminal, shown],
      [secondTerminal, own],
    ] as const) {
      await page.goto(`/?project=${teamId}&tab=terminals&terminal=${id}`);
      const panel = page.locator(".project-terminals");
      await expect(panel.locator(".role-tab-title h5")).toHaveText(name);
      const label = panel.locator(`.terminal-tab[data-terminal="${id}"]`);
      await expect(label).toContainText(name);
      if (id === workerTerminal) {
        await expect(label).not.toContainText(hidden);
        await expect(panel.locator(".role-tab-title")).not.toContainText(
          hidden,
        );
        await frame("tab");
      }
    }
  });

test(
  "add-role reserves the shown name and accepts the former saved name",
  {
    tag: "@chromium",
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      roles: [{ ...worker, title: "Разработка", legacy_title: "Development" }],
      terminals: [{ ...tab, title: "Development", title_user: "Разработка" }],
      launches: ["started"],
      // As the core does: the client's default account answers `account.resolve`.
      resolveNoAccount: true,
    });
    await page.goto(`/?project=${teamId}&tab=agents`);
    const panel = page.getByRole("tabpanel", { name: "Agents" });
    await panel.getByRole("button", { name: "Add role", exact: true }).click();
    const form = panel.getByRole("form", { name: "Add role" });
    await form.getByRole("radio", { name: "Development", exact: true }).check();
    const name = form.getByRole("textbox", { name: "Role name" });
    await expect(name).toHaveValue("Development 2");
    const start = form.getByRole("button", { name: "Start", exact: true });
    await name.fill("Development");
    await start.click();
    await expect(
      form.getByText("The team already has a role named Development."),
    ).toBeVisible();
    await name.fill("Разработка");
    await start.click();
    await expect
      .poll(
        async () =>
          (await controlRequests(page)).find(({ op }) => op === "agent.start")
            ?.args,
      )
      .toMatchObject({ role: { title: "Разработка" } });
  },
);
