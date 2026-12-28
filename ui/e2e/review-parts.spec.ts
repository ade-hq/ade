import { expect, test, type Page } from "@playwright/test";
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

type ReviewState = "pending" | "changes" | "approved";

function taskWithReviewParts(state: ReviewState): Common_TaskDetail {
  const task = everythingWaits().waiting.tasks[0]!;
  const subject = {
    kind: "commit",
    base: "a".repeat(40),
    head: task.head!,
  } as const;
  const holder = { kind: "role", role_id: leadRole } as const;
  const scopes = ["Проверка формы", "Проверка журнала"];
  if (state === "approved") scopes.push("Проверка данных");
  const reviews = scopes.map((scope, index): Common_TaskReviewReceipt => ({
    id: id(11 + index),
    task_id: task.id,
    assignment_id: id(21 + index),
    round: 2 + index,
    budget_round: 2,
    part: {
      id: `part-${index + 1}`,
      scope,
      paths: [["ui/", "docs/", "crates/"][index]!],
      position: index + 1,
      total: 3,
    },
    subject,
    by: holder,
    vendors: ["openai"],
    author_vendors: ["anthropic"],
    same_maker_id: null,
    verdict: state === "changes" && index === 0 ? "changes" : "approve",
    blocking: state === "changes" && index === 0 ? 1 : 0,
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
  }));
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
      verdict:
        state === "pending"
          ? null
          : state === "changes"
            ? "changes"
            : "approve",
      accepted_by: state === "approved" ? "review" : null,
      covers: state === "approved",
      parts: { round: 2, declared: 3, submitted: reviews.length },
    },
    reviews,
    assignments: [lost],
  };
}

async function openTask(page: Page, state: ReviewState, width: number) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "ru");
  });
  const task = taskWithReviewParts(state);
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
  const review = page.getByRole("region", { name: "Ревью", exact: true });
  await expect(review).toBeVisible();
  return review;
}

const round = "круг 2 из 3, частей 3";
const pending = `${round} · осталось проверить: 1`;

for (const width of [390, 1440]) {
  test(
    `two approved parts and one open part at ${width}px`,
    { tag: "@webkit" },
    async ({ page }, info) => {
      const review = await openTask(page, "pending", width);
      const toggle = review.locator(".task-part-toggle");
      if (width === 390) {
        if ((await toggle.getAttribute("aria-expanded")) === "true") {
          await toggle.click();
        }
        const summary = toggle.getByText(pending, { exact: true });
        await expect(summary).toBeVisible();
        await summary.scrollIntoViewIfNeeded();
        await page.evaluate(() => document.fonts.ready);
        expect(
          await summary.evaluate((element) => {
            const box = element.getBoundingClientRect();
            const range = document.createRange();
            range.selectNodeContents(element);
            return Array.from(range.getClientRects()).every(
              (line) => line.right <= box.right && line.bottom <= box.bottom,
            );
          }),
        ).toBe(true);
        await shot(page, {
          path: info.outputPath("review-parts-390-closed-ru.png"),
        });
        await toggle.click();
        await expect(toggle.getByText(pending, { exact: true })).toBeHidden();
      } else {
        await expect(review.locator(".team-card-head .team-badge")).toHaveCount(
          0,
        );
      }

      const log = review.getByRole("list", { name: "Круги ревью" });
      const lost = log.locator('[data-kind="no_answer"]');
      await expect(log.getByRole("listitem")).toHaveCount(3);
      await expect(
        lost.getByText("Попытка ревью", { exact: true }),
      ).toBeVisible();
      await expect(lost.locator(".team-badges .team-badge")).toHaveText(
        "без ответа",
      );

      const progress = review
        .locator(".task-part-body")
        .getByText(pending, { exact: true });
      await review.evaluate((element) =>
        element.scrollIntoView({ block: "start" }),
      );
      await expect(progress).toBeInViewport();
      await expect(lost).toBeInViewport();
      await shot(page, {
        path: info.outputPath(`review-parts-${width}-ru.png`),
      });
    },
  );
}

test(
  "a request for changes stands while another part is open",
  { tag: "@webkit" },
  async ({ page }) => {
    const review = await openTask(page, "changes", 1440);
    await expect(review.locator(".team-card-head .team-badge")).toHaveText(
      "нужны правки",
    );
    await expect(review.getByText(pending, { exact: true })).toBeVisible();
  },
);

test(
  "the review says approved when all three parts pass",
  { tag: "@webkit" },
  async ({ page }) => {
    const review = await openTask(page, "approved", 1440);
    await expect(review.locator(".team-card-head .team-badge")).toHaveText(
      "одобрено",
    );
    await expect(review.getByText(round, { exact: true })).toBeVisible();
    await expect(
      review.getByText("осталось проверить", { exact: false }),
    ).toHaveCount(0);
  },
);
