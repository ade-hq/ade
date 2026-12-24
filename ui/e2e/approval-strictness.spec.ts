// ADE-691: the card on which the person allows or declines the step that a PM
// proposes for a branch (docs/contracts/strictness.md 4). One press on it lets
// agents there touch money and data without a question.
import { expect, test } from "@playwright/test";
import type {
  Common_ControlApproval,
  Common_StrictnessStep,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  ahead,
  controlRequests,
  teamId,
} from "./support/control-core";

const proposal = (
  serial: number,
  branch: string,
  from: Common_StrictnessStep | null,
  step: Common_StrictnessStep | null,
  words: string,
  project: Common_StrictnessStep | null = null,
): Common_ControlApproval => ({
  id: `01a254bc-f780-7005-8005-00000000069${String(serial)}`,
  project_id: teamId,
  requester: {
    kind: "role",
    role_id: "01a254bc-f780-7002-8002-000000000691",
    key: "pm",
    title: "PM",
  },
  op: "strictness.set",
  reasons: ["strictness"],
  subject: {
    terms: {
      strictness: {
        branch,
        from,
        before: from ?? project,
        step,
        after: step ?? project,
      },
    },
    branch,
    text: words,
    text_truncated: false,
  },
  state: "pending",
  created_at: ago(serial),
  expires_at: ahead(12 * 60 - serial),
  decided_at: null,
});

const loose = proposal(
  1,
  "payments/test-server",
  null,
  "draft",
  "На тестовом сервере делайте сразу, там можно ломать.",
  "usual",
);
const strict = proposal(
  2,
  "payments/card-form",
  null,
  "careful",
  "Форму карты проверяйте как следует.",
);

// The branch goes by the project's step again, and that one is loose.
const away = proposal(
  4,
  "payments/refunds",
  "usual",
  null,
  "Для возвратов ничего отдельного, пусть будет как везде.",
  "draft",
);

const sameMaker: Common_ControlApproval = {
  ...strict,
  id: "01a254bc-f780-7005-8005-000000000693",
  requester: {
    kind: "role",
    role_id: "01a254bc-f780-7002-8002-000000000692",
    key: "lead",
    title: "Лид",
  },
  op: "task.dispatch",
  subject: {
    terms: {},
    role_key: "review",
    role_title: "Ревьюер",
    same_maker: {
      task_id: "01a254bc-f780-7006-8006-000000000693",
      key: "F-412",
      title: "Возврат оплаты по карте",
      vendors: ["anthropic"],
      why: "У второго аккаунта лимит до утра, а возврат нужен сегодня.",
    },
  },
};

for (const width of [390, 1440])
  test(
    `a proposed step is read, allowed and declined at ${String(width)}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "the branch, the two steps and the warning stand in columns that a phone and a desktop wrap differently",
      },
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addControlCore(page, {
        available: true,
        approvals: [loose, strict, sameMaker, away],
        sessions: [],
        consents: [],
      });
      await page.goto(`/?project=${teamId}`);
      const waiting = page.getByRole("region", { name: "Ждёт вас" });
      const card = ({ id }: Common_ControlApproval) =>
        waiting.locator(`[data-approval="${id}"]`);
      const facts = (of: Common_ControlApproval) =>
        card(of).locator(".approval-facts");
      const warning = "данные могут пропасть";

      // Closed, the row names the branch and the step whole.
      const row = card(loose).locator(".approval-row");
      await expect(row).toContainText("PM");
      await expect(row.locator(".approval-tags")).toHaveText("строгость");
      const what = row.locator(".approval-what");
      await expect(what).toHaveText(
        "Строгость ветки «payments/test-server»: Черновик",
      );
      expect(
        await what.evaluate(
          (element) => element.scrollWidth <= element.clientWidth,
        ),
      ).toBe(true);

      await row.click();
      await expect(facts(loose)).toContainText("как у проекта (Обычно)");
      await expect(facts(loose)).toContainText("Черновик");
      await expect(card(loose)).toContainText(
        "На тестовом сервере делайте сразу, там можно ломать.",
      );
      await expect(card(loose)).toContainText(warning);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await page.evaluate(() => document.fonts.ready);
      await shot(card(loose), {
        path: info.outputPath(`proposal-draft-${String(width)}.png`),
        animations: "disabled",
      });
      await card(loose).getByRole("button", { name: "Разрешить" }).click();
      await expect(card(loose)).toHaveCount(0);

      await card(strict).locator(".approval-row").click();
      await expect(facts(strict)).toContainText("не выбрана");
      await expect(facts(strict)).toContainText("Тщательно");
      await expect(card(strict)).not.toContainText(warning);
      await shot(card(strict), {
        path: info.outputPath(`proposal-careful-${String(width)}.png`),
        animations: "disabled",
      });
      await card(strict).getByRole("button", { name: "Отклонить" }).click();
      await expect(card(strict)).toHaveCount(0);

      await expect(card(away).locator(".approval-what")).toHaveText(
        "Строгость ветки «payments/refunds»: как у проекта (Черновик)",
      );
      await card(away).locator(".approval-row").click();
      await expect(facts(away)).toContainText("как у проекта (Черновик)");
      await expect(card(away)).toContainText(warning);
      await shot(card(away), {
        path: info.outputPath(`proposal-away-${String(width)}.png`),
        animations: "disabled",
      });

      // A review by the maker of the work stands on the same card.
      await expect(card(sameMaker).locator(".approval-what")).toHaveText(
        "Проверка F-412 моделью того же производителя",
      );
      await card(sameMaker).locator(".approval-row").click();
      await expect(facts(sameMaker)).toContainText("Возврат оплаты по карте");
      await expect(facts(sameMaker)).toContainText("Anthropic");
      await expect(card(sameMaker)).toContainText("лимит до утра");
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(card(sameMaker), {
        path: info.outputPath(`same-maker-${String(width)}.png`),
        animations: "disabled",
      });

      expect(
        (await controlRequests(page)).filter(({ op }) => !op.endsWith(".list")),
      ).toEqual([
        {
          op: "control.approval.decide",
          args: { approval_id: loose.id, decision: "approve" },
        },
        {
          op: "control.approval.decide",
          args: { approval_id: strict.id, decision: "deny" },
        },
      ]);
    },
  );
