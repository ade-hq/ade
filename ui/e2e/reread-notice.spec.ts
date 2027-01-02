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
  publishRole,
  roles,
  teamId,
  terminals,
} from "./support/control-core";
import { shot } from "./support/core-build";

const at = "2026-12-24T14:20:00.000Z";

test.use({ timezoneId: "UTC" });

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
async function open(
  page: Page,
  compaction: Common_CompactionEvidence,
  width = 390,
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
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
  return role;
}

const headerOf = (page: Page) =>
  page.locator(".project-terminals .role-tab-header");
const lineOf = (page: Page) => headerOf(page).locator("[data-reread]");

test("the header tells of missed files, and over midnight adds the day", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "one engine");
  await page.clock.install({ time: Date.parse("2026-12-24T23:59:30.000Z") });
  await open(page, { observed_at: at, reread: "missed" });
  const warning = headerOf(page).locator(".role-warning");
  await expect(warning).toBeVisible();
  await expect(warning).toHaveAttribute("data-tone", "notice");
  await expect(warning).toHaveText(
    "В 14:20 после пересказа разговора агент не получил выбранные файлы. Проверьте, что они на месте, и попросите агента их прочитать.",
  );
  await expect(lineOf(page)).toBeHidden();
  await warning.click();
  await expect(lineOf(page)).toBeVisible();
  await expect(lineOf(page)).toContainText("В 14:20 после пересказа разговора");
  await page.clock.fastForward("01:00");
  await expect(lineOf(page)).toContainText("24 дек., 14:20 после пересказа");
  await expect(warning).toHaveText(
    "24 дек., 14:20 после пересказа разговора агент не получил выбранные файлы. Проверьте, что они на месте, и попросите агента их прочитать.",
  );
});

test("a compaction that brought every file back has no line", async ({
  page,
  browserName,
}) => {
  test.skip(browserName !== "chromium", "one engine");
  await page.clock.setFixedTime(Date.parse("2026-12-24T18:00:00.000Z"));
  await open(page, {
    context_used_percent: 37,
    observed_at: at,
    reread: "prepared",
  });
  const context = headerOf(page).getByText("Контекст 37 %", { exact: true });
  await expect(headerOf(page).locator(".role-warning")).toHaveCount(0);
  await expect(lineOf(page)).toHaveCount(0);
  await expect(context).toBeHidden();
  await headerOf(page)
    .getByRole("button", { name: /^Об агенте(?:$|,)/ })
    .click();
  await expect(context).toBeVisible();
  await expect(lineOf(page)).toHaveCount(0);
});

for (const locale of ["ru", "en"] as const)
  for (const width of [390, 1200])
    test(`@webkit memory notices at ${width}px in ${locale}`, async ({
      page,
    }, info) => {
      await page.clock.setFixedTime(Date.parse("2026-12-24T18:00:00.000Z"));
      await page.addInitScript((language) => {
        localStorage.setItem("ade.ui.language.v1", language);
      }, locale);
      const role = await open(
        page,
        { observed_at: at, reread: "missed" },
        width,
      );
      const line = lineOf(page);
      await expect(line).toContainText(
        locale === "ru"
          ? "агент не получил выбранные файлы"
          : "the agent did not get the selected files",
      );
      await page.evaluate(() => document.fonts.ready);
      await shot(page, {
        path: info.outputPath(`ade-1058-missed-${locale}-${width}.png`),
        animations: "disabled",
      });

      await publishRole(page, {
        ...role,
        control: {
          ...role.control!,
          compaction: { observed_at: at, reread: "partial" },
        },
      });
      await expect(line).toContainText(
        locale === "ru"
          ? "агент получил выбранные файлы не полностью"
          : "the agent received only part of the selected material",
      );
      await shot(page, {
        path: info.outputPath(`ade-1058-partial-${locale}-${width}.png`),
        animations: "disabled",
      });
    });
