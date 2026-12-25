// ADE-570: the role's header says which files a compaction did not bring back.
// The words, the states and the time are in `reread-notice.test.ts`. The core is
// the bridge of `control-core.ts`: no real core, client or account.
import { expect, test, type Page } from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_CompactionEvidence,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  addControlCore,
  roles,
  teamId,
  terminals,
} from "./support/control-core";

const at = "2026-12-24T14:20:00.000Z";

test.use({ timezoneId: "UTC" });
test.skip(({ browserName }) => browserName !== "chromium", "one engine");

const title = "Лид";
const tab: Common_Terminal = {
  ...terminals[0]!,
  title,
  title_user: title,
  agent: {
    ...terminals[0]!.agent!,
    state: "waiting_input",
    session: { ...terminals[0]!.agent!.session, verification: "verified" },
  },
};

/** The lead that rereads its files, and how its last compaction went. */
async function open(page: Page, compaction: Common_CompactionEvidence) {
  await page.setViewportSize({ width: 390, height: 844 });
  const role: Common_AdapterRole = {
    ...roles[1]!,
    title,
    state: "waiting_input",
    control: {
      set: "lead",
      started_by: { kind: "owner" },
      keep: null,
      launch: null,
      idle_compaction: true,
      restart_path: "RESTART.md",
      corrections_path: "CORRECTIONS.md",
      compaction,
    },
  };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: [tab],
    roles: [role],
  });
  await page.goto(`/?project=${teamId}&tab=terminals&terminal=${tab.id}`);
}

const headerOf = (page: Page) =>
  page.locator(".project-terminals .role-tab-header");
const lineOf = (page: Page) => headerOf(page).locator("[data-reread]");

test("the header tells of missed files, and over midnight adds the day", async ({
  page,
}) => {
  await page.clock.install({ time: Date.parse("2026-12-24T23:59:30.000Z") });
  await open(page, { observed_at: at, reread: "missed" });
  await expect(lineOf(page)).toBeVisible();
  await expect(lineOf(page)).toContainText("В 14:20 после сжатия контекста");
  await page.clock.fastForward("01:00");
  await expect(lineOf(page)).toContainText("24 дек., 14:20 после сжатия");
});

test("a compaction that brought every file back has no line", async ({
  page,
}) => {
  await page.clock.setFixedTime(Date.parse("2026-12-24T18:00:00.000Z"));
  await open(page, {
    context_used_percent: 37,
    observed_at: at,
    reread: "prepared",
  });
  await expect(
    headerOf(page).getByText("Контекст 37 %", { exact: true }),
  ).toBeVisible();
  await expect(lineOf(page)).toHaveCount(0);
});
