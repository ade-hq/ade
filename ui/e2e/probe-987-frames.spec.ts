// Probe ADE-987, never merged: the header rows and the «Обзор» row where room ended a limit.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  roles,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const launch = {
  generation: 1,
  state: "brief_running" as const,
  evidence: "StopFailure" as const,
  spawned_at: ago(100),
  at: ago(90),
};

const confirmed: typeof roles = roles.map((role) =>
  role.control?.launch
    ? {
        ...role,
        control: {
          ...role.control,
          launch,
          started_by: { kind: "owner" as const },
        },
      }
    : role,
);

type Waits = NonNullable<Common_Terminal["waits"]>;

function stands(
  obstacle: Waits["obstacle"],
  resumable: boolean,
): Common_Terminal {
  const source = terminals.find((item) => item.id === workerTerminal)!;
  return {
    ...source,
    waits: {
      id: "limit_reset:1:1796720400000",
      reason: "limit_reset",
      since: ago(90),
      by_room: true,
      ...(obstacle ? { obstacle } : {}),
    },
    agent: {
      ...source.agent!,
      state: "at_limit",
      state_since: ago(90),
      session: {
        ...source.agent!.session,
        verification: "verified",
        resumable,
      },
    },
  };
}

const scenes = [
  { name: "room", obstacle: undefined, resumable: true },
  {
    name: "refused-again",
    obstacle: "limit_refused_again" as const,
    resumable: true,
  },
  { name: "paused", obstacle: "paused" as const, resumable: true },
  { name: "write-only", obstacle: undefined, resumable: false },
];

for (const width of [390, 1200] as const)
  for (const language of ["ru", "en"] as const) {
    const at = `${language}-${String(width)}`;

    const open = async (page: Page, url: string, tab: Common_Terminal) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const setup = nothingWaits();
      setup.waiting.terminals = [tab];
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        launches: [],
        roles: confirmed,
        ...setup,
      });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await page.goto(url);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
    };
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`ade-987-${name}-${at}.png`),
        animations: "disabled",
        fullPage: true,
      });
    };

    test(`the overview row, ${at}`, async ({ page }, info) => {
      await open(page, "/?section=overview", stands(undefined, true));
      await expect(
        page.locator(`[data-waiting="${workerTerminal}"] .waiting-title`),
      ).toContainText(language === "ru" ? "снова есть место" : "room again");
      await frame(page, info, "overview");
    });

    if (language === "ru")
      test(`the project card, ${at}`, async ({ page }, info) => {
        await open(page, "/", stands(undefined, true));
        await expect(
          page.locator(
            `.project-item[data-project-id="${teamId}"] .project-item-line`,
          ),
        ).toContainText("снова есть место, нужно сообщение");
        await frame(page, info, "projects");
      });

    // The longest title and reason of the row.
    if (width === 390 && language === "ru")
      test(`the overview row refused again, ${at}`, async ({ page }, info) => {
        await open(
          page,
          "/?section=overview",
          stands("limit_refused_again", true),
        );
        const row = page.locator(`[data-waiting="${workerTerminal}"]`);
        await expect(row.locator(".waiting-where")).toContainText(
          " · лимит отказал снова, хотя на аккаунте показано место",
        );
        await frame(page, info, "overview-refused-again");
      });

    for (const scene of scenes)
      test(`the header row ${scene.name}, ${at}`, async ({ page }, info) => {
        const url = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
        await open(page, url, stands(scene.obstacle, scene.resumable));
        const header = page.locator(
          ".project-panel-terminals .role-tab-header",
        );
        await expect(header.locator(".role-tab-limit p")).toBeVisible();
        console.log(
          `${scene.name} ${at}: ${await header.locator(".role-tab-limit").innerText()} | ${await header.locator(".role-tab-state").innerText()}`,
        );
        await frame(page, info, scene.name);
      });
  }
