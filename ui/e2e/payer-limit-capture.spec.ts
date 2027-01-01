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

for (const [language, width, payerCopy, limitCopy] of [
  [
    "ru",
    390,
    "В настройках указан ключ API",
    "лимит аккаунта кончился, когда сбросится, неизвестно",
  ],
  [
    "en",
    1024,
    "The settings name an API key",
    "the account has reached its limit and the reset time is unknown",
  ],
] as const) {
  test(`capture the payer and undated limit in one tab, ${language} ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const source = terminals.find(({ id }) => id === workerTerminal)!;
    const tab: Common_Terminal = {
      ...source,
      agent: {
        ...source.agent!,
        state: "at_limit",
        state_since: ago(3),
        session: { ...source.agent!.session, verification: "verified" },
      },
      letters_held: {
        id: "payer:1:1",
        since: ago(4),
        paid_elsewhere: { kind: "key", path: "/home/me/.claude/settings.json" },
      },
      waits: { reason: "limit", id: "limit_undated:1:1000", since: ago(3) },
      unread_mail: true,
      unread_mail_count: 2,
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
      lettersHeld: true,
    });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const limit = page
      .locator(".role-tab-limit p:visible")
      .filter({ hasText: limitCopy });
    const payer = page
      .locator("[data-letters-held] p")
      .filter({ hasText: payerCopy });
    await expect(limit).toBeVisible();
    await expect(payer).toBeVisible();
    await payer.evaluate((element) =>
      element.scrollIntoView({ block: "nearest" }),
    );
    await expect(limit).toBeInViewport({ ratio: 1 });
    await expect(payer).toBeInViewport({ ratio: 1 });
    await shot(page, {
      animations: "disabled",
      path: info.outputPath(`payer-limit-${language}-${width}.png`),
    });
  });
}
