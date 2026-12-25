// ADE-862, control.md 5.2: a yes to an agent whose command has ended goes to a
// letter. The place of the card then says how that agent comes to read it, in
// one of four sentences, until «Понятно».
import { expect, test } from "@playwright/test";
import { addControlCore, eachReason, teamId } from "./support/control-core";

test(
  "a yes that goes to a letter stays said with how the agent reads it",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description: "a person presses and reads, so WebKit sees it at night",
    },
  },
  async ({ page }) => {
    const reasons = eachReason();
    // Newest first, as the card lists them.
    const answers = [
      [
        reasons.overage_account,
        "woken",
        "Разрешено. Агент получил письмо и повторит команду.",
      ],
      [
        reasons.api_account,
        "stopped",
        "Разрешено. Агент сейчас не запущен, повторит команду после запуска.",
      ],
      [
        reasons.external_worktree,
        "unwoken",
        "Разрешено. Напишите агенту, чтобы он продолжил: сам он письмо не заметит.",
      ],
      [
        reasons.ignored_files,
        "later",
        "Разрешено. Агент прочитает письмо, когда продолжит работу.",
      ],
    ] as const;
    await page.setViewportSize({ width: 390, height: 844 });
    await addControlCore(page, {
      available: true,
      approvals: answers.map(([approval]) => approval),
      sessions: [],
      consents: [],
      letters: Object.fromEntries(
        answers.map(([approval, letter]) => [approval.id, letter]),
      ),
    });
    await page.goto(`/?project=${teamId}`);
    const card = page.getByRole("region", { name: "Ждёт вас" });
    for (const [approval] of answers) {
      const item = card.locator(`[data-approval="${approval.id}"]`);
      await item.locator(".approval-row").click();
      await item
        .getByRole("button", { name: "Разрешить", exact: true })
        .click();
      await expect(item).toHaveCount(0);
    }

    // The rows are gone and the four lines stand, each with who asked.
    const kept = card.locator(".approval-kept");
    await expect(kept).toHaveCount(answers.length);
    for (const [index, [, letter, sentence]] of answers.entries()) {
      await expect(kept.nth(index)).toHaveAttribute("data-letter", letter);
      await expect(kept.nth(index).getByRole("status")).toContainText(sentence);
      await expect(kept.nth(index)).toContainText("Лид");
    }
    expect(
      await page.evaluate(
        () =>
          document.documentElement.scrollWidth -
          document.documentElement.clientWidth,
      ),
    ).toBe(0);

    await kept.first().getByRole("button", { name: "Понятно" }).click();
    await expect(kept).toHaveCount(answers.length - 1);
  },
);
