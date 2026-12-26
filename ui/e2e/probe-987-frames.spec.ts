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

const refused = {
  ru: {
    line: "Лимит отказал снова, хотя на аккаунте показано место. Напишите ему или нажмите «Перезапустить и продолжить».",
    row: "Разработчик 2: снова есть место, напишите агенту",
  },
  en: {
    line: "The limit refused again although the account shows room. Write to it or press “Restart and go on”.",
    row: "Разработчик 2: room again, write to the agent",
  },
};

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

    test(`refused again says its whole line, ${at}`, async ({ page }) => {
      const tab = stands("limit_refused_again", true);
      await open(page, "/?section=overview", tab);
      await expect(
        page.locator(`[data-waiting="${workerTerminal}"] .waiting-title`),
      ).toHaveText(refused[language].row);
      const url = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
      await open(page, url, tab);
      await expect(
        page.locator(".project-panel-terminals .role-tab-limit p"),
      ).toHaveText(refused[language].line);
    });
  }
