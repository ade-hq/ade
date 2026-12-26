import { expect, test, type Locator, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Result } from "../src/ipc/wire";
import {
  addControlCore,
  ago,
  mainAccount,
  teamId,
} from "./support/control-core";
import { addLateAnswers, answerWith } from "./support/late-answer";
import { shot } from "./support/core-build";

const model = "claude-sonnet-5-5[1m]";
const modelLabel = "Claude Sonnet 5.5 (1M)";
const options: Result<"account.model_options"> = {
  default_model: model,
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
};

async function openForm(page: Page, language: "ru" | "en") {
  const words = language === "ru" ? ru : en;
  await page.addInitScript(
    (locale) => localStorage.setItem("ade.ui.language.v1", locale),
    language,
  );
  await addLateAnswers(page);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    hooksQuestion: [],
    clients: [
      {
        client: "open_code2",
        installed: true,
        program: null,
        version: null,
        home_variable: null,
        default_home: "/home/user/.config/opencode",
        multi_account: true,
        checked_at: ago(1),
        local_server: { platform: "linux", qualified: true, versions: "2.5.1" },
      },
    ],
  });
  await page.goto(`/?project=${teamId}&tab=agents`);
  await answerWith(page, "account.model_options", options);
  const add = words.team.roleForm.title;
  await page.getByRole("button", { name: add, exact: true }).click();
  const form = page.getByRole("form", { name: add, exact: true });
  const field = (name: string) =>
    form.getByRole("combobox", { name, exact: true });
  const modelField = field(words.modelPicker.model);
  await expect(modelField).toHaveText(
    words.modelPicker.namedDefault(modelLabel),
  );
  const rows = [
    [field(words.terminal.single.client), field(words.terminal.single.account)],
    [modelField, field(words.modelPicker.effort)],
    [
      field(words.worktreeSandbox.label),
      field(words.answerLanguage.label),
      field(words.rolePermission.label),
    ],
  ];
  const server = form.getByRole("switch", {
    name: words.terminal.single.local.source,
  });
  await expect(server).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  return { form, server, rows, modelField, words };
}

async function box(field: Locator) {
  const result = await field.boundingBox();
  if (!result)
    throw new Error(`No box for ${await field.getAttribute("aria-label")}`);
  return result;
}

async function measure(
  page: Page,
  width: number,
  form: Awaited<ReturnType<typeof openForm>>,
) {
  const { rows, server, modelField, words } = form;
  const boxes = await Promise.all(rows.map((row) => Promise.all(row.map(box))));
  const serverBox = await box(server);
  const all = boxes.flat();
  const first = all[0]!;
  for (const field of all) {
    expect
      .soft(field.height, "fields have one touch-target height")
      .toBe(first.height);
    expect.soft(field.height).toBeGreaterThanOrEqual(44);
    expect.soft(field.x).toBeGreaterThanOrEqual(0);
    expect.soft(field.x + field.width).toBeLessThanOrEqual(width);
  }
  expect
    .soft(serverBox.x + serverBox.width, "the switch is at the right edge")
    .toBeCloseTo(Math.max(...all.map((field) => field.x + field.width)), 0);
  if (width === 390) {
    for (const [index, current] of all.entries()) {
      expect.soft(current.x).toBeCloseTo(first.x, 0);
      expect.soft(current.width).toBeCloseTo(first.width, 0);
      if (index > 0)
        expect
          .soft(current.y)
          .toBeGreaterThanOrEqual(all[index - 1]!.y + all[index - 1]!.height);
    }
  } else {
    for (const row of boxes) {
      for (const [index, current] of row.entries()) {
        expect
          .soft(current.y, "row controls line up")
          .toBeCloseTo(row[0]!.y, 0);
        if (index > 0)
          expect
            .soft(current.x, "the row has no stranded control")
            .toBeGreaterThan(row[index - 1]!.x);
      }
    }
  }

  const language = rows[2]![1]!;
  await expect
    .soft(language)
    .toHaveAccessibleDescription(
      words.answerLanguage.fromProgram("Claude Code"),
    );
  const refresh = form.form.getByRole("button", {
    name: words.modelPicker.refresh,
    exact: true,
  });
  await refresh.scrollIntoViewIfNeeded();
  const before = await Promise.all(rows[1]!.map(box));
  await answerWith(page, "account.model_options_refresh", {
    ...options,
    catalog: { ...options.catalog!, status: "offline" },
  });
  await refresh.click();
  await expect(
    form.form.getByText(words.modelPicker.offline, { exact: true }),
  ).toBeVisible();
  await expect(modelField).toHaveAccessibleDescription(
    new RegExp(words.modelPicker.offline),
  );
  const after = await Promise.all(rows[1]!.map(box));
  expect.soft(after[0]!.height).toBe(before[0]!.height);
  if (width !== 390) {
    expect
      .soft(
        after[1]!.y - after[0]!.y,
        "the model's hint leaves effort in place",
      )
      .toBeCloseTo(before[1]!.y - before[0]!.y, 0);
  }
  await expect
    .soft(modelField.locator(".dropdown-value"))
    .toHaveAttribute("title", words.modelPicker.namedDefault(modelLabel));
  await modelField.click();
  await expect(
    form.form.getByRole("option", { name: modelLabel, exact: true }),
  ).toBeVisible();
}

test.describe.configure({ mode: "parallel" });

const viewports = [
  { width: 800, height: 600 },
  { width: 900, height: 900 },
  { width: 1200, height: 900 },
  { width: 1440, height: 900 },
  { width: 390, height: 844 },
];

for (const viewport of viewports) {
  for (const language of ["ru", "en"] as const) {
    for (const engine of viewport.width === 390
      ? ["chromium", "webkit"]
      : ["chromium"]) {
      const name = `${language}-${viewport.width}x${viewport.height}`;
      test(`@${engine} role form frames and geometry ${name}`, async ({
        page,
      }, info) => {
        await page.setViewportSize(viewport);
        const open = await openForm(page, language);
        const frame = async (state: string) =>
          shot(page, {
            path: info.outputPath(`${name}-${state}.png`),
            animations: "disabled",
          });
        const top = async () =>
          open.server.evaluate((element) => {
            element
              .closest("label")
              ?.scrollIntoView({ block: "start", behavior: "instant" });
          });
        await top();
        await frame("server-off");
        await open.server.click();
        const local = open.words.terminal.single.local;
        const address = open.form.getByLabel(local.address, { exact: true });
        await expect(address).toBeVisible();
        await expect.soft(address).toHaveAccessibleDescription(local.example);
        for (const field of [
          address,
          open.form.getByLabel(local.key, { exact: true }),
          open.form.getByRole("button", { name: local.check, exact: true }),
        ]) {
          const bounds = await box(field);
          expect
            .soft(bounds.height, "local server touch target")
            .toBeGreaterThanOrEqual(44);
          expect.soft(bounds.x).toBeGreaterThanOrEqual(0);
          expect
            .soft(bounds.x + bounds.width)
            .toBeLessThanOrEqual(viewport.width);
        }
        await top();
        await frame("server-on");
        await open.server.click();
        await expect(open.modelField).toHaveText(
          open.words.modelPicker.namedDefault(modelLabel),
        );
        await measure(page, viewport.width, open);
        await frame("model-list");
      });
    }
  }
}
