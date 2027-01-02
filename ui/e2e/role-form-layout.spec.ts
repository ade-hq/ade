import { expect, test, type Locator, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import type { Result } from "../src/ipc/wire";
import {
  accounts,
  addControlCore,
  ago,
  mainAccount,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  answerWith,
  holdAnswers,
  publishEvent,
  releaseAnswers,
} from "./support/late-answer";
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

async function openForm(
  page: Page,
  language: "ru" | "en",
  catalogue = options,
  pm = true,
) {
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
  await answerWith(page, "account.model_options", catalogue);
  const add = words.team.roleForm.title;
  await page.getByRole("button", { name: add, exact: true }).click();
  const form = page.getByRole("form", { name: add, exact: true });
  if (pm) {
    await form
      .getByRole("combobox", { name: words.team.roleForm.who, exact: true })
      .click();
    await form.getByRole("option", { name: "PM" }).click();
  }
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
      ...(pm ? [field(words.answerLanguage.label)] : []),
      field(words.rolePermission.label),
    ],
  ];
  const server = form.getByRole("switch", {
    name: words.terminal.single.local.source,
  });
  await expect(server).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  return { form, server, rows, modelField, words, language, pm };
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
  for (const row of boxes) {
    for (const [index, current] of row.entries()) {
      expect.soft(current.y, "row controls line up").toBeCloseTo(row[0]!.y, 0);
      if (index > 0) {
        expect
          .soft(current.x, "the row has no stranded control")
          .toBeGreaterThan(row[index - 1]!.x);
      }
    }
  }

  if (form.pm) {
    const language = rows[2]![1]!;
    await expect
      .soft(language)
      .toHaveText(words.answerLanguage.inInterface[form.language]);
  } else {
    await expect(
      form.form.getByRole("combobox", {
        name: words.answerLanguage.label,
        exact: true,
      }),
    ).toHaveCount(0);
    const [sandbox, permission] = boxes[2]!;
    expect.soft(sandbox!.width).toBeCloseTo(permission!.width, 0);
    expect.soft(sandbox!.x).toBeCloseTo(first.x, 0);
    expect
      .soft(permission!.x + permission!.width)
      .toBeCloseTo(boxes[0]![1]!.x + boxes[0]![1]!.width, 0);
  }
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
  expect
    .soft(after[1]!.y - after[0]!.y, "the model's hint leaves effort in place")
    .toBeCloseTo(before[1]!.y - before[0]!.y, 0);
  await expect
    .soft(modelField.locator(".dropdown-value"))
    .toHaveAttribute("title", words.modelPicker.namedDefault(modelLabel));
  await modelField.click();
  await expect(
    form.form.getByRole("option", { name: modelLabel, exact: true }),
  ).toBeVisible();
}

test("@webkit the local server inputs and button have touch targets on a phone", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const { form, server, words } = await openForm(page, "en");
  await server.click();
  const local = words.terminal.single.local;
  const address = form.getByLabel(local.address, { exact: true });
  await expect(address).toHaveAccessibleDescription(local.example);
  for (const field of [
    address,
    form.getByLabel(local.key, { exact: true }),
    form.getByRole("button", { name: local.check, exact: true }),
  ]) {
    const bounds = await box(field);
    expect(bounds.height).toBeGreaterThanOrEqual(44);
    expect(bounds.x).toBeGreaterThanOrEqual(0);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(390);
  }
});

test("@webkit Add Role shows the whole model name at 900px", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 900, height: 900 });
  const { modelField } = await openForm(page, "ru");
  await modelField.scrollIntoViewIfNeeded();
  const size = await modelField.evaluate((button) => ({
    height: button.scrollHeight,
    width: button.scrollWidth,
    visibleHeight: button.clientHeight,
    visibleWidth: button.clientWidth,
  }));
  expect(size.height).toBeLessThanOrEqual(size.visibleHeight);
  expect(size.width).toBeLessThanOrEqual(size.visibleWidth);
  await shot(page, { path: info.outputPath("ru-900-add-role-model.png") });
});

test("@webkit the role form aligns its controls and keeps a changing hint under its field", async ({
  page,
}) => {
  const width = 900;
  await page.setViewportSize({ width, height: 900 });
  await measure(page, width, await openForm(page, "ru"));
});

test("@webkit the default worker's two profile controls fill their row", async ({
  page,
}) => {
  const width = 900;
  await page.setViewportSize({ width, height: 900 });
  await measure(page, width, await openForm(page, "ru", options, false));
});

test("@webkit the default model's account and launch-order warning are readable on a phone", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const view = await openForm(page, "en", {
    ...options,
    default_model_source: "account_settings",
  });
  const account = accounts.find((entry) => entry.id === mainAccount)!;
  const origin = en.modelPicker.defaultFromAccount(account.label);
  const sentence = en.modelPicker.defaultAccountSentence(
    modelLabel,
    account.label,
  );
  const hint = view.form.getByText(sentence, { exact: true });
  const status = view.form
    .locator(".model-catalog-status > [role=status]")
    .first();
  const warning = en.modelPicker.launchOrderDefault;
  await expect(hint).toBeVisible();
  expect((await box(hint)).y).toBeLessThan((await box(status)).y);
  await expect(view.modelField).toHaveAccessibleDescription(
    new RegExp(`from the settings of the account “${account.label}”`),
  );
  await expect(view.form.getByText(warning, { exact: true })).toBeVisible();
  await expect(view.modelField).toHaveAccessibleDescription(
    new RegExp(warning),
  );
  await view.modelField.scrollIntoViewIfNeeded();
  await shot(page, { path: info.outputPath("en-390-default-source.png") });
  await view.modelField.click();
  const defaultOption = view.form.getByRole("option", {
    name: `${en.modelPicker.namedDefault(modelLabel)}, ${origin}`,
    exact: true,
  });
  await expect(defaultOption).toBeVisible();
  await defaultOption.click();

  const accountField = view.rows[0]![1]!;
  await accountField.click();
  await view.form
    .getByRole("option", { name: account.label, exact: true })
    .click();
  await expect(view.form.getByText(warning, { exact: true })).toHaveCount(0);
  await expect(hint).toBeVisible();
});

test("@webkit a closed model field keeps its project default during a catalogue refresh", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 800, height: 600 });
  const projectOptions = {
    ...options,
    default_model_source: "project_settings",
  } as const;
  const { form, modelField, words } = await openForm(
    page,
    "en",
    projectOptions,
  );
  const origin = (name: string) =>
    form.getByText(words.modelPicker.defaultProjectSentence(name), {
      exact: true,
    });
  const refresh = form.getByRole("button", {
    name: words.modelPicker.refresh,
    exact: true,
  });
  const status = form.locator(".model-catalog-status");
  const check = async (name: string) => {
    await expect(form.getByText(/^List as of /)).toHaveCount(0);
    await expect(modelField).toHaveAttribute("aria-expanded", "false");
    await expect(modelField).toHaveText(words.modelPicker.namedDefault(name));
    const hint = origin(name);
    await expect(hint).toBeVisible();
    expect((await box(hint)).y).toBeLessThan((await box(status)).y);
  };

  await check(modelLabel);
  await refresh.scrollIntoViewIfNeeded();
  await shot(page, {
    path: info.outputPath("en-800-project-default-before-refresh.png"),
  });
  const catalog = { ...options.catalog!, fetched_at: ago(1) };
  await answerWith(page, "account.model_options_refresh", {
    ...options,
    default_model: "claude-haiku-5-5",
    default_model_source: "account_settings",
    catalog,
  });
  await answerWith(page, "account.model_options", {
    ...projectOptions,
    default_model: "claude-opus-5-6",
    catalog,
  });
  await holdAnswers(page, "account.model_options");
  await refresh.click();

  await answerIsLate(page);
  await expect(
    form.getByRole("button", {
      name: words.modelPicker.refreshing,
      exact: true,
    }),
  ).toBeDisabled();
  await check(modelLabel);
  await releaseAnswers(page);
  await expect(refresh).toBeEnabled();
  await check("Claude Opus 5.6");
  await shot(page, {
    path: info.outputPath("en-800-project-default-after-refresh.png"),
  });
});

test("@webkit a running tab shows its reported model and effort on a phone", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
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
    roles: roles.map((role) =>
      role.id === workerRole && role.control
        ? { ...role, control: { ...role.control, launch: null } }
        : role,
    ),
    terminals: [running],
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const header = page.locator(".terminal-head .role-tab-header");
  const details = header.getByRole("button", {
    name: `${ru.terminal.role.details}, ${ru.terminal.role.state.running}`,
    exact: true,
  });
  const facts = page.locator(".terminal-head .role-tab-facts");
  const defaults = facts.getByText(ru.modelPicker.defaultModelAndEffort, {
    exact: true,
  });
  await expect(details).toBeVisible();
  await expect(defaults).toHaveCount(1);
  await expect(defaults).toBeHidden();
  await expect(
    facts.getByText(ru.modelPicker.default, { exact: true }),
  ).toHaveCount(0);
  await shot(page, { path: info.outputPath("ru-390-tab-defaults.png") });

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
  await details.click();
  await expect(
    facts.getByText("Claude Haiku 5.5", { exact: true }),
  ).toBeVisible();
  await expect(
    facts.getByText(ru.modelPicker.levels.high, { exact: true }),
  ).toBeVisible();
  await expect(defaults).toHaveCount(0);
  await shot(page, { path: info.outputPath("ru-390-tab-observed.png") });
});
