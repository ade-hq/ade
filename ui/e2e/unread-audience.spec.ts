import { expect, test, type Page } from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  addControlCore,
  agentTerminal,
  ago,
  publishTerminal,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const tabUrl = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
const mark = "не прочитал писем: 1";
const row = `[data-waiting="${workerTerminal}"]`;
const tab = terminals.find((item) => item.id === workerTerminal)!;
const queued: Common_Terminal = {
  ...tab,
  agent: {
    ...tab.agent!,
    state: "running",
    session: { ...tab.agent!.session, verification: "verified" },
  },
  unread_mail: true,
  unread_mail_count: 1,
};
const unread: Common_Terminal = {
  ...queued,
  agent: { ...queued.agent!, state: "waiting_input" },
  waits: { id: "unread:1:1796718330000", reason: "unread", since: ago(2) },
};
const solo = terminals.find((item) => item.id === agentTerminal)!;
const soloUnread: Common_Terminal = {
  ...solo,
  agent: {
    ...solo.agent!,
    state: "waiting_input",
    session: { ...solo.agent!.session, verification: "verified" },
  },
  unread_mail: true,
  unread_mail_count: 1,
  waits: { id: "unread:2:1796718330000", reason: "unread", since: ago(2) },
};

async function stand(
  page: Page,
  terminal: Common_Terminal,
  unreadWait: ControlSetup["unreadWait"],
  seat: "lead" | "worker" | "reviewer",
  startedByOwner = seat === "lead",
) {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const setup = nothingWaits();
  setup.waiting.terminals = [terminal, soloUnread];
  await addControlCore(page, {
    ...setup,
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    unreadWait,
    roles: roles.map<Common_AdapterRole>((role) =>
      role.id === workerRole
        ? {
            ...role,
            state: "running",
            control: {
              ...role.control!,
              set: seat,
              started_by: startedByOwner
                ? { kind: "owner" }
                : role.control!.started_by,
              launch: {
                generation: terminal.generation,
                state: "brief_running",
                evidence: "report",
                spawned_at: terminal.created_at,
                at: terminal.created_at,
              },
            },
          }
        : role,
    ),
  });
}

test.use({ viewport: { width: 390, height: 844 } });

test(
  "ADE-930 the lead's mark follows the core's unread wait instead of queued mail",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(page, queued, "unread_wait_routing", "lead");
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(header).toBeVisible();
    await expect(header.locator(".unread-mail-mark")).toHaveCount(0);

    await publishTerminal(page, unread);
    await expect(
      header.getByRole("img", { name: mark, exact: true }),
    ).toBeVisible();
    await publishTerminal(page, queued);
    await expect(header.locator(".unread-mail-mark")).toHaveCount(0);
  },
);

test(
  "ADE-930 mail routed to a worker's dispatcher leaves no mark or row for the person",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const terminal = { ...unread, waits: undefined };
    await stand(page, terminal, "unread_wait_routing", "worker");
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(header).toBeVisible();
    await expect(header.locator(".unread-mail-mark")).toHaveCount(0);

    await page.goto("/?section=overview");
    await expect(
      page.locator(`[data-waiting="${agentTerminal}"]`),
    ).toBeVisible();
    await expect(page.locator(row)).toHaveCount(0);
  },
);

test(
  "ADE-930 a reviewer gets neither mark nor Overview row on an earlier core",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(page, { ...unread, deaf: true }, "unread_wait", "reviewer");
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(header).toBeVisible();
    await expect(header.locator(".unread-mail-mark")).toHaveCount(0);
    await expect(header.getByText(/Напишите ей в терминале/)).toHaveCount(0);

    await page.goto("/?section=overview");
    await expect(
      page.locator(`[data-waiting="${agentTerminal}"]`),
    ).toBeVisible();
    await expect(page.locator(row)).toHaveCount(0);
  },
);

test(
  "ADE-930 the core can project a worker's unread wait to the person in a project without a PM",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(page, unread, "unread_wait_routing", "worker", true);
    await page.goto("/?section=overview");
    await expect(page.locator(row)).toBeVisible();
    await page.locator(row).getByRole("button").click();
    await expect(
      page.getByRole("img", { name: mark, exact: true }),
    ).toBeVisible();
  },
);
