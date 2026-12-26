// ADE-862, control.md 5.2: a yes to an agent whose command has ended goes to a
// letter. The place of the card then says how that agent comes to read it, in
// one of four sentences, until «Понятно». Where the person has to write to the
// agent or start it, the sentence has «Открыть терминал», to that agent's tab.
import { expect, test } from "@playwright/test";
import {
  addControlCore,
  eachReason,
  leadRole,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";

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
      // The same sentence as the press before it.
      [
        {
          ...reasons.ignored_files,
          id: "01a254bc-f780-7002-8002-5eed000000f1",
        },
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
    await expect(card.locator(`[data-approval]`).first()).toBeVisible();
    // A screen reader follows the region that stands before the first press.
    await page.locator(".notice-region").evaluate((region) => {
      const heard: string[] = [];
      new MutationObserver((changes) => {
        for (const node of changes.flatMap((change) => [...change.addedNodes]))
          if (node instanceof HTMLElement && "announced" in node.dataset)
            heard.push(node.textContent ?? "");
      }).observe(region, { childList: true });
      Object.assign(window, { heard });
    });
    for (const [approval] of answers) {
      const item = card.locator(`[data-approval="${approval.id}"]`);
      await item.locator(".approval-row").click();
      await item
        .getByRole("button", { name: "Разрешить", exact: true })
        .click();
      await expect(item).toHaveCount(0);
    }

    // Each press was said once, the last two with the same words.
    await expect
      .poll(() =>
        page.evaluate(() => (window as unknown as { heard: string[] }).heard),
      )
      .toEqual(answers.map(([, , sentence]) => sentence));
    await expect(card.getByRole("heading", { name: "Ждёт вас" })).toBeFocused();

    // The rows are gone and the lines stand, each with who asked, none live.
    const kept = card.locator(".approval-kept");
    await expect(kept).toHaveCount(answers.length);
    for (const [index, [, letter, sentence]] of answers.entries()) {
      await expect(kept.nth(index)).toHaveAttribute("data-letter", letter);
      await expect(kept.nth(index)).toContainText(sentence);
      await expect(kept.nth(index).getByRole("status")).toHaveCount(0);
      await expect(kept.nth(index)).toContainText("Лид");
    }
    // The lead that asked has no tab here, so no sentence offers one.
    await expect(
      card.getByRole("button", { name: "Открыть терминал" }),
    ).toHaveCount(0);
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

for (const [from, url] of [
  ["the project", `/?project=${teamId}`],
  ["the page of all projects", "/?section=overview"],
] as const) {
  test(
    `«Открыть терминал» opens the tab of that agent, from ${from}`,
    {
      tag: "@nightly-webkit",
      annotation: {
        type: "why-engines",
        description: "a person presses and reads, so WebKit sees it at night",
      },
    },
    async ({ page }) => {
      const reasons = eachReason();
      const approvals = [reasons.overage_account, reasons.api_account].map(
        (approval) => ({
          ...approval,
          requester: {
            kind: "role",
            role_id: workerRole,
            key: "dev-2",
            title: "Разработчик 2",
          } as const,
        }),
      );
      const [first, second] = approvals;
      const worker = terminals.find((tab) => tab.id === workerTerminal)!;
      // Another agent's tab stands first, so the press has to choose.
      const other = {
        ...worker,
        id: "01a254bc-f780-7002-8002-5eed000000aa",
        title: "Лид",
        title_user: "Лид",
        agent: { ...worker.agent!, role_id: leadRole },
      };
      await page.setViewportSize({ width: 390, height: 844 });
      await addControlCore(page, {
        available: true,
        approvals,
        sessions: [],
        consents: [],
        terminals: [other, { ...worker, position: 1 }],
        letters: { [first!.id]: "unwoken", [second!.id]: "stopped" },
      });
      await page.goto(url);
      for (const approval of approvals) {
        const item = page.locator(`[data-approval="${approval.id}"]`);
        await item.locator(".approval-row").click();
        await item
          .getByRole("button", { name: "Разрешить", exact: true })
          .click();
        await expect(item).toHaveCount(0);
      }
      await expect(
        from === "the project"
          ? page.getByRole("heading", { name: "Ждёт вас" })
          : page.locator("#section-title"),
      ).toBeFocused();
      // Both sentences that leave the person something to do have the button.
      const open = page
        .locator(".approval-kept")
        .getByRole("button", { name: "Открыть терминал" });
      await expect(open).toHaveCount(2);
      await open.first().click();
      await expect(page).toHaveURL(new RegExp(`project=${teamId}`));
      await expect(
        page.locator(`[role="tab"][data-terminal="${workerTerminal}"]`),
      ).toHaveAttribute("aria-selected", "true");
    },
  );
}
