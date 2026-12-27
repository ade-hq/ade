// Frames for the PM (ADE-986): the approval card with each reason, a kept letter, and the row of an
// agent that adehq does not start itself.
import { expect, test } from "@playwright/test";
import type {
  Common_PaidElsewhere,
  Common_Terminal,
  Common_Waits,
} from "../src/ipc/wire.generated";
import {
  addControlCore,
  accounts,
  ago,
  eachReason,
  mainAccount,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { nobodyAnswers } from "./support/raised-core";

const path = "/home/me/.claude/settings.json";
const named: Record<string, Common_PaidElsewhere> = {
  address: { kind: "address", path },
  way: { kind: "way", path },
  environment: { kind: "way", variable: "ANTHROPIC_AUTH_TOKEN" },
  unreadable: { kind: "unreadable", path },
  key: { kind: "key", path },
};

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1200] as const) {
    const size = { width, height: width === 390 ? 844 : 900 };
    const speak = (page: import("@playwright/test").Page) =>
      page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );

    for (const [name, paid_elsewhere] of Object.entries(named)) {
      if (name !== "key")
        test(
          `card ${name} ${language} ${width}`,
          { tag: "@chromium" },
          async ({ page }, info) => {
            await speak(page);
            await page.setViewportSize(size);
            const card = eachReason().overage_account;
            card.reasons = ["payer_unknown"];
            card.subject.terms = {
              ...card.subject.terms,
              overage: "none",
              paid_elsewhere,
            };
            await addControlCore(page, {
              available: true,
              sessions: [],
              consents: [],
              approvals: [card],
              // As the terms of the card say.
              accounts: accounts.map((one) =>
                one.id === mainAccount ? { ...one, overage: "none" } : one,
              ),
            });
            await page.goto(`/?project=${teamId}`);
            const row = page.locator(
              `[data-approval="${card.id}"] .approval-row`,
            );
            await expect(row).toBeVisible();
            await page.evaluate(() =>
              document.fonts.ready.then(() => undefined),
            );
            await page.screenshot({
              path: info.outputPath(
                `card-${name}-closed-${language}-${width}.png`,
              ),
              fullPage: true,
              animations: "disabled",
            });
            await row.click();
            await expect(row).toHaveAttribute("aria-expanded", "true");
            await expect(
              page.getByRole("button", {
                name: language === "ru" ? "Разрешить" : "Approve",
                exact: true,
              }),
            ).toBeVisible();
            await page.screenshot({
              path: info.outputPath(
                `card-${name}-open-${language}-${width}.png`,
              ),
              fullPage: true,
              animations: "disabled",
            });
          },
        );

      for (const reason of ["unread"] as const)
        test(
          `row ${reason} ${name} ${language} ${width}`,
          {
            tag: "@chromium",
          },
          async ({ page }, info) => {
            await speak(page);
            await page.setViewportSize(size);
            const source = terminals.find(({ id }) => id === workerTerminal)!;
            const waits: Common_Waits = {
              id: `${reason}:1:1796718330000`,
              reason,
              since: ago(12),
              paid_elsewhere,
            };
            const tab: Common_Terminal = {
              ...source,
              agent: {
                ...source.agent!,
                state: "waiting_input",
                state_since: ago(12),
                session: { ...source.agent!.session, verification: "verified" },
              },
              ...(reason === "unread"
                ? { unread_mail: true, unread_mail_count: 1 }
                : {}),
              waits,
            };
            const setup = nobodyAnswers();
            setup.waiting.questions = [];
            setup.waiting.terminals = [tab];
            await addControlCore(page, {
              available: true,
              sessions: [],
              consents: [],
              ...setup,
              // The real core says so. A worker's letter is told to the person here.
              unreadWait: "unread_wait_routing",
              roles: roles.map((role) =>
                role.id === workerRole
                  ? { ...role, control: { ...role.control!, set: "worker" } }
                  : role,
              ),
            });
            await page.goto("/?section=overview");
            const row = page.locator(`[data-waiting="${workerTerminal}"]`);
            await expect(row).toBeVisible();
            await page.evaluate(() =>
              document.fonts.ready.then(() => undefined),
            );
            await row.scrollIntoViewIfNeeded();
            await page.screenshot({
              path: info.outputPath(
                `row-${reason}-${name}-${language}-${width}.png`,
              ),
              fullPage: true,
              animations: "disabled",
            });
          },
        );
    }
  }
