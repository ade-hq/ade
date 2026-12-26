// ADE-708: an idle agent with a letter that nothing will wake it for waits for
// the owner in «Обзор» and on its project's card (docs/contracts/waiting.md 2).
import { expect, test } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  leadRole,
  publishTerminal,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nobodyAnswers } from "./support/raised-core";

const words = {
  ru: {
    row: "Разработчик 2: не прочитано писем: 3. Напишите агенту, чтобы он продолжил",
    card: "есть непрочитанные письма",
  },
  en: {
    row: "Разработчик 2: unread messages: 3. Write to the agent so that it goes on",
    card: "has unread messages",
  },
};

const source = terminals.find(({ id }) => id === workerTerminal)!;
const reads: Common_Terminal = {
  ...source,
  deaf: true,
  agent: {
    ...source.agent!,
    state: "waiting_input",
    state_since: ago(12),
    session: { ...source.agent!.session, verification: "verified" },
  },
};
const waits: Common_Terminal = {
  ...reads,
  unread_mail: true,
  unread_mail_count: 3,
  waits: {
    id: "unread:1:1796718330000",
    reason: "unread",
    since: ago(12),
  },
};

for (const language of ["ru", "en"] as const)
  test(
    `an idle agent with unread letters is one row that opens its tab, ${language}`,
    {
      tag: "@chromium",
      annotation: {
        type: "why-languages",
        description: "frames of the row and the card in both languages",
      },
    },
    async ({ page }, info) => {
      const text = words[language];
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      // The worker's and the lead's unread events have gone up to the owner, too.
      const setup = nobodyAnswers();
      setup.waiting.questions = [];
      setup.waiting.terminals = [waits];
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        ...setup,
        roles: setup.roles.map((role) =>
          role.id === workerRole
            ? { ...role, control: { ...role.control!, set: "lead" } }
            : role,
        ),
      });
      // The frames the PM reads; nothing is asserted by width.
      const frames = async (name: string) => {
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        for (const width of [390, 1024, 1200, 1440]) {
          await page.setViewportSize({
            width,
            height: width === 390 ? 844 : 900,
          });
          await shot(page, {
            path: info.outputPath(
              `ade-708-${name}-${language}-${String(width)}.png`,
            ),
            animations: "disabled",
            fullPage: true,
          });
        }
      };

      await page.goto("/");
      const line = page.locator(
        `.project-item[data-project-id="${teamId}"] .project-item-line`,
      );
      await expect(line).toContainText("Claude Code");
      await frames("projects");
      // Soft: without the rule each place is red by itself.
      await expect.soft(line).toContainText(text.card);

      await page.goto("/?section=overview");
      const unread = page.locator('.waiting-kind[data-kind="unread"]');
      await expect(
        unread.locator(`[data-waiting="${leadRole}"]`),
      ).toBeVisible();
      const row = page.locator(`[data-waiting="${workerTerminal}"]`);
      await frames("overview");
      await expect.soft(row.locator(".waiting-title")).toHaveText(text.row);
      // One role is one row: the tab's own says what to do.
      const other = unread.locator(`[data-waiting="${workerRole}"]`);
      await expect.soft(other).toHaveCount(0);

      await row.getByRole("button").click();
      await expect(
        page.locator('.terminal-tab[aria-selected="true"]'),
      ).toHaveAttribute("data-terminal", workerTerminal);
      // The header does not name the wait, so its advice stays.
      await expect
        .soft(page.locator(".project-panel-terminals .role-tab-notice"))
        .toHaveCount(1);
      await frames("tab");

      // The agent read them, or a turn began.
      await page.goto("/?section=overview");
      await expect(row).toHaveCount(1);
      await publishTerminal(page, reads);
      await expect(row).toHaveCount(0);
    },
  );
