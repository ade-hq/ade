import { expect, test, type Page } from "@playwright/test";
import type { Common_ControlLaunch } from "../src/ipc/wire.generated";
import {
  addControlCore,
  agentTerminal,
  publishRole,
  roles,
  singleId,
  teamId,
  terminals,
  unverified,
  workerRole,
  workerTerminal,
} from "./support/control-core";

const teamRoster = `/?project=${teamId}&tab=agents`;
const teamTab = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
const singleOverview = `/?project=${singleId}`;
const singleTab = `/?project=${singleId}&tab=terminals&terminal=${agentTerminal}`;
const notice = '[data-launch="unverified"]';
const title = "Запуск не подтверждён";
const openTab = /Открыть вкладку/;

async function open(page: Page, url: string, launch: Common_ControlLaunch) {
  const codex = launch.reason === "no_source";
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    roles: roles.map((role) =>
      role.control?.launch
        ? {
            ...role,
            client: codex ? "codex" : role.client,
            control: { ...role.control, launch },
          }
        : role,
    ),
    terminals: terminals.map((terminal) =>
      codex && terminal.agent
        ? {
            ...terminal,
            agent: {
              ...terminal.agent,
              client: "codex",
              model: "gpt-5.6",
              state: "running",
              session: {
                ...terminal.agent.session,
                client: "codex",
                verification: "verified",
              },
            },
          }
        : terminal,
    ),
  });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await page.goto(url);
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
}

test.use({ viewport: { width: 390, height: 844 } });

test(
  "ADE-929 the first Codex turn shows no unverified launch notice",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await open(page, teamRoster, { ...unverified, reason: "no_source" });
    await page.locator(".row-fold-toggle").click();
    await expect(
      page.locator(".roster-item").filter({ hasText: "Разработчик 2" }),
    ).toBeVisible();
    await expect(page.locator(notice).filter({ visible: true })).toHaveCount(0);
    for (const url of [teamTab, singleTab]) {
      await page.goto(url);
      await expect(
        page.locator(".role-tab-header").filter({ visible: true }),
      ).toBeVisible();
      await expect(page.getByText(title, { exact: true })).toHaveCount(0);
    }
  },
);

test(
  "ADE-929 a no-report notice opens from the roster, has no self-link, and leaves on confirmation",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await open(page, teamRoster, unverified);
    const rosterNotice = page
      .locator(".roster-launch")
      .filter({ visible: true });
    await expect(rosterNotice).toContainText(title);
    await page.getByRole("button").filter({ has: rosterNotice }).click();
    await expect(page).toHaveURL(/tab=terminals/);
    const tabNotice = page
      .locator(`.role-launch${notice}`)
      .filter({ visible: true });
    await expect(tabNotice).toContainText(title);
    await expect(tabNotice.getByRole("button", { name: openTab })).toHaveCount(
      0,
    );

    const worker = roles.find((role) => role.id === workerRole)!;
    await publishRole(page, {
      ...worker,
      control: {
        ...worker.control!,
        launch: {
          generation: unverified.generation,
          spawned_at: unverified.spawned_at,
          at: unverified.at,
          state: "brief_running",
          evidence: "usage",
        },
      },
    });
    await expect(tabNotice).toHaveCount(0);
    await expect(page.getByText(title, { exact: true })).toHaveCount(0);

    await page.goto(singleOverview);
    const overviewNotice = page.locator(`.role-launch${notice}`);
    await expect(
      overviewNotice.getByRole("button", { name: openTab }),
    ).toBeVisible();
  },
);

test.describe("compact launch notice", () => {
  test.use({ viewport: { width: 800, height: 600 } });

  test(
    "ADE-929 the compact header keeps the no-report warning without a self-link",
    { tag: ["@chromium", "@nightly-webkit"] },
    async ({ page }) => {
      await open(page, teamTab, unverified);
      const header = page.locator(".role-tab-header").filter({ visible: true });
      await expect(header.locator(`.role-tab-state${notice}`)).toContainText(
        title,
      );
      await header.getByRole("button", { name: "Об агенте" }).click();
      const details = header.locator(`.role-launch${notice}`);
      await expect(details).toContainText(title);
      await expect(details.getByRole("button", { name: openTab })).toHaveCount(
        0,
      );
    },
  );
});
