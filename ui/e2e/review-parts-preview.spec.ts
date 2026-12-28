import { expect, test } from "@playwright/test";
import type {
  Common_TaskAssignment,
  Common_TaskDetail,
  Common_TaskReviewReceipt,
} from "../src/ipc/wire.generated";
import { addControlCore, ago, leadRole, teamId } from "./support/control-core";
import { shot } from "./support/core-build";
import { everythingWaits, nothingWaits } from "./support/waiting-core";

const id = (number: number) =>
  `01a254bc-f780-7523-8523-${String(number).padStart(12, "0")}`;

function taskWithReviewParts(): Common_TaskDetail {
  const task = everythingWaits().waiting.tasks[0]!;
  const subject = {
    kind: "commit",
    base: "a".repeat(40),
    head: task.head!,
  } as const;
  const holder = { kind: "role", role_id: leadRole } as const;
  const reviews = ["Проверка формы", "Проверка журнала"].map(
    (scope, index): Common_TaskReviewReceipt => ({
      id: id(11 + index),
      task_id: task.id,
      assignment_id: id(21 + index),
      round: 2,
      budget_round: 2,
      part: {
        id: `part-${index + 1}`,
        scope,
        paths: [index === 0 ? "ui/" : "docs/"],
        position: index + 1,
        total: 3,
      },
      subject,
      by: holder,
      vendors: ["openai"],
      author_vendors: ["anthropic"],
      same_maker_id: null,
      verdict: "approve",
      blocking: 0,
      minor: 0,
      finding_ids: [],
      files: null,
      report: {
        report_id: id(31 + index),
        bytes: 0,
        sha256: "b".repeat(64),
        kept: false,
      },
      at: ago(9 - index),
    }),
  );
  const lost: Common_TaskAssignment = {
    id: id(20),
    task_id: task.id,
    parent_id: null,
    holder,
    purpose: "review",
    attempt: 1,
    by: { kind: "owner" },
    note: null,
    subject,
    continues: null,
    same_maker_id: null,
    state: "ended",
    end: { reason: "taken_over", at: ago(20) },
    worker_ended: null,
    generations: [],
    started_at: ago(30),
  };
  return {
    ...task,
    max_review_rounds: 3,
    review: {
      rounds_used: 2,
      max_rounds: 3,
      verdict: "approve",
      accepted_by: null,
      covers: false,
      parts: { round: 2, declared: 3, submitted: 2 },
    },
    reviews,
    assignments: [lost],
  };
}

for (const width of [390, 1440]) {
  test(`Russian task review with a lost attempt at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "ru");
    });

    const task = taskWithReviewParts();
    const setup = nothingWaits();
    setup.waiting.tasks = [task];
    await addControlCore(page, {
      ...setup,
      available: true,
      sessions: [],
      consents: [],
    });
    await page.goto(`/?project=${teamId}&tab=tasks`);
    await page
      .getByRole("button", { name: `${task.key} ${task.title}`, exact: true })
      .click();

    const review = page.locator(".task-review");
    const folded = review.locator('.task-part-toggle[aria-expanded="false"]');
    await expect(review).toBeVisible();
    if (await folded.isVisible()) await folded.click();
    const log = review.getByRole("list", { name: "Круги ревью" });
    const lost = log.locator('[data-kind="no_answer"]');
    await expect(log.getByRole("listitem")).toHaveCount(3);
    await expect(
      lost.getByText("Попытка ревью", { exact: true }),
    ).toBeVisible();
    await expect(lost.getByText("без ответа", { exact: true })).toBeVisible();
    const progress = review.getByText(
      "круг 2 из 3, частей 3 · осталось проверить: 1",
      { exact: true },
    );
    await expect(progress).toBeVisible();
    await review.evaluate((element) =>
      element.scrollIntoView({ block: "start" }),
    );
    await expect(progress).toBeInViewport();
    await expect(lost).toBeInViewport();
    await shot(page, { path: info.outputPath(`review-parts-${width}-ru.png`) });
  });
}
