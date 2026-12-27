// ADE-1066: another payer came during an agent's work. The list of what waits says it once, and the
// row opens the agent's tab, where the person decides.
import { expect, test } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  ago,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nothingWaits } from "./support/waiting-core";

const words = {
  ru: {
    title: /: работа может идти не по подписке, решите, продолжать ли$/,
    why: "В настройках указан ключ API, работа может оплачиваться по нему, а не по подписке. Письма и события для агента ждут.",
    said: /В настройках указан ключ API/g,
  },
  en: {
    title: /: work may not be on the subscription, decide whether to go on$/,
    why: "The settings name an API key: work may be billed to it, not to the subscription. Letters and events for the agent are waiting.",
    said: /The settings name an API key/g,
  },
} as const;

for (const language of ["ru", "en"] as const) {
  const text = words[language];
  test(
    `the list says once that another payer came, and opens the tab, ${language}`,
    {
      tag: "@chromium",
      annotation: {
        type: "why-languages",
        description: "each language has a title and a reason of its own",
      },
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width: 390, height: 844 });
      const change = {
        id: "payer:1:1",
        since: ago(12),
        paid_elsewhere: { kind: "key", path: "/home/me/.claude/settings.json" },
      } as const;
      const source = terminals.find(({ id }) => id === workerTerminal)!;
      const tab: Common_Terminal = {
        ...source,
        agent: {
          ...source.agent!,
          state: "waiting_input",
          session: { ...source.agent!.session, verification: "verified" },
        },
        unread_mail: true,
        unread_mail_count: 2,
        letters_held: change,
        waits: { ...change, reason: "payer_changed" },
      };
      const setup = nothingWaits();
      setup.waiting.terminals = [tab];
      await page.addInitScript(
        (chosen) => localStorage.setItem("ade.ui.language.v1", chosen),
        language,
      );
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        ...setup,
        unreadWait: "unread_wait_routing",
        lettersHeld: true,
      });

      await page.goto(`/?project=${teamId}`);
      const own = page.locator(".ov-agent-wait");
      await expect(own).toContainText(text.why);
      expect(
        (await own.innerText()).match(text.said),
        "why, in the project",
      ).toHaveLength(1);

      await page.goto("/?section=overview");
      const row = page.locator(`[data-waiting="${workerTerminal}"]`);
      await expect(row, "rows of the agent").toHaveCount(1);
      await expect(row.locator(".waiting-title")).toHaveText(text.title);
      await expect(row.locator(".waiting-where")).toContainText(text.why);
      expect(
        (await row.innerText()).match(text.said),
        "why, in the list",
      ).toHaveLength(1);
      for (const width of [390, 1200]) {
        await page.setViewportSize({ width, height: 844 });
        await expect(row.locator(".waiting-title")).toBeVisible();
        await shot(page, {
          // What the wider window shows anew fades in.
          animations: "disabled",
          path: info.outputPath(`payer-changed-${language}-${width}.png`),
        });
      }
      await row.getByRole("button").click();
      await expect(page.locator("[data-letters-held] p")).toHaveText(text.why);
    },
  );
}
