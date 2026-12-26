import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import type { Result } from "../src/ipc/wire";
import {
  addControlCore,
  ago,
  mainAccount,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import {
  addLateAnswers,
  answerWith,
  publishEvent,
} from "./support/late-answer";

const model = "claude-sonnet-5-5[1m]";
const label = "Claude Sonnet 5.5 (1M)";
const catalogue = {
  default_model: model,
  default_model_source: "account_settings",
  models: [
    { id: model, output_micros_per_mtok: null, efforts: ["high"] },
    { id: "claude-opus-5-6", output_micros_per_mtok: null, efforts: ["high"] },
  ],
  efforts: ["high"],
  catalog: {
    account_id: mainAccount,
    account_kind: "subscription",
    source: "vendor_client",
    fetched_at: ago(15),
    stale_at: null,
    published_on: null,
    refreshable: true,
    status: "ready",
    error: null,
  },
} satisfies Result<"account.model_options"> & {
  default_model_source: "account_settings";
};

const views = [
  ["ru", 390, 844],
  ["ru", 800, 600],
  ["ru", 900, 900],
  ["ru", 1200, 900],
  ["ru", 1440, 900],
  ["en", 800, 600],
  ["en", 1200, 900],
] as const;

for (const [locale, width, height] of views) {
  const name = `${locale}-${String(width)}x${String(height)}`;
  const tag = width === 390 ? "" : " @chromium @nightly-webkit";
  const words = locale === "ru" ? ru : en;

  test(`ADE-927 model origin in the role form, ${name}${tag}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height });
    await page.addInitScript(
      (language) => localStorage.setItem("ade.ui.language.v1", language),
      locale,
    );
    await addLateAnswers(page);
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      hooksQuestion: [],
    });
    await page.goto(`/?project=${teamId}&tab=agents`);
    await answerWith(page, "account.model_options", catalogue);
    const add = words.team.roleForm.title;
    await page.getByRole("button", { name: add, exact: true }).click();
    const form = page.getByRole("form", { name: add, exact: true });
    const modelField = form.getByRole("combobox", {
      name: words.modelPicker.model,
      exact: true,
    });
    await expect(modelField).toHaveText(words.modelPicker.namedDefault(label));
    await form.locator(".model-catalog-status").scrollIntoViewIfNeeded();
    await shot(page, {
      path: info.outputPath(`ade-927-${name}-default-source.png`),
    });
    await modelField.click();
    await expect(
      form.getByRole("option", { name: words.modelPicker.namedDefault(label) }),
    ).toBeVisible();
    await shot(page, {
      path: info.outputPath(`ade-927-${name}-default-list.png`),
    });
  });

  test(`ADE-927 model and effort in the terminal tab, ${name}${tag}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height });
    await page.addInitScript(
      (language) => localStorage.setItem("ade.ui.language.v1", language),
      locale,
    );
    const terminal = terminals.find((entry) => entry.id === workerTerminal)!;
    const running = {
      ...terminal,
      state: "running",
      agent: {
        ...terminal.agent!,
        model: null,
        effort: null,
        state: "running",
        session: { ...terminal.agent!.session, verification: "verified" },
      },
    } satisfies Common_Terminal;
    await addLateAnswers(page);
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      terminals: [running],
    });
    await page.goto(
      `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    );
    const header = page.locator(".terminal-head .role-tab-header");
    await expect(header).toBeVisible();
    if (height === 600)
      await header
        .getByRole("button", { name: words.terminal.role.details })
        .click();
    const facts = header
      .locator(".role-tab-facts")
      .filter({ hasText: words.modelPicker.default });
    await expect(facts).toBeVisible();
    await shot(page, {
      path: info.outputPath(`ade-927-${name}-tab-defaults.png`),
    });

    await publishEvent(page, "terminal.updated", 100, {
      terminal: {
        ...running,
        agent: {
          ...running.agent,
          observed_model: "claude-haiku-5-5",
          effort: "high",
        },
      },
    });
    await expect(
      header.getByText(words.modelPicker.levels.high, { exact: true }),
    ).toBeVisible();
    await shot(page, {
      path: info.outputPath(`ade-927-${name}-tab-observed.png`),
    });
  });
}
