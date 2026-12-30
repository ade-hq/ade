import { expect, test } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  teamId,
  terminals,
  workerTerminal,
  workerRole,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nothingWaits } from "./support/waiting-core";

test.use({ timezoneId: "Asia/Bangkok" });
for (const width of [390, 1200])
  for (const [phase, at] of [
    ["today", "2026-12-31T07:30:00.000Z"],
    ["later", "2027-01-02T02:15:00.000Z"],
  ] as const) {
    test(`ADE-1153 joined frames ${phase} at ${width}`, async ({
      page,
    }, info) => {
      const now = "2026-12-31T03:00:00.000Z";
      await page.clock.setFixedTime(new Date(now));
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "ru"),
      );
      const worker = terminals.find(({ id }) => id === workerTerminal)!;
      const stopped: Common_Terminal = {
        ...worker,
        state: "exited",
        process: null,
        agent: {
          ...worker.agent!,
          state: "ended",
          state_since: now,
          session: {
            ...worker.agent!.session,
            verification: "verified",
            resumable: true,
          },
        },
        next_check_at: at,
      };
      const setup = nothingWaits();
      setup.waiting.terminals = [stopped];
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        ...setup,
        restoreForFrames: [
          {
            role_id: workerRole,
            project_id: teamId,
            terminal_id: workerTerminal,
            generation: worker.generation,
            title: worker.title,
            client: "claude_code",
            state: "limit_unknown",
            account_label: null,
            next_check_at: at,
          },
        ],
      });
      for (const [where, url, selector] of [
        [
          "header",
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
          ".role-tab-limit [role=status]",
        ],
        ["overview", "/?section=overview", ".restore-summary:visible li"],
      ] as const) {
        await page.goto(url);
        const expected = await page.evaluate(
          (value) =>
            new Intl.DateTimeFormat("ru", {
              dateStyle: "short",
              timeStyle: "short",
            }).format(new Date(value)),
          at,
        );
        const line = page
          .locator(selector)
          .filter({ hasText: "adehq проверит лимит снова" });
        await expect(line).toHaveCount(1);
        await expect(line).toContainText(expected);
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await line.scrollIntoViewIfNeeded();
        await expect(line).toBeInViewport({ ratio: 1 });
        console.log(where, width, phase, await line.textContent());
        await shot(page, {
          path: info.outputPath(`ade-1153-${where}-${phase}-ru-${width}.png`),
          animations: "disabled",
        });
      }
    });
  }
