// Probe only, never merged: what a deletion request shows, for the PM.
import { expect, test } from "@playwright/test";
import {
  addControlCore,
  eachReason,
  leadRole,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";

const long =
  "f-9001-reconciliation-report-for-regional-cooperatives-card-form-second-pass";

for (const [width, height] of [
  [390, 844],
  [800, 600],
] as const) {
  test(`probe-874 ${width}`, async ({ page }) => {
    const reasons = eachReason();
    const short = reasons.external_worktree;
    const named = {
      ...reasons.ignored_files,
      subject: {
        ...reasons.ignored_files.subject,
        worktree_path: `~/project/.worktrees/payments/${long}`,
      },
    };
    const reap = {
      ...short,
      id: "01a254bc-f780-7002-8002-5eed000000f2",
      requester: { kind: "cli" } as const,
      op: "role.reap",
      reasons: ["cli_write" as const],
      subject: { terms: {}, text: "dev-2, dev-3, dev-4, review" },
    };
    await page.setViewportSize({ width, height });
    await addControlCore(page, {
      available: true,
      approvals: [short, reap, named],
      sessions: [],
      consents: [],
      letters: { [named.id]: "unwoken" },
    });
    await page.goto(`/?project=${teamId}`);
    const card = page.getByRole("region", { name: "Ждёт вас" });
    const item = (id: string) => card.locator(`[data-approval="${id}"]`);
    await expect(card.locator(".approval-row")).toHaveCount(3);
    const shot = async (name: string) => {
      await page.waitForTimeout(500);
      await card.screenshot({
        path: `artifacts/probe-874/${String(width)}-${name}.png`,
      });
    };
    await shot("1-closed");
    await item(reap.id).locator(".approval-row").click();
    await shot("2-reap-open");
    await item(reap.id).locator(".approval-row").click();
    await item(named.id).locator(".approval-row").click();
    await item(named.id)
      .getByRole("button", { name: "Отклонить" })
      .evaluate((button) => button.scrollIntoView({ block: "center" }));
    const ci = () =>
      page.locator('.ov-cell[data-block="ci"]').evaluate((cell) => ({
        opacity: getComputedStyle(cell).opacity,
        top: Math.round(cell.getBoundingClientRect().top),
        height: Math.round(cell.getBoundingClientRect().height),
        playing: cell
          .getAnimations()
          .map((one) => [one.playState, Number(one.currentTime)]),
      }));
    console.log(width, "before the shot", JSON.stringify(await ci()));
    await page.screenshot({
      path: `artifacts/probe-874/${String(width)}-3-long-open.png`,
    });
    console.log(width, "after the shot", JSON.stringify(await ci()));
    await page.waitForTimeout(1000);
    console.log(width, "1000 ms later", JSON.stringify(await ci()));
    await page.screenshot({
      path: `artifacts/probe-874/${String(width)}-3c-long-open-settled.png`,
    });
    await item(named.id).locator(".approval-row").click();
    await item(short.id).locator(".approval-row").click();
    await item(short.id)
      .getByRole("button", { name: "Отклонить" })
      .evaluate((button) => button.scrollIntoView({ block: "center" }));
    await page.screenshot({
      path: `artifacts/probe-874/${String(width)}-3b-folder-open.png`,
    });
    await item(short.id).locator(".approval-row").click();
    await item(named.id).locator(".approval-row").click();
    await item(named.id)
      .getByRole("button", { name: "Разрешить", exact: true })
      .click();
    await expect(card.locator(".approval-kept")).toHaveCount(1);
    await shot("4-note");
    await item(short.id).locator(".approval-row").click();
    await item(short.id)
      .getByRole("button", { name: "Разрешить", exact: true })
      .click();
    await expect(page.locator(".notice")).toBeVisible();
    await page.screenshot({
      path: `artifacts/probe-874/${String(width)}-5-toast.png`,
    });
  });
}

test("probe-874 note with the lead's tab", async ({ page }) => {
  const reasons = eachReason();
  const named = {
    ...reasons.ignored_files,
    subject: {
      ...reasons.ignored_files.subject,
      worktree_path: `~/project/.worktrees/payments/${long}`,
    },
  };
  const worker = terminals.find((tab) => tab.id === workerTerminal)!;
  const lead = {
    ...worker,
    id: "01a254bc-f780-7002-8002-5eed000000aa",
    title: "Лид",
    title_user: "Лид",
    agent: { ...worker.agent!, role_id: leadRole },
  };
  await page.setViewportSize({ width: 390, height: 844 });
  await addControlCore(page, {
    available: true,
    approvals: [named],
    sessions: [],
    consents: [],
    terminals: [lead, { ...worker, position: 1 }],
    letters: { [named.id]: "unwoken" },
  });
  await page.goto(`/?project=${teamId}`);
  const card = page.getByRole("region", { name: "Ждёт вас" });
  await card.locator(`[data-approval="${named.id}"] .approval-row`).click();
  await card.getByRole("button", { name: "Разрешить", exact: true }).click();
  await expect(
    card.getByRole("button", { name: "Открыть терминал" }),
  ).toBeVisible();
  await page.waitForTimeout(500);
  await card.screenshot({ path: "artifacts/probe-874/390-4b-note-tab.png" });
});
