import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import type {
  Common_AccountClient,
  Common_RoleRecovery,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

test("the recovery reason fits the role tab in both languages", { tag: "@webkit" }, async ({
  browser,
}, info) => {
  const messages = {
    en: "Claude Code was not found on the computer",
    ru: "Claude Code не найден на компьютере",
  };
  for (const language of ["en", "ru"] as const) {
    const captured: { client: Common_AccountClient; recovery: Common_RoleRecovery } =
      JSON.parse(readFileSync(`artifacts/ade-963-core/${language}.json`, "utf8"));
    const source = terminals.find((item) => item.id === workerTerminal)!;
    const stopped: Common_Terminal = {
      ...source,
      state: "exited",
      exit: {
        status: { kind: "unix_code", code: 1 },
        reason: "exited",
        forced: false,
        at: ago(10),
      },
      agent: { ...source.agent!, client: captured.client, state: "ended", state_since: ago(10) },
    };
    for (const width of [390, 1200]) {
      const page = await browser.newPage({ viewport: { width, height: width === 390 ? 844 : 900 } });
      await page.addInitScript((locale) => {
        localStorage.setItem("ade.ui.language.v1", locale);
      }, language);
      const fixture = nothingWaits();
      fixture.waiting.terminals = [stopped];
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        roles: roles.map((role) =>
          role.id === workerRole
            ? { ...role, client: captured.client, state: "ended" as const,
                control: { ...role.control!, set: "pm" as const, launch: null } }
            : role,
        ),
        recovery: { [workerRole]: captured.recovery },
        ...fixture,
      });
      await page.goto(`http://127.0.0.1:14720/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      const message = page.locator(".project-panel-terminals .role-tab-header [data-comes-back-note]");
      await expect(message).toBeVisible();
      await expect(message).toContainText(messages[language]);
      await expect(message).not.toContainText("{");
      const lostWords = await message.evaluate((element) => {
        const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
        const found: string[] = [];
        while (walker.nextNode()) {
          const node = walker.currentNode;
          for (const word of (node.textContent ?? "").matchAll(/\p{L}+/gu)) {
            const range = new Range();
            range.setStart(node, word.index);
            range.setEnd(node, word.index + word[0].length);
            const parts = [...range.getClientRects()];
            if (parts.length !== 1 || parts.some(
              (part) => part.left < 0 || part.right > innerWidth,
            )) found.push(word[0]);
          }
        }
        return found;
      });
      expect(lostWords).toEqual([]);
      await expectColumns(page);
      await shot(page, { path: info.outputPath(`role-tab-${language}-${width}.png`), animations: "disabled" });
      await page.close();
    }
  }
});
