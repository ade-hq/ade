import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Accounts_import_preview_args,
  Accounts_import_preview_result as Preview,
  Accounts_import_receipt as Receipt,
} from "../src/ipc/wire.generated";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";

type Locale = "en" | "ru";
type Role = Preview["roles"][number];
type Setup = FixtureBuild & {
  locale: Locale;
  /** The answers to the previews in order; the last one repeats. */
  previews: Preview[];
  /** The answers to the confirmations in order; a string is a refusal's reason. */
  receipts: (Receipt | string)[];
};

const widths = [390, 1024, 1200, 1440];
const locales: Locale[] = ["en", "ru"];

function bridge(setup: Setup) {
  const epoch = "01a254bc-f780-7000-8000-5eed00000000";
  const core = {
    version: "0.1.0",
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: "2026-12-23T02:00:00.000Z",
  };
  const limits = {
    max_frame_bytes: 4194304,
    max_inflight: 64,
    max_input_bytes: 65536,
    input_queue_bytes: 1048576,
    max_snapshot_bytes: 2097152,
    max_outbound_bytes: 16777216,
    journal_events: 10000,
    journal_ms: 600000,
    max_sub_pending: 2000,
    hello_timeout_ms: 5000,
  };
  const status = {
    core,
    limits,
    store: {
      state: "ok",
      schema_version: 21,
      path: "/fixture/ade.sqlite3",
      last_backup: null,
    },
    environment: {
      source: "inherited",
      warning: null,
      read_at: core.started_at,
    },
    git: { available: true, version: null },
    projects_root: "/fixture",
  };
  const callbacks = new Map<number, (message: unknown) => void>();
  const asked: unknown[] = [];
  let channel: ((message: unknown) => void) | undefined;
  let nextCallback = 0;
  let index = 0;
  let files = 0;
  let previews = 0;
  let confirmations = 0;
  function send(frame: object) {
    const payload = new TextEncoder().encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  }
  function answer(id: number, op: string, args: unknown) {
    const reply = (result: object) =>
      send({ t: "res", id, ev: 1, ok: true, result });
    const refuse = (code: string, details: object) =>
      send({
        t: "res",
        id,
        ev: 1,
        ok: false,
        error: {
          code,
          message: "Fixture refusal",
          retryable: false,
          admitted: false,
          details,
        },
      });
    switch (op) {
      case "core.status":
        return reply(status);
      case "events.subscribe":
        return reply({
          sub: 1,
          cursor: { epoch, ev: 1 },
          snapshot: {
            core: status,
            projects: [],
            terminals: [],
            operations: [],
            worktrees: [],
            accounts: [],
          },
        });
      case "account.detect":
        return reply({ clients: [], candidates: [] });
      case "account.client_icons":
        return reply({ icons: [] });
      case "account.list":
        return reply({ accounts: [] });
      case "terminal.list":
        return reply({ terminals: [] });
      case "worktree.list":
        return reply({ worktrees: [] });
      case "account.import.preview": {
        asked.push(args);
        const shown =
          setup.previews[Math.min(previews, setup.previews.length - 1)];
        previews += 1;
        return reply({
          ...shown,
          preview_id: `01a254bc-f780-7000-8000-${String(previews).padStart(12, "0")}`,
        });
      }
      case "account.import.confirm": {
        const receipt =
          setup.receipts[Math.min(confirmations, setup.receipts.length - 1)];
        confirmations += 1;
        return typeof receipt === "object"
          ? reply(receipt)
          : refuse("conflict", { reason: receipt });
      }
      case "account.import.cancel":
        return reply({});
      default:
        return refuse("unsupported", {});
    }
  }
  Object.assign(window, {
    isTauri: true,
    __ADE_DESKTOP__: { locale: setup.locale, ownFrame: false },
    ADE_IMPORT_ASKED: asked,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        const id = ++nextCallback;
        callbacks.set(id, callback);
        return id;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        if (command === "desktop_build") return setup.desktop;
        if (command === "plugin:dialog|open")
          return files++ ? "/fixture/compact.json" : "/fixture/accounts.json";
        if (command === "core_open") {
          channel = callbacks.get(
            (args as { channel: { id: number } }).channel.id,
          );
          return { conn: 1 };
        }
        if (command !== "core_send") return null;
        const frame = JSON.parse(
          new TextDecoder().decode((args as Uint8Array).subarray(1)),
        ) as { t: string; id: number; op: string; args: unknown };
        if (frame.t === "hello")
          send({
            t: "welcome",
            protocol: 1,
            core,
            limits,
            features: ["agents", "accounts"],
            principal: { kind: "owner", via: "peer" },
            grants: [{ ops: ["*"], scope: { kind: "all" } }],
          });
        if (frame.t === "req") answer(frame.id, frame.op, frame.args);
        return null;
      },
    },
  });
}

const project = "01a254bc-f780-7000-8000-5eed00000001";
const account = "source:0";
const base: Preview = {
  preview_id: "01a254bc-f780-7000-8000-5eed00000002",
  ready: false,
  accounts: [
    {
      source_id: "work",
      label: "work",
      client: "codex",
      home: "/fixture/codex-work",
      disposition: "reuse",
      issue: null,
      review: false,
      replacement_required: false,
      paused: false,
      kind: "subscription",
      overage: "none",
      current_ceiling: null,
      switch_ceiling: null,
      ceiling: null,
      is_default: true,
    },
  ],
  pins: [],
  roles: [],
  projects: [{ id: project, name: "Fixture project" }],
  account_options: [
    {
      selection: account,
      label: "work",
      client: "codex",
      home: "/fixture/codex-work",
    },
  ],
  not_imported: [],
};

function role(title: string, key: string, fields: Partial<Role>): Role {
  return {
    title,
    session_id: `fixture-session-${key}`,
    source_revision: "a".repeat(64),
    key,
    seat: "worker",
    disposition: "new",
    issue: null,
    project_id: project,
    suggested_account: null,
    selected_account: null,
    ...fields,
  };
}

function words(locale: Locale) {
  const ru = locale === "ru";
  return {
    title: ru ? "Импорт настроек роутера" : "Import router settings",
    preview: ru ? "Предпросмотр" : "Preview",
    review: ru ? "Проверить выбор" : "Review choices",
    confirm: ru ? "Подтвердить импорт" : "Confirm import",
    holds: ru ? /временные паузы/ : /active timed holds/,
    take: ru ? "Взять из роутера" : "Take from the router",
    keep: ru ? "Оставить" : "Keep",
    left: ru ? "Осталось выбрать" : "Left to choose",
  };
}

/** Open the import, choose both files and show the first preview. */
async function openImport(
  page: Page,
  width: number,
  setup: Omit<Setup, keyof FixtureBuild>,
): Promise<Locator> {
  const say = words(setup.locale);
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await addCoreBridge(page, bridge, setup);
  await page.goto("/?section=settings&settings=accounts");
  await page.getByRole("button", { name: say.title }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: /accounts\.json/ }).click();
  await dialog.getByRole("button", { name: /compact\.json/ }).click();
  await dialog.getByRole("button", { name: say.preview, exact: true }).click();
  await dialog.getByRole("checkbox", { name: say.holds }).check();
  return dialog;
}

/** The decisions sent with the last preview. */
function lastChoices(page: Page) {
  return page.evaluate(() => {
    const asked = (
      window as unknown as { ADE_IMPORT_ASKED: Accounts_import_preview_args[] }
    ).ADE_IMPORT_ASKED;
    return asked.at(-1)?.choices;
  });
}

async function frame(page: Page, dialog: Locator, at: Locator, path: string) {
  await at.evaluate((node) =>
    node.scrollIntoView({ block: "start", behavior: "instant" }),
  );
  await expect
    .poll(() => dialog.evaluate((node) => node.scrollWidth - node.clientWidth))
    .toBe(0);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await shot(page, { path, animations: "disabled" });
}

// ADE-553 (import.md, Model and effort): what each role will run with is shown before the
// confirmation, and a model its client does not list waits for the person.
const pair = {
  model: "fixture-model",
  effort: "high",
  status: "not_checked",
  effort_unsupported: false,
  current_model: null,
  current_effort: null,
  outcome: "keep",
} satisfies Role["model"];
const roles: Role[] = [
  role("Example lead", "lead", { seat: "lead", model: pair, by_plan: false }),
  role("Example PM", "pm", {
    seat: "pm",
    model: { ...pair, model: "fixture-absent-model" },
    by_plan: false,
  }),
  role("Example duty", "duty", {
    seat: "duty",
    disposition: "reuse",
    model: {
      ...pair,
      effort: "ultra",
      current_model: "fixture-older-model",
      current_effort: "medium",
    },
    by_plan: false,
  }),
  role("Example design", "design", { model: pair, by_plan: false }),
];

for (const locale of locales)
  for (const width of widths)
    test(`import shows each role's model at ${width} in ${locale}`, async ({
      page,
    }, info) => {
      const ru = locale === "ru";
      const say = words(locale);
      const [lead, pm, duty, design] = roles as [Role, Role, Role, Role];
      const selected = { selected_account: account };
      const absent = {
        ...pair,
        model: "fixture-absent-model",
        status: "not_listed",
        outcome: "choose",
      } satisfies Role["model"];
      const differs = {
        ...duty.model!,
        status: "listed",
        effort_unsupported: true,
        outcome: "choose",
      } satisfies Role["model"];
      const listed = {
        ...pair,
        status: "listed",
        outcome: "take",
      } satisfies Role["model"];
      const left = { ...design, by_plan: true };
      const checked: Preview = {
        ...base,
        roles: [
          { ...lead, ...selected, model: listed },
          { ...pm, ...selected, model: absent, issue: "choose_role_model" },
          { ...duty, ...selected, model: differs },
          left,
        ],
      };
      const answered: Preview = {
        ...base,
        ready: true,
        roles: [
          { ...lead, ...selected, model: listed },
          { ...pm, ...selected, model: { ...absent, outcome: "take" } },
          { ...duty, ...selected, model: { ...differs, outcome: "keep" } },
          left,
        ],
      };
      const dialog = await openImport(page, width, {
        locale,
        previews: [{ ...base, roles }, checked, answered],
        receipts: [{ accounts: 0, pins: 0, roles: 4 }],
      });
      const row = (title: string) =>
        dialog.locator("article").filter({
          has: page.getByRole("heading", { name: title, exact: true }),
        });
      const choose = async (title: string, option: string) => {
        await row(title)
          .getByRole("button", {
            name: ru ? "Подтвердить ключ роли" : "Confirm this role key",
          })
          .click();
        await row(title)
          .getByRole("combobox", {
            name: ru ? "Аккаунт роли" : "Role account",
            exact: true,
          })
          .click();
        await dialog.getByRole("option", { name: option, exact: true }).click();
      };
      for (const title of ["Example lead", "Example PM", "Example duty"])
        await choose(title, "work · Codex");
      await choose("Example design", ru ? "Автоматически" : "Automatic");
      await dialog.getByRole("button", { name: say.review }).click();

      await expect(row("Example lead")).toContainText(
        ru
          ? "Модель: fixture-model, усилие high"
          : "Model: fixture-model, effort high",
      );
      await expect(row("Example lead").getByRole("radio")).toHaveCount(0);
      await expect(row("Example lead")).toContainText(
        ru
          ? "Роль будет запускаться на этом аккаунте. Вернуть автоматический выбор можно при запуске."
          : "The role will start on this account. You can return to the automatic choice when you start it.",
      );
      await expect(row("Example PM")).toContainText(
        ru
          ? "Этой модели нет в списке Codex для аккаунта."
          : "Codex does not list this model for the account.",
      );
      await expect(row("Example duty")).toContainText(
        ru
          ? "Сейчас: fixture-older-model, усилие medium"
          : "Now: fixture-older-model, effort medium",
      );
      await expect(row("Example duty")).toContainText(
        ru
          ? "В роутере: fixture-model, усилие ultra"
          : "In the router: fixture-model, effort ultra",
      );
      await expect(row("Example duty")).toContainText(
        ru
          ? "У Codex нет уровня усилия ultra, будет уровень по умолчанию."
          : "Codex has no ultra effort level; the default is used.",
      );
      await expect(row("Example design")).toContainText(
        ru
          ? "Программу, модель и усилие выберет adehq."
          : "adehq picks the program, model and effort.",
      );
      await expect(row("Example design")).not.toContainText("fixture-model");

      // Nothing is chosen beforehand, and the confirmation waits for both answers.
      const confirm = dialog.getByRole("button", { name: say.confirm });
      await expect(dialog.getByRole("radio")).toHaveCount(4);
      await expect(dialog.getByRole("radio", { checked: true })).toHaveCount(0);
      await expect(dialog.getByRole("status")).toHaveText(`${say.left}: 2`);
      await expect(confirm).toBeDisabled();
      await frame(
        page,
        dialog,
        row("Example PM"),
        info.outputPath(`ade-553-model-${locale}-${width}.png`),
      );
      await frame(
        page,
        dialog,
        row("Example duty"),
        info.outputPath(`ade-553-differs-${locale}-${width}.png`),
      );
      await frame(
        page,
        dialog,
        row("Example design"),
        info.outputPath(`ade-553-plan-${locale}-${width}.png`),
      );

      // The project has a plan, so the list offers it before the accounts.
      const plan = ru ? "Автоматически" : "Automatic";
      await row("Example design")
        .getByRole("combobox", {
          name: ru ? "Аккаунт роли" : "Role account",
          exact: true,
        })
        .click();
      await expect(dialog.getByRole("option")).toHaveText([
        ru ? "Выбрать" : "Choose",
        plan,
        "work · Codex",
      ]);
      await expect(dialog.getByRole("option", { selected: true })).toHaveText(
        plan,
      );
      await shot(page, {
        path: info.outputPath(`ade-553-list-${locale}-${width}.png`),
        animations: "disabled",
      });
      await dialog.getByRole("option", { name: plan, exact: true }).click();

      await row("Example PM")
        .getByRole("radio", { name: ru ? "Запускать с ней" : "Start with it" })
        .check();
      await expect(dialog.getByRole("status")).toHaveText(`${say.left}: 1`);
      await row("Example duty").getByRole("radio", { name: say.keep }).check();
      await expect(dialog.getByRole("status")).toHaveCount(0);
      await dialog.getByRole("button", { name: say.review }).click();
      await expect(confirm).toBeEnabled();
      const sent = await lastChoices(page);
      expect(
        sent?.roles?.map((choice) => [choice.take_model, choice.by_plan]),
      ).toEqual([
        [undefined, false],
        [true, false],
        [false, false],
        [undefined, true],
      ]);
      await confirm.click();
      await expect(dialog.getByRole("status")).toContainText(
        ru ? "Сохранено ролей: 4." : "Saved 4 roles.",
      );
    });

// ADE-552 (import.md, Selection rules): each rule of the router stands beside the one in force,
// nothing is chosen beforehand, and only what is taken is written.
const rows: NonNullable<Preview["rules"]>["rows"] = [
  { id: "fable", rule: "fable", current: false, router: true },
  {
    id: "effort",
    rule: "effort",
    efforts: [
      { client: "claude_code", current: "xhigh", router: "high" },
      {
        client: "codex",
        current: "xhigh",
        router: "max",
        router_level: "ultra",
      },
    ],
  },
  {
    id: "claude_reserve",
    rule: "claude_reserve",
    current: { enabled: true, stay_kinds: ["design"] },
    router: { enabled: true, stay_kinds: ["critical", "design"] },
  },
  { id: "burst", rule: "burst", current: [8], router: 12 },
  {
    id: "account_reserve:work",
    rule: "account_reserve",
    source_id: "work",
    label: "work",
    current: 0,
    router: 6,
  },
  {
    id: `project_pause:${project}`,
    rule: "project_pause",
    project_id: project,
    name: "Fixture project",
    current: false,
    router: true,
  },
];
const ruled: Preview = {
  ...base,
  ready: true,
  rules: { damaged: false, creates_file: true, rows },
};

function ruleTitles(locale: Locale): string[] {
  return locale === "ru"
    ? [
        "Модели Fable",
        "Самое высокое усилие",
        "Беречь недельный лимит Claude",
        "Новые сессии на аккаунт за 20 минут",
        "Запас аккаунта «work»",
        "Проект «Fixture project»",
      ]
    : [
        "Fable models",
        "Highest effort",
        "Save the weekly Claude limit",
        "New sessions per account in 20 minutes",
        "Reserve of “work”",
        "Project “Fixture project”",
      ];
}

for (const locale of locales)
  for (const width of widths)
    test(`import compares the selection rules at ${width} in ${locale}`, async ({
      page,
    }, info) => {
      const ru = locale === "ru";
      const say = words(locale);
      const titles = ruleTitles(locale);
      const saved = { accounts: 0, pins: 0, roles: 0 };
      const dialog = await openImport(page, width, {
        locale,
        previews: [ruled],
        receipts: [
          { ...saved, rules: { count: 5, state: "not_saved" } },
          { ...saved, rules: { count: 5, state: "saved" } },
        ],
      });
      const row = (title: string) =>
        dialog.locator("article").filter({
          has: page.getByRole("heading", { name: title, exact: true }),
        });
      for (const [index, lines] of (ru
        ? [
            ["Сейчас в adehq: запрещены", "В роутере: разрешены"],
            [
              "Сейчас в adehq: Claude xhigh, Codex xhigh",
              "В роутере: Claude high, Codex ultra",
              "В правилах adehq нет уровня ultra, вместо него будет max.",
            ],
            [
              "Сейчас в adehq: да, на Claude остаются: дизайн",
              "В роутере: да, на Claude остаются: критические задачи, дизайн",
            ],
            [
              "Сейчас в adehq: 8",
              "В роутере: 12",
              "Если число меняли на время, оставьте своё.",
            ],
            [
              "Сейчас в adehq: 0 %",
              "В роутере: 6 %",
              "Когда свободно 6 % или меньше, новая работа не начинается, начатая продолжается.",
            ],
            [
              "Сейчас в adehq: работает",
              "В роутере: на паузе",
              "На паузе adehq сам не запускает агентов.",
            ],
          ]
        : [
            ["In adehq now: not allowed", "In the router: allowed"],
            [
              "In adehq now: Claude xhigh, Codex xhigh",
              "In the router: Claude high, Codex ultra",
              "adehq rules have no ultra level; max is used instead.",
            ],
            [
              "In adehq now: yes, staying on Claude: design",
              "In the router: yes, staying on Claude: critical work, design",
            ],
            [
              "In adehq now: 8",
              "In the router: 12",
              "If the number was changed for a while, keep yours.",
            ],
            [
              "In adehq now: 0%",
              "In the router: 6%",
              "With 6% or less left, no new work starts and started work goes on.",
            ],
            [
              "In adehq now: active",
              "In the router: paused",
              "While paused, adehq starts no agents by itself.",
            ],
          ]
      ).entries())
        for (const line of lines)
          await expect(
            row(titles[index]!).getByText(line, { exact: true }),
          ).toBeVisible();
      // The file holds only the taken rules, so new models still arrive.
      await expect(
        dialog.getByText(ru ? "Новые версии adehq" : "New versions of adehq"),
      ).toHaveCount(0);

      const confirm = dialog.getByRole("button", { name: say.confirm });
      await expect(dialog.getByRole("radio")).toHaveCount(12);
      await expect(dialog.getByRole("radio", { checked: true })).toHaveCount(0);
      await expect(dialog.getByRole("status")).toHaveText(`${say.left}: 6`);
      await expect(confirm).toBeDisabled();
      await frame(
        page,
        dialog,
        dialog.getByRole("heading", {
          name: ru ? "Правила выбора моделей" : "Model selection rules",
          exact: true,
        }),
        info.outputPath(`ade-552-rules-${locale}-${width}.png`),
      );

      for (const [index, title] of titles.entries())
        await row(title)
          .getByRole("radio", { name: index === 3 ? say.keep : say.take })
          .check();
      await expect(dialog.getByRole("status")).toHaveCount(0);
      await frame(
        page,
        dialog,
        row(titles[3]!),
        info.outputPath(`ade-552-answers-${locale}-${width}.png`),
      );
      await dialog.getByRole("button", { name: say.review }).click();
      await expect(confirm).toBeEnabled();
      expect((await lastChoices(page))?.rules).toEqual(
        rows.map(({ id }) => ({ id, take: id !== "burst" })),
      );
      await confirm.click();

      // The store has its part and the policy file does not: say so, and try that part again.
      await expect(dialog.getByRole("alert")).toHaveText(
        ru
          ? "Правила выбора не сохранены. adehq работает по прежним правилам."
          : "The selection rules are not saved. adehq still uses the old rules.",
      );
      // Nothing else was saved, so nothing says that 0 roles were.
      await expect(dialog.getByRole("status")).toHaveCount(0);
      const again = dialog.getByRole("button", {
        name: ru ? "Сохранить правила ещё раз" : "Save the rules again",
      });
      await frame(
        page,
        dialog,
        dialog.getByRole("alert"),
        info.outputPath(`ade-552-retry-${locale}-${width}.png`),
      );
      await again.click();
      await expect(
        dialog.getByText(
          ru ? "Сохранено правил выбора: 5." : "Selection rules saved: 5.",
        ),
      ).toBeVisible();
      await expect(dialog.getByRole("status")).toHaveCount(1);
      await expect(again).toHaveCount(0);
      await expect(dialog.getByRole("alert")).toHaveCount(0);
    });

for (const locale of locales)
  test(`import says why rules cannot be taken in ${locale}`, async ({
    page,
  }, info) => {
    const ru = locale === "ru";
    const say = words(locale);
    const dialog = await openImport(page, 390, {
      locale,
      previews: [
        {
          ...base,
          ready: true,
          rules: {
            damaged: false,
            creates_file: false,
            rows: [
              { id: "burst", rule: "burst", current: [6, 8], router: null },
            ],
          },
        },
        {
          ...base,
          ready: true,
          rules: { damaged: true, creates_file: false, rows: [] },
        },
      ],
      receipts: [
        "rules_not_written",
        {
          accounts: 0,
          pins: 0,
          roles: 2,
          rules: { count: 1, state: "changed" },
        },
      ],
    });
    await expect(
      dialog.getByText(
        ru
          ? "В роутере 0, новые сессии запрещены. В adehq наименьшее значение 1, правило не переносится."
          : "The router has 0, no new sessions. The lowest value in adehq is 1, so the rule is not imported.",
      ),
    ).toBeVisible();
    // There is nothing to choose, so nothing waits.
    await expect(dialog.getByRole("radio")).toHaveCount(0);
    await expect(dialog.getByRole("status")).toHaveCount(0);

    await dialog.getByRole("button", { name: say.review }).click();
    await expect(
      dialog.getByText(
        ru
          ? "Файл правил выбора повреждён, перенести правила нельзя. Исправьте его в настройках."
          : "The selection rules file is damaged, so rules cannot be imported. Fix it in Settings.",
      ),
    ).toBeVisible();
    const confirm = dialog.getByRole("button", { name: say.confirm });
    await confirm.click();
    await expect(dialog.getByRole("alert")).toContainText(
      ru
        ? "Не удалось записать файл правил. Ничего не сохранено."
        : "The rules file could not be written. Nothing was saved.",
    );
    await confirm.click();
    await expect(dialog.getByRole("status")).toHaveText(
      ru ? "Сохранено ролей: 2." : "Saved 2 roles.",
    );
    await expect(dialog.getByRole("alert")).toHaveText(
      ru
        ? "Правила выбора не сохранены. adehq работает по прежним правилам."
        : "The selection rules are not saved. adehq still uses the old rules.",
    );
    await expect(
      dialog.getByText(
        ru
          ? "Правила выбора изменились во время импорта. Откройте импорт ещё раз и сравните их."
          : "The selection rules changed during the import. Open the import again and compare them.",
      ),
    ).toBeVisible();
    await expect(
      dialog.getByRole("button", {
        name: ru ? "Сохранить правила ещё раз" : "Save the rules again",
      }),
    ).toHaveCount(0);
    await frame(
      page,
      dialog,
      dialog.getByRole("status"),
      info.outputPath(`ade-552-partly-${locale}-390.png`),
    );
  });

// ADE-554 (import.md, Rereading): what of a role's list comes back after a compaction, what does
// not and why, and whether the role stands, are shown before the confirmation.
const claude = "source:1";
const withClaude: Preview = {
  ...base,
  account_options: [
    ...base.account_options,
    {
      selection: claude,
      label: "main",
      client: "claude_code",
      home: "/fixture/claude-main",
    },
  ],
};
const listed: NonNullable<Role["reread"]> = {
  status: "enabled",
  client: "claude_code",
  files: ["docs/CORRECTIONS.md", "docs/lead-session-state.md", "docs/PLAN.md"],
  corrections: "docs/CORRECTIONS.md",
  restart: "docs/lead-session-state.md",
  refused: [
    { file: "/fixture/project/CLAUDE.md", reason: "native" },
    { file: "/fixture/notes/NOTES.md", reason: "outside" },
    { file: "/fixture/project/docs/GONE.md", reason: "missing" },
  ],
};
const own = {
  corrections: "docs/CORRECTIONS.md",
  restart: "docs/BRIEF.md",
  refused: [],
};
const standingRoles: Role[] = [
  role("Example lead", "lead", { seat: "lead" }),
  role("Example PM", "pm", { seat: "pm", disposition: "reuse" }),
  role("Example duty", "duty", { seat: "duty" }),
  role("Example design", "design", { standing: true }),
  role("Example talks", "talks", { standing: false, disposition: "reuse" }),
];
const projectFiles: NonNullable<Preview["rereads"]>[number] = {
  project_id: project,
  name: "Fixture project",
  current_rules: ["docs/OLD.md"],
  rules: ["docs/TEAM.md", "docs/STYLE.md"],
  current_decisions: null,
  decisions: "docs/DECISIONS.md",
  differs: true,
  refused: [],
};

for (const locale of locales)
  for (const width of widths)
    test(`import shows what a role rereads at ${width} in ${locale}`, async ({
      page,
    }, info) => {
      const ru = locale === "ru";
      const say = words(locale);
      const [lead, pm, duty, design, talks] = standingRoles as [
        Role,
        Role,
        Role,
        Role,
        Role,
      ];
      const onClaude = { selected_account: claude };
      const incomplete: Role["reread"] = {
        ...own,
        status: "incomplete",
        client: "claude_code",
        files: ["docs/CORRECTIONS.md", "docs/BRIEF.md"],
        restart: null,
      };
      const checked: Role[] = [
        { ...lead, ...onClaude, reread: listed },
        {
          ...pm,
          ...onClaude,
          reread: { ...own, status: "kept", client: "claude_code", files: [] },
        },
        {
          ...duty,
          selected_account: account,
          reread: {
            status: "client_unavailable",
            client: "codex",
            files: [],
            corrections: null,
            restart: null,
            refused: [],
          },
        },
        { ...design, ...onClaude, reread: incomplete },
        {
          ...talks,
          ...onClaude,
          reread: {
            status: "seat_unavailable",
            client: "claude_code",
            files: [],
            corrections: null,
            restart: null,
            refused: [],
          },
        },
      ];
      const answered = checked.map((entry): Role => {
        if (entry.key === "design")
          return {
            ...entry,
            reread: { ...incomplete, status: "enabled", restart: own.restart },
          };
        if (entry.key === "talks")
          return {
            ...entry,
            standing: true,
            reread: { ...listed, refused: [] },
          };
        return entry;
      });
      const ready = { ...withClaude, ready: true, rereads: [projectFiles] };
      const dialog = await openImport(page, width, {
        locale,
        previews: [
          { ...withClaude, roles: standingRoles, rereads: [projectFiles] },
          { ...ready, roles: checked },
          { ...ready, roles: answered },
        ],
        receipts: [{ accounts: 0, pins: 1, roles: 5 }],
      });
      const row = (title: string) =>
        dialog.locator("article").filter({
          has: page.getByRole("heading", { name: title, exact: true }),
        });
      const standing = (title: string) =>
        row(title).getByRole("checkbox", {
          name: ru ? "Постоянная роль" : "Standing role",
          exact: true,
        });
      const file = (title: string, name: string) =>
        row(title).getByRole("combobox", { name, exact: true });
      const [corrections, state, unset] = ru
        ? ["Поправки", "Состояние", "Не выбрано"]
        : ["Corrections", "State", "Not chosen"];

      // A PM and a lead stand anyway. A new role stands unless the person says no, and one that
      // is in adehq already does not until the person says so.
      await expect(standing("Example lead")).toHaveCount(0);
      await expect(standing("Example design")).toBeChecked();
      await expect(standing("Example talks")).not.toBeChecked();
      for (const { title, key } of standingRoles) {
        await row(title)
          .getByRole("button", {
            name: ru ? "Подтвердить ключ роли" : "Confirm this role key",
          })
          .click();
        await row(title)
          .getByRole("combobox", {
            name: ru ? "Аккаунт роли" : "Role account",
            exact: true,
          })
          .click();
        // This project has no plan, so there is none to leave the role to.
        await expect(dialog.getByRole("option")).toHaveText([
          ru ? "Выбрать" : "Choose",
          "work · Codex",
          "main · Claude Code",
        ]);
        await dialog
          .getByRole("option", {
            name: key === "duty" ? "work · Codex" : "main · Claude Code",
            exact: true,
          })
          .click();
      }
      await dialog.getByRole("button", { name: say.review }).click();

      await expect(file("Example lead", corrections!)).toContainText(
        "docs/CORRECTIONS.md",
      );
      await expect(file("Example lead", state!)).toContainText(
        "docs/lead-session-state.md",
      );
      for (const [title, lines] of ru
        ? ([
            [
              "Example lead",
              [
                "Не перечитываются: docs/PLAN.md",
                "/fixture/project/CLAUDE.md: Claude перечитает сам.",
                "/fixture/notes/NOTES.md: вне папки проекта, не переносится.",
                "/fixture/project/docs/GONE.md: файла нет, не переносится.",
                "После сжатия контекста роль получит эти файлы. Импорт включит «Перечитывать после сжатия».",
              ],
            ],
            [
              "Example PM",
              [
                "docs/CORRECTIONS.md, docs/BRIEF.md",
                "У роли уже выбраны оба файла, импорт их не меняет.",
              ],
            ],
            [
              "Example duty",
              ["У Codex adehq не возвращает файлы после сжатия."],
            ],
            [
              "Example design",
              [
                "Постоянная роль продолжает работать после сданной задачи.",
                "Роль не получит файлы после сжатия, пока не выбраны оба.",
              ],
            ],
            [
              "Example talks",
              ["Файлы после сжатия получает только постоянная роль."],
            ],
            [
              "Проект «Fixture project»: файлы правил",
              [
                "Сейчас в adehq: docs/OLD.md; файла решений нет",
                "В роутере: docs/TEAM.md, docs/STYLE.md; решения docs/DECISIONS.md",
                "Берётся весь файл, а не отдельные разделы. Роль получит начало и указание прочитать остальное.",
                "Эти файлы получат роли, у которых включено «Перечитывать после сжатия».",
              ],
            ],
          ] as const)
        : ([
            [
              "Example lead",
              [
                "Not reread: docs/PLAN.md",
                "/fixture/project/CLAUDE.md: Claude rereads it itself.",
                "/fixture/notes/NOTES.md: outside the project folder, not imported.",
                "/fixture/project/docs/GONE.md: the file is missing, not imported.",
                "After its context is compacted, the role gets these files. The import turns on “Reread after compaction”.",
              ],
            ],
            [
              "Example PM",
              [
                "docs/CORRECTIONS.md, docs/BRIEF.md",
                "This role already has both files chosen. The import does not change them.",
              ],
            ],
            [
              "Example duty",
              ["adehq does not bring files back after compaction in Codex."],
            ],
            [
              "Example design",
              [
                "A standing role keeps running after it returns a task.",
                "The role gets no files after compaction until both are chosen.",
              ],
            ],
            [
              "Example talks",
              ["Only a standing role gets files after compaction."],
            ],
            [
              "Project “Fixture project”: rule files",
              [
                "In adehq now: docs/OLD.md; no decisions file",
                "In the router: docs/TEAM.md, docs/STYLE.md; decisions docs/DECISIONS.md",
                "The whole file is used, not single sections. The role gets the beginning and is told to read the rest.",
                "Roles with “Reread after compaction” turned on get these files.",
              ],
            ],
          ] as const))
        for (const line of lines) await expect(row(title)).toContainText(line);
      // "These files" are the two chosen above it, not the ones named after it.
      await expect(row("Example lead")).toContainText(
        ru
          ? /роль получит эти файлы.*Не перечитываются:.*не переносится/s
          : /the role gets these files.*Not reread:.*not imported/s,
      );

      const confirm = dialog.getByRole("button", { name: say.confirm });
      await expect(dialog.getByRole("radio", { checked: true })).toHaveCount(0);
      await expect(dialog.getByRole("status")).toHaveText(`${say.left}: 1`);
      await expect(confirm).toBeDisabled();
      for (const [title, name] of [
        ["Example lead", "files"],
        ["Example design", "standing"],
        ["Example talks", "not-standing"],
        [ru ? "После сжатия контекста" : "After the context is compacted", ""],
      ] as const)
        await frame(
          page,
          dialog,
          name
            ? row(title)
            : dialog.getByRole("heading", {
                name: title,
                exact: true,
                level: 3,
              }),
          info.outputPath(
            `ade-554-${name || "project"}-${locale}-${width}.png`,
          ),
        );

      await expect(file("Example design", state!)).toContainText(unset!);
      await file("Example design", state!).click();
      await dialog
        .getByRole("option", { name: "docs/BRIEF.md", exact: true })
        .click();
      await expect(row("Example design")).toContainText(
        ru
          ? "После сжатия контекста роль получит эти файлы."
          : "After its context is compacted, the role gets these files.",
      );
      // The list was read for a role that does not stand, so its answer is not shown any more.
      await standing("Example talks").check();
      await expect(row("Example talks")).not.toContainText(
        ru ? "только постоянная роль" : "Only a standing role",
      );
      await row(
        ru
          ? "Проект «Fixture project»: файлы правил"
          : "Project “Fixture project”: rule files",
      )
        .getByRole("radio", { name: say.take })
        .check();
      await expect(dialog.getByRole("status")).toHaveCount(0);
      await dialog.getByRole("button", { name: say.review }).click();
      await expect(file("Example talks", corrections!)).toContainText(
        "docs/CORRECTIONS.md",
      );
      await expect(confirm).toBeEnabled();
      const sent = await lastChoices(page);
      expect(sent?.rereads).toEqual([{ id: project, take: true }]);
      expect(
        sent?.roles?.map((choice) => [choice.standing, choice.reread]),
      ).toEqual([
        [undefined, undefined],
        [undefined, undefined],
        [undefined, undefined],
        [
          undefined,
          { corrections: "docs/CORRECTIONS.md", restart: "docs/BRIEF.md" },
        ],
        [true, undefined],
      ]);
      await confirm.click();
      await expect(dialog.getByRole("status")).toContainText(
        ru
          ? "Сохранено настроек проектов: 1, ролей: 5."
          : "Saved 1 project setting and 5 roles.",
      );
    });

// What was said about one role of adehq is not an answer about another (import.md, Preview,
// confirmation and retries).
for (const locale of locales)
  test(`import asks again about another role in ${locale}`, async ({
    page,
  }) => {
    const ru = locale === "ru";
    const say = words(locale);
    const first = role("Example notes", "notes", {
      disposition: "reuse",
      standing: false,
      model: { ...pair, current_model: "fixture-older-model" },
    });
    const asked = {
      ...pair,
      status: "listed",
      outcome: "choose",
    } satisfies Role["model"];
    const notes: Role = {
      ...first,
      selected_account: claude,
      standing: true,
      model: { ...asked, current_model: "fixture-older-model" },
      reread: {
        ...own,
        status: "incomplete",
        client: "claude_code",
        files: ["docs/CORRECTIONS.md", "docs/BRIEF.md"],
        restart: null,
      },
    };
    const talks: Role = {
      ...first,
      key: "talks",
      selected_account: claude,
      model: { ...asked, current_model: "fixture-other-model" },
      reread: {
        status: "seat_unavailable",
        client: "claude_code",
        files: [],
        corrections: null,
        restart: null,
        refused: [],
      },
    };
    const moved: Role = {
      ...talks,
      model: { ...asked, current_model: "fixture-third-model" },
    };
    const [work] = base.accounts as [Preview["accounts"][number]];
    const main = {
      ...work,
      source_id: "main",
      label: "main",
      client: "claude_code",
      home: "/fixture/claude-main",
    } satisfies Preview["accounts"][number];
    const shown = (entry: Role, ready = false): Preview => ({
      ...withClaude,
      accounts: [work, main],
      ready,
      roles: [entry],
    });
    const dialog = await openImport(page, 390, {
      locale,
      previews: [
        shown(first),
        shown(notes, true),
        shown(talks, true),
        shown(talks, true),
        // A refresh reads the files without a choice first, then with those that stay.
        shown(first),
        shown(moved, true),
      ],
      receipts: ["destination_changed"],
    });
    const row = dialog.locator("article").filter({
      has: page.getByRole("heading", { name: "Example notes", exact: true }),
    });
    const standing = row.getByRole("checkbox", {
      name: ru ? "Постоянная роль" : "Standing role",
      exact: true,
    });
    const radios = row.getByRole("radio");
    const picked = row.getByRole("radio", { checked: true });
    const review = dialog.getByRole("button", { name: say.review });
    const confirm = dialog.getByRole("button", { name: say.confirm });
    const left = dialog.getByRole("status").filter({ hasText: say.left });

    // Confirming the key as it is changes no role, so the tick stays.
    await standing.check();
    await row
      .getByRole("button", {
        name: ru ? "Подтвердить ключ роли" : "Confirm this role key",
      })
      .click();
    await row
      .getByRole("combobox", {
        name: ru ? "Аккаунт роли" : "Role account",
        exact: true,
      })
      .click();
    await dialog
      .getByRole("option", { name: "main · Claude Code", exact: true })
      .click();
    await review.click();
    await expect(
      row.getByRole("group", {
        name: ru
          ? "Модель и усилие роли «Example notes»"
          : "Model and effort of “Example notes”",
        exact: true,
      }),
    ).toHaveAccessibleDescription(
      ru
        ? "Сейчас: fixture-older-model В роутере: fixture-model, усилие high"
        : "Now: fixture-older-model In the router: fixture-model, effort high",
    );
    expect((await lastChoices(page))?.roles).toEqual([
      { key: "notes", account: claude, by_plan: false, standing: true },
    ]);
    await row.getByRole("radio", { name: say.take }).check();
    await row
      .getByRole("combobox", { name: ru ? "Состояние" : "State", exact: true })
      .click();
    await dialog
      .getByRole("option", { name: "docs/BRIEF.md", exact: true })
      .click();
    await expect(left).toHaveCount(0);

    // Until the review the preview still shows the first role, so it asks nothing.
    await row.getByRole("textbox").fill("talks");
    await expect(radios).toHaveCount(0);
    await expect(confirm).toBeDisabled();
    await review.click();
    await expect(row).toContainText("fixture-other-model");
    expect((await lastChoices(page))?.roles).toEqual([
      { key: "talks", account: claude, by_plan: false },
    ]);
    await expect(radios).toHaveCount(2);
    await expect(picked).toHaveCount(0);
    await expect(standing).not.toBeChecked();
    await expect(left).toHaveText(`${say.left}: 1`);
    await expect(confirm).toBeDisabled();

    // The role's own model changed before the confirmation: the answer was about the old one.
    await row.getByRole("radio", { name: say.take }).check();
    await review.click();
    await expect(confirm).toBeEnabled();
    await confirm.click();
    await expect(row).toContainText("fixture-third-model");
    await expect(row).toContainText(
      ru
        ? "Строка добавилась или изменилась. Проверьте её."
        : "New or changed since the previous preview. Review this row.",
    );
    await expect(picked).toHaveCount(0);
    await expect(left).toHaveText(`${say.left}: 1`);
    await expect(confirm).toBeDisabled();
  });

/** The strongest contrast to what is around it on each side of a control, out of the drawn points. */
async function edges(page: Page, control: Locator): Promise<number[]> {
  await control.scrollIntoViewIfNeeded();
  const box = await control.boundingBox();
  if (!box) throw new Error("The control is not drawn");
  const around = 3;
  const image = await shot(page, {
    animations: "disabled",
    clip: {
      x: Math.floor(box.x) - around,
      y: Math.floor(box.y) - around,
      width: Math.ceil(box.width) + 2 * around,
      height: Math.ceil(box.height) + 2 * around,
    },
  });
  return page.evaluate(async (png) => {
    const bytes = Uint8Array.from(atob(png), (char) => char.charCodeAt(0));
    const drawn = await createImageBitmap(
      new Blob([bytes], { type: "image/png" }),
    );
    const { width, height } = drawn;
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("no canvas");
    context.drawImage(drawn, 0, 0);
    const light = (x: number, y: number) => {
      const [red = 0, green = 0, blue = 0] = [
        ...context.getImageData(x, y, 1, 1).data,
      ].map((value) => {
        const part = value / 255;
        return part <= 0.04045 ? part / 12.92 : ((part + 0.055) / 1.055) ** 2.4;
      });
      return 0.2126 * red + 0.7152 * green + 0.0722 * blue;
    };
    const [middle, centre] = [Math.floor(width / 2), Math.floor(height / 2)];
    const sides = [
      Array.from({ length: middle }, (_, at) => light(at, centre)),
      Array.from({ length: middle }, (_, at) => light(width - 1 - at, centre)),
      Array.from({ length: centre }, (_, at) => light(middle, at)),
      Array.from({ length: centre }, (_, at) => light(middle, height - 1 - at)),
    ];
    return sides.map(([ground = 0, ...rest]) =>
      Math.max(
        ...rest.map(
          (value) =>
            (Math.max(value, ground) + 0.05) / (Math.min(value, ground) + 0.05),
        ),
      ),
    );
  }, image.toString("base64"));
}

// ADE-583: WebKit draws the Linux window, and an empty box or radio was hardly to be seen there.
// 3:1 is what WCAG asks of a control's edge.
test("an empty box and radio of the import stand out in every engine", async ({
  page,
}, info) => {
  const say = words("ru");
  const first = role("Example notes", "notes", {
    disposition: "reuse",
    standing: false,
    model: { ...pair, current_model: "fixture-older-model" },
  });
  const asked: Role = {
    ...first,
    selected_account: claude,
    model: {
      ...pair,
      status: "listed",
      outcome: "choose",
      current_model: "fixture-older-model",
    },
  };
  const dialog = await openImport(page, 390, {
    locale: "ru",
    previews: [
      { ...withClaude, roles: [first] },
      { ...withClaude, roles: [asked] },
    ],
    receipts: [{ accounts: 0, pins: 0, roles: 0 }],
  });
  const row = dialog.locator("article").filter({
    has: page.getByRole("heading", { name: "Example notes", exact: true }),
  });
  await row.getByRole("button", { name: "Подтвердить ключ роли" }).click();
  await row
    .getByRole("combobox", { name: "Аккаунт роли", exact: true })
    .click();
  await dialog
    .getByRole("option", { name: "main · Claude Code", exact: true })
    .click();
  await dialog.getByRole("button", { name: say.review }).click();
  const take = row.getByRole("radio", { name: say.take });
  const keep = row.getByRole("radio", { name: say.keep });
  const skip = row.getByRole("checkbox", { name: "Пропустить строку" });
  const standing = row.getByRole("checkbox", { name: "Постоянная роль" });
  const state = (name: string) =>
    frame(page, dialog, row, info.outputPath(`ade-583-${name}-ru-390.png`));

  for (const control of [take, keep, skip, standing]) {
    await expect(control).not.toBeChecked();
    for (const side of await edges(page, control))
      expect(side).toBeGreaterThanOrEqual(3);
  }
  await state("empty");

  await take.check();
  await standing.check();
  await state("chosen");

  // The keyboard goes on as before: the arrows within the question, Tab to the box after it.
  await take.focus();
  await page.keyboard.press("ArrowRight");
  await expect(keep).toBeFocused();
  await expect(keep).toBeChecked();
  await state("focused-radio");
  await page.keyboard.press("Tab");
  await expect(skip).toBeFocused();
  await state("focused");

  // Nothing in this row is disabled by itself, and the style is the same everywhere.
  for (const control of [take, keep, skip, standing])
    await control.evaluate((node) => {
      (node as HTMLInputElement).disabled = true;
    });
  await expect(standing).toBeDisabled();
  await state("disabled");
});

for (const locale of locales)
  test(`import says why files cannot be reread in ${locale}`, async ({
    page,
  }) => {
    const ru = locale === "ru";
    const dialog = await openImport(page, 390, {
      locale,
      previews: [
        {
          ...base,
          ready: true,
          rereads: [
            { ...projectFiles, limit: 17 },
            {
              ...projectFiles,
              project_id: "01a254bc-f780-7000-8000-5eed00000003",
              name: "Second project",
              rules: projectFiles.current_rules,
              decisions: null,
              differs: false,
              refused: [{ file: "docs/log.jsonl", reason: "not_markdown" }],
            },
          ],
        },
      ],
      receipts: [{ accounts: 0, pins: 0, roles: 0 }],
    });
    for (const line of ru
      ? [
          "Файлов для перечитывания больше 17, импорт их не переносит.",
          "Файл решений docs/log.jsonl не переносится: adehq читает только .md.",
        ]
      : [
          "More than 17 files to reread. The import leaves them out.",
          "The decisions file docs/log.jsonl is not imported: adehq reads only .md.",
        ])
      await expect(dialog.getByText(line, { exact: true })).toBeVisible();
    // There is nothing to choose, so nothing waits.
    await expect(dialog.getByRole("radio")).toHaveCount(0);
    await expect(dialog.getByRole("status")).toHaveCount(0);
  });

for (const locale of locales)
  for (const width of [390, 800, 1200])
    for (const managed of [false, true])
      test(`ADE-997 frame: import, ${managed ? "keeping" : "adopting"} ${locale}-${width}`, async ({
        page,
      }, info) => {
        const ru = locale === "ru";
        const name = "Fixture project";
        const dialog = await openImport(page, width, {
          locale,
          previews: [
            {
              ...base,
              pins: [
                {
                  name,
                  project_id: project,
                  disposition: "keep",
                  issue: null,
                  original: ["work"],
                  reduced: ["work"],
                  current: managed ? ["Previous account"] : [],
                  current_share: null,
                  share: null,
                  plan: {
                    managed,
                    current_auto_move: false,
                    auto_move: true,
                    quotas: [],
                    candidates: [],
                  },
                },
              ],
            },
          ],
          receipts: [],
        });
        const row = dialog.locator("article").filter({
          has: page.getByRole("heading", { name, exact: true }),
        });
        if (!managed) {
          const policy = dialog.locator("h3 + p").filter({
            hasText: ru
              ? "Если применить порядок"
              : "Applying this order makes",
          });
          await frame(
            page,
            dialog,
            policy,
            info.outputPath(`ade-997-import-policy-${locale}-${width}.png`),
          );
          await expect(
            row.getByText(
              ru
                ? "Предлагаемый список аккаунтов"
                : "Proposed list of accounts",
              { exact: true },
            ),
          ).toBeVisible();
          await frame(
            page,
            dialog,
            row.getByRole("heading", { name, exact: true }),
            info.outputPath(`ade-997-import-proposed-${locale}-${width}.png`),
          );
        }
        await row
          .getByRole("checkbox", {
            name: ru ? "Сохранить этот порядок" : "Apply this order",
          })
          .check();
        const adopted = row.getByText(
          managed
            ? ru
              ? "Проект и дальше работает по своему списку аккаунтов"
              : "The project keeps using its list of accounts"
            : ru
              ? "При сохранении порядок станет списком аккаунтов проекта"
              : "Applying this order sets the project's list of accounts",
          { exact: true },
        );
        await expect(adopted).toBeVisible();
        await frame(
          page,
          dialog,
          adopted,
          info.outputPath(
            `ade-997-import-${managed ? "keep" : "adopt"}-${locale}-${width}.png`,
          ),
        );
      });
