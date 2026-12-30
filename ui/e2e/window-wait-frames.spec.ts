import { expect, test } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  publishTerminal,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nothingWaits } from "./support/waiting-core";

for (const width of [390, 1200]) {
  test(`ADE-1153 waiting row follows the new date at ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const worker = terminals.find(({ id }) => id === workerTerminal)!;
    const now = Date.now();
    const before = new Date(now + 60_000).toISOString();
    const after = new Date(now + 360_000).toISOString();
    const stopped: Common_Terminal = {
      ...worker,
      state: "exited",
      process: null,
      agent: {
        ...worker.agent!,
        state: "ended",
        state_since: new Date(now).toISOString(),
        session: {
          ...worker.agent!.session!,
          verification: "verified",
          resumable: true,
        },
      },
      next_check_at: before,
    };
    const setup = nothingWaits();
    setup.waiting.terminals = [stopped];
    await addControlCore(page, {
      available: true,
      sessions: [],
      consents: [],
      ...setup,
    });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const line = page
      .locator(".role-tab-limit [role=status]")
      .filter({ hasText: "adehq проверит лимит снова" });
    for (const [phase, at] of [
      ["before", before],
      ["after", after],
    ] as const) {
      if (phase === "after")
        await publishTerminal(page, { ...stopped, next_check_at: at });
      const expected = await page.evaluate(
        (value) =>
          new Intl.DateTimeFormat("ru", {
            dateStyle: "short",
            timeStyle: "short",
          }).format(new Date(value)),
        at,
      );
      await expect(line).toHaveCount(1);
      await expect(line).toContainText(expected);
      await line.scrollIntoViewIfNeeded();
      await expect(line).toBeInViewport({ ratio: 1 });
      await shot(page, {
        path: info.outputPath(`ade-1153-wait-${phase}-ru-${width}.png`),
        animations: "disabled",
      });
    }
  });
}
