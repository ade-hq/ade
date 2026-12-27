import { expect, test } from "@playwright/test";
import { addControlCore, teamId } from "./support/control-core";
import { shot } from "./support/core-build";
import { everythingWaits, storeId } from "./support/waiting-core";

const copy = {
  en: {
    proposals: "Proposals",
    decisions: "Decisions",
    withdrawn: "Withdrawn",
    importTitle: "Import team records",
    proposalsEmpty:
      "When a choice is yours, the team asks here: the options and buttons to answer. No questions yet.",
    decisionsEmpty:
      "What you decided is kept here in your own words. Agents read it, so they do not ask twice or forget. They write it down themselves. Nothing yet.",
    decisionRecording:
      "Decisions that the PM records from your talks appear here. If one is missing, ask the PM to record it.",
    withdrawnEmpty: "No withdrawn decisions.",
    importHint:
      "Bring in proposals and decisions your team kept in files before adehq.",
    answeredEmpty: "No proposals here.",
  },
  ru: {
    proposals: "Предложения",
    decisions: "Решения",
    withdrawn: "Отозванные",
    importTitle: "Импорт записей команды",
    proposalsEmpty:
      "Здесь команда спрашивает вас, когда выбрать должны вы: варианты и кнопки ответа. Пока вопросов нет.",
    decisionsEmpty:
      "Здесь записано, что вы решили, вашими словами. Агенты читают это, чтобы не спрашивать дважды и не забыть. Записывают они сами. Пока записей нет.",
    decisionRecording:
      "Здесь появятся решения, которые PM запишет из разговора с вами. Если какого-то нет, попросите PM его записать.",
    withdrawnEmpty: "Отозванных решений нет.",
    importHint:
      "Перенесите предложения и решения, которые команда вела в файлах до adehq.",
    answeredEmpty: "Здесь пока нет предложений.",
  },
} as const;

const captureFrames = process.env.ADE_OWNER_PAGES_FRAMES === "1";
const phone = { width: 390, height: 844 };
const locales = captureFrames ? (["en", "ru"] as const) : (["en"] as const);
const viewports = captureFrames
  ? [phone, { width: 800, height: 600 }, { width: 1200, height: 900 }]
  : [phone];

for (const locale of locales) {
  for (const viewport of viewports) {
    test(`@webkit owner records explain the empty lists in ${locale} at ${viewport.width}`, async ({
      page,
    }, info) => {
      const text = copy[locale];
      const fixture = everythingWaits();
      fixture.waiting.proposals = fixture.waiting.proposals.filter(
        (row) => row.project_id === storeId,
      );
      const [proposal] = fixture.waiting.proposals;
      if (!proposal)
        throw new Error("The populated proposals fixture is empty");
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        ...fixture,
        decisions: [],
      });
      await page.addInitScript(
        (language) => localStorage.setItem("ade.ui.language.v1", language),
        locale,
      );
      await page.setViewportSize(viewport);

      const prefix = `${locale}-${viewport.width}`;
      const save = async (state: string) => {
        if (!captureFrames) return;
        await shot(page, {
          path: info.outputPath(`${prefix}-${state}.png`),
          animations: "disabled",
        });
      };
      const ownerPages = page.locator(".owner-pages");
      const visible = (line: string) =>
        expect(ownerPages.getByText(line, { exact: true })).toBeVisible();

      await page.goto(`/?project=${teamId}&tab=agents&team=proposals`);
      await visible(text.proposalsEmpty);
      await expect(
        ownerPages.getByRole("button", { name: text.importTitle, exact: true }),
      ).toBeVisible();
      await visible(text.importHint);
      await save("proposals-empty");

      await ownerPages.getByRole("link", { name: text.decisions }).click();
      await visible(text.decisionsEmpty);
      await visible(text.decisionRecording);
      await visible(text.importHint);
      await save("decisions-empty");

      await ownerPages.getByRole("button", { name: text.withdrawn }).click();
      await visible(text.withdrawnEmpty);
      await expect(
        ownerPages.getByText(text.decisionsEmpty, { exact: true }),
      ).toHaveCount(0);
      await expect(
        ownerPages.getByText(text.decisionRecording, { exact: true }),
      ).toHaveCount(0);
      await save("withdrawn-empty");

      await page.goto(`/?project=${storeId}&tab=agents&team=proposals`);
      await visible(proposal.title);
      await visible(text.answeredEmpty);
      await expect(
        ownerPages.getByText(text.proposalsEmpty, { exact: true }),
      ).toHaveCount(0);
      await save("proposals-populated");
    });
  }
}
