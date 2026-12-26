// ADE-709: an agent whose command goes on after its turn is not called free: in
// its tab, in both lists of roles and on its project's card
// (docs/contracts/tasks.md 9.2).
import { expect, test } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  publishTerminal,
  roles,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nothingWaits } from "./support/waiting-core";

const words = {
  ru: {
    state: /^Ждёт фоновую команду, 1[23] мин$/,
    card: "ждёт фоновую команду",
    free: "Свободен",
  },
  en: {
    state: /^Waiting for its background command, 1[23] min$/,
    card: "waiting for its background command",
    free: "Idle",
  },
};

const source = terminals.find(({ id }) => id === workerTerminal)!;
const free: Common_Terminal = {
  ...source,
  agent: {
    ...source.agent!,
    state: "waiting_input",
    state_since: ago(12),
    idle_confirmed_at: ago(11),
    session: { ...source.agent!.session, verification: "verified" },
  },
};

for (const language of ["ru", "en"] as const)
  test(
    `an agent that waits for its own command says so in every list, ${language}`,
    {
      tag: "@chromium",
      annotation: {
        type: "why-languages",
        description: "frames of the state and the card in both languages",
      },
    },
    async ({ page }, info) => {
      const text = words[language];
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      // Counted from now: the page shows whole minutes.
      const since = new Date(Date.now() - 12 * 60_000).toISOString();
      const setup = nothingWaits();
      setup.waiting.terminals = [
        { ...free, background: { kind: "command", since } },
      ];
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        ...setup,
        // It has ended a turn, so its launch is long confirmed.
        roles: roles.map((role) =>
          role.control
            ? { ...role, control: { ...role.control, launch: null } }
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
              `ade-709-${name}-${language}-${String(width)}.png`,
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
      const now = page.locator(".project-summary");
      await expect(now).toBeVisible();
      await frames("overview");
      await expect.soft(now).toContainText(text.card);

      await page.goto(`/?project=${teamId}&tab=agents`);
      await page.locator(".row-fold-toggle").click();
      const own = page
        .locator(".project-body .roster-branch .agent-row-state")
        .first();
      await expect(own).toBeVisible();
      await frames("agents");
      await expect.soft(own).toHaveText(text.state);

      await page.goto("/?section=agents");
      const all = page
        .locator(".global-roster .agent-row[data-live] .agent-row-state")
        .first();
      await expect(all).toBeVisible();
      await frames("all-agents");
      await expect.soft(all).toHaveText(text.state);

      await page.goto(`/?project=${teamId}&tab=terminals`);
      const header = page.locator(".project-panel-terminals .role-tab-state");
      await expect(header).toBeVisible();
      await frames("tab");
      await expect.soft(header).toHaveText(text.state);

      // The command is over, and the client named none at its next stop.
      await publishTerminal(page, free);
      await expect(header).toHaveText(text.free);
    },
  );
