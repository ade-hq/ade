// A request to delete names what it deletes: the folder of a worktree in the
// closed row, the agents of a reap in the row and under «Кого убрать».
import { expect, test } from "@playwright/test";
import { addControlCore, eachReason, teamId } from "./support/control-core";

const longFolder =
  "f-9001-reconciliation-report-for-regional-cooperatives-card-form-second-pass";

test(
  "the closed row of a deletion names what goes",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description: "a person reads and presses, so WebKit sees it at night",
    },
  },
  async ({ page }) => {
    const reasons = eachReason();
    const folder = reasons.external_worktree;
    // An older core sends no folder.
    const unnamed = {
      ...reasons.ignored_files,
      subject: { ...reasons.ignored_files.subject, worktree_path: undefined },
    };
    const reap = {
      ...folder,
      id: "01a254bc-f780-7002-8002-5eed000000f2",
      requester: { kind: "cli" } as const,
      op: "role.reap",
      reasons: ["cli_write" as const],
      subject: { terms: {}, text: "dev-2, dev-3, dev-4" },
    };
    await page.setViewportSize({ width: 390, height: 844 });
    await addControlCore(page, {
      available: true,
      approvals: [folder, reap, unnamed],
      sessions: [],
      consents: [],
    });
    await page.goto(`/?project=${teamId}`);
    const card = page.getByRole("region", { name: "Ждёт вас" });
    const item = (id: string) => card.locator(`[data-approval="${id}"]`);
    await expect(item(folder.id).locator(".approval-what")).toHaveText(
      "Удалить worktree payments-hotfix",
    );
    await expect(item(unnamed.id).locator(".approval-what")).toHaveText(
      "Удалить worktree",
    );
    await expect(item(reap.id).locator(".approval-what")).toHaveText(
      "Убрать закончивших: Разработчик 2, dev-3 и ещё 1",
    );
    await item(reap.id).locator(".approval-row").click();
    await expect(item(reap.id)).toContainText("Кого убрать");
    await expect(item(reap.id)).toContainText("Разработчик 2, dev-3, dev-4");
    await expect(item(reap.id)).not.toContainText("Текст задания");
    await item(folder.id).locator(".approval-row").click();
    await item(folder.id)
      .getByRole("button", { name: "Разрешить", exact: true })
      .click();
    await expect(page.locator(".notice")).toContainText(
      "Удалить worktree payments-hotfix",
    );
  },
);

for (const [width, height] of [
  [390, 844],
  [800, 600],
] as const) {
  test(
    `a long folder name stands whole in the closed row at ${width}`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description: "the card asks for the phone and the smallest window",
      },
    },
    async ({ page }) => {
      const reasons = eachReason();
      const request = {
        ...reasons.external_worktree,
        subject: {
          ...reasons.external_worktree.subject,
          worktree_path: `~/project/.worktrees/payments/${longFolder}`,
        },
      };
      await page.setViewportSize({ width, height });
      await addControlCore(page, {
        available: true,
        approvals: [request],
        sessions: [],
        consents: [],
      });
      await page.goto(`/?project=${teamId}`);
      const what = page.locator(
        `[data-approval="${request.id}"] .approval-what`,
      );
      await expect(what).toHaveText(`Удалить worktree ${longFolder}`);
      expect(
        await what.evaluate(
          (element) =>
            element.scrollWidth <= element.clientWidth &&
            element.scrollHeight <= element.clientHeight &&
            document.documentElement.scrollWidth <=
              document.documentElement.clientWidth,
        ),
      ).toBe(true);
    },
  );
}
