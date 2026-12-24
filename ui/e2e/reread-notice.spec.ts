// ADE-570: the role's header says which files a compaction did not bring back.
// The core is the bridge of `control-core.ts`: no real core, client or account.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_CompactionEvidence,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  roles,
  teamId,
  terminals,
} from "./support/control-core";

const now = Date.parse("2026-12-24T18:00:00.000Z");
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
  width: number,
  language: "ru" | "en",
  compaction: Common_CompactionEvidence,
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.addInitScript((value) => {
    localStorage.setItem("ade.ui.language.v1", value);
  }, language);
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

const lineOf = (page: Page) =>
  page.locator(".project-terminals .role-tab-header [data-reread]");

async function frame(page: Page, info: TestInfo, name: string) {
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(page.viewportSize()!.width);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await expectColumns(page);
  await shot(page, {
    path: info.outputPath(`ade-570-${name}.png`),
    animations: "disabled",
  });
}

const words = {
  missed: {
    ru: "В 14:20 после сжатия контекста агент не получил свои файлы. Проверьте, что они на месте, и попросите агента их прочитать.",
    en: "At 14:20, after its context was compacted, the agent did not get its files back. Check that they are in place, then ask the agent to read them.",
  },
  partial: {
    ru: "В 14:20 после сжатия контекста агент получил файлы не целиком: какого-то нет на месте или все не поместились. Проверьте их в меню роли, «Перечитывание после сжатия».",
    en: "At 14:20, after its context was compacted, the agent got its files back only in part: one is missing or they did not all fit. Check them in the role's menu, “Compaction reread settings”.",
  },
};

for (const width of [390, 1440]) {
  for (const language of ["ru", "en"] as const) {
    for (const reread of ["missed", "partial"] as const) {
      test(`the header tells of ${reread} files, ${language}, ${width}px`, async ({
        page,
      }, info) => {
        await page.clock.setFixedTime(now);
        await open(page, width, language, { observed_at: at, reread });
        await expect(lineOf(page)).toHaveText(words[reread][language]);
        await expect(lineOf(page)).toBeVisible();
        await frame(page, info, `${reread}-${language}-${width}`);
      });
    }
  }
}

test("a compaction that brought every file back has no line", async ({
  page,
}) => {
  await page.clock.setFixedTime(now);
  await open(page, 1440, "ru", {
    context_used_percent: 37,
    observed_at: at,
    reread: "prepared",
  });
  const header = page.locator(".project-terminals .role-tab-header");
  await expect(header.getByText("Контекст 37%", { exact: true })).toBeVisible();
  await expect(lineOf(page)).toHaveCount(0);
});

test("a line that stands over midnight gets the day of its time", async ({
  page,
}) => {
  await page.clock.install({ time: Date.parse("2026-12-24T23:59:30.000Z") });
  await open(page, 1440, "ru", { observed_at: at, reread: "missed" });
  await expect(lineOf(page)).toContainText("В 14:20 после сжатия");
  await page.clock.fastForward("01:00");
  await expect(lineOf(page)).toContainText("24 дек., 14:20 после сжатия");
});
