import { expect, test, type Locator, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Accounts_import_preview_result,
  Accounts_import_receipt,
  Common_Account,
} from "../src/ipc/wire.generated";

const catalogs = { en, ru };
/** The whole text of the fixture's account while the import suggests it. */
const suggestedAccount = (locale: "en" | "ru") =>
  `work · Codex · ${catalogs[locale].accounts.importRouter.suggested}`;

type Setup = FixtureBuild & {
  locale: "en" | "ru";
  preview: Accounts_import_preview_result;
  expiry?: "review" | "confirm";
  /** The roles whose answer language the confirmed import saved. */
  languages?: Accounts_import_receipt["languages"];
  /** What each role the confirmed import wrote may do (ADE-418). */
  permissions?: Accounts_import_receipt["permissions"];
  defaultImport?: { paid: Common_Account; added: Common_Account };
};

function bridge(setup: Setup) {
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let nextCallback = 0;
  let index = 0;
  let selected = 0;
  let expired = false;
  let previews = 0;
  const calls: string[] = [];
  const epoch = "01a254bc-f780-7000-8000-5eed00000000";
  let ev = 1;
  let imported = false;
  const accounts = () =>
    setup.defaultImport
      ? imported
        ? [setup.defaultImport.paid, setup.defaultImport.added]
        : [setup.defaultImport.paid]
      : [];
  const core = {
    version: "0.1.0",
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: "2026-12-17T02:00:00.000Z",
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
  function send(frame: object) {
    const payload = new TextEncoder().encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  }
  function updated(
    name: "account.added" | "account.updated",
    account: Common_Account,
  ) {
    send({ t: "evt", sub: 1, ev: ++ev, name, data: { account } });
  }
  Object.assign(window, {
    isTauri: true,
    __ADE_DESKTOP__: { locale: setup.locale, ownFrame: false },
    ADE_IMPORT_CALLS: calls,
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
        switch (command) {
          case "desktop_build":
            return setup.desktop;
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            return { conn: 1 };
          case "plugin:dialog|open":
            return selected++
              ? "/fixture/compact.json"
              : "/fixture/accounts.json";
          case "core_send": {
            const body = args as Uint8Array;
            const frame = JSON.parse(
              new TextDecoder().decode(body.subarray(1)),
            ) as {
              t: string;
              id: number;
              op: string;
              args: {
                account_id?: string;
                previous_preview_id?: string;
                choices?: {
                  holds_reviewed?: boolean;
                  accounts?: { ceiling?: number }[];
                  pins?: { apply?: boolean; reduced?: boolean }[];
                  roles?: { skip?: boolean; key?: string; account?: string }[];
                };
              };
            };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                limits,
                features: ["agents", "accounts"],
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            }
            if (frame.t !== "req") return null;
            calls.push(frame.op);
            const choices = frame.args.choices;
            const reply = (result: object) =>
              send({ t: "res", id: frame.id, ev, ok: true, result });
            const expire = () => {
              expired = true;
              send({
                t: "res",
                id: frame.id,
                ev,
                ok: false,
                error: {
                  code: "invalid_argument",
                  message: "This preview expired",
                  retryable: false,
                  admitted: false,
                  details: { reason: "preview_expired" },
                },
              });
            };
            switch (frame.op) {
              case "core.status":
                reply(status);
                break;
              case "events.subscribe":
                reply({
                  sub: 1,
                  cursor: { epoch, ev },
                  snapshot: {
                    core: status,
                    projects: [],
                    terminals: [],
                    operations: [],
                    worktrees: [],
                    accounts: accounts(),
                  },
                });
                break;
              case "account.detect":
                reply({ clients: [], candidates: [] });
                break;
              case "account.client_icons":
                reply({ icons: [] });
                break;
              case "account.list":
                reply({ accounts: accounts() });
                break;
              case "terminal.list":
                reply({ terminals: [] });
                break;
              case "worktree.list":
                reply({ worktrees: [] });
                break;
              case "account.import.preview": {
                if (setup.defaultImport) {
                  reply(setup.preview);
                  break;
                }
                if (
                  setup.expiry === "review" &&
                  frame.args.previous_preview_id &&
                  !expired
                ) {
                  expire();
                  break;
                }
                const updated = expired && setup.expiry === "confirm";
                const base = setup.preview;
                const selection = updated ? "source:1" : "source:0";
                const role = choices?.roles?.[updated ? 1 : 0];
                reply({
                  ...base,
                  preview_id: `01a254bc-f780-7000-8000-${String(++previews).padStart(12, "0")}`,
                  accounts: updated
                    ? [
                        {
                          ...base.accounts[0],
                          source_id: "deferred",
                          label: "Deferred",
                          disposition: "deferred",
                        },
                        ...base.accounts,
                      ]
                    : base.accounts,
                  account_options: base.account_options.map((option) => ({
                    ...option,
                    selection,
                  })),
                  roles: updated
                    ? [
                        { ...base.roles[1], source_revision: "c".repeat(64) },
                        {
                          ...base.roles[0],
                          selected_account: role?.account ?? null,
                        },
                      ]
                    : base.roles,
                  ready:
                    choices?.holds_reviewed === true &&
                    choices.pins?.[0]?.reduced === true &&
                    role?.key === "pm" &&
                    role?.account === selection &&
                    (!setup.expiry ||
                      choices.accounts?.[updated ? 1 : 0]?.ceiling === 93) &&
                    (base.roles.length === 1 ||
                      choices.roles?.[updated ? 0 : 1]?.skip === true),
                });
                break;
              }
              case "account.import.confirm":
                if (setup.defaultImport) {
                  imported = true;
                  reply({ accounts: 1, pins: 0, roles: 0 });
                  queueMicrotask(() =>
                    updated("account.added", setup.defaultImport!.added),
                  );
                  break;
                }
                if (setup.expiry === "confirm" && !expired) {
                  expire();
                  break;
                }
                reply({
                  accounts: 1,
                  pins: 1,
                  roles: 1,
                  ...(setup.languages ? { languages: setup.languages } : {}),
                  ...(setup.permissions
                    ? { permissions: setup.permissions }
                    : {}),
                });
                break;
              case "account.set_default": {
                const imported = setup.defaultImport;
                if (!imported || frame.args.account_id !== imported.added.id)
                  throw new Error("Expected the newly imported account");
                imported.paid.is_default = false;
                imported.added.is_default = true;
                updated("account.updated", imported.paid);
                updated("account.updated", imported.added);
                reply({
                  account: imported.added,
                  previous_default_id: imported.paid.id,
                });
                break;
              }
              case "account.import.cancel":
                reply({});
                break;
              default:
                send({
                  t: "res",
                  id: frame.id,
                  ev,
                  ok: false,
                  error: {
                    code: "unsupported",
                    message: "Unsupported fixture operation",
                    retryable: false,
                    admitted: false,
                    details: {},
                  },
                });
            }
          }
        }
        return null;
      },
    },
  });
}

const project = "01a254bc-f780-7000-8000-5eed00000001";
const pmRole = {
  title: "Fixture PM",
  session_id: "fixture-full-vendor-session-candidate",
  source_revision: "a".repeat(64),
  key: "pm",
  seat: "pm" as const,
  disposition: "new",
  issue: null,
  project_id: project,
  suggested_account: "source:0",
  selected_account: "source:0",
};
const preview = {
  preview_id: "01a254bc-f780-7000-8000-5eed00000002",
  ready: false,
  accounts: [
    {
      source_id: "work",
      label: "work",
      client: "codex",
      home: "/fixture/existing-accounts/codex-work",
      disposition: "reuse",
      issue: null,
      review: false,
      replacement_required: false,
      paused: false,
      kind: "subscription",
      overage: "none",
      current_ceiling: 95,
      switch_ceiling: null,
      ceiling: 95,
      is_default: true,
    },
  ],
  pins: [
    {
      name: "Fixture project",
      project_id: project,
      disposition: "keep",
      issue: null,
      original: ["work", "metered"],
      reduced: ["work"],
      current: ["work"],
      current_share: 60,
      share: 60,
    },
  ],
  roles: [pmRole],
  projects: [{ id: project, name: "Fixture project" }],
  account_options: [
    {
      selection: "source:0",
      label: "work",
      client: "codex",
      home: "/fixture/existing-accounts/codex-work",
    },
  ],
  not_imported: ["accounts.json/limits"],
} satisfies Accounts_import_preview_result;

for (const locale of ["en", "ru"] as const) {
  const ru = locale === "ru";
  for (const width of [390, 1024, 1200, 1440]) {
    test(`router import at ${width} in ${locale}`, async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, bridge, { locale, preview });
      await page.goto("/?section=settings&settings=accounts");
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      await page
        .getByRole("button", {
          name: ru ? "Импорт настроек роутера" : "Import router settings",
        })
        .click();
      const dialog = page.getByRole("dialog");
      await dialog.getByRole("button", { name: /accounts\.json/ }).click();
      await dialog.getByRole("button", { name: /compact\.json/ }).click();
      await dialog
        .getByRole("button", {
          name: ru ? "Предпросмотр" : "Preview",
          exact: true,
        })
        .click();
      await expect(
        dialog.getByText("work", { exact: false }).first(),
      ).toBeVisible();
      await dialog
        .getByText(ru ? "Не переносится" : "Not imported", { exact: true })
        .click();
      await expect(dialog.getByText("accounts.json/limits")).toBeVisible();
      const confirm = dialog.getByRole("button", {
        name: ru ? "Подтвердить импорт" : "Confirm import",
      });
      await expect(confirm).toBeDisabled();
      await expect
        .poll(() =>
          dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
        )
        .toBe(0);
      await dialog.evaluate((node) => {
        node.scrollTop = 0;
      });
      await shot(page, {
        path: info.outputPath(`router-import-${locale}-${width}-preview.png`),
        animations: "disabled",
      });
      await dialog
        .getByRole("checkbox", {
          name: ru ? /временные паузы/ : /active timed holds/,
        })
        .check();
      await dialog
        .getByRole("checkbox", {
          name: ru ? "Сохранить сокращённый список" : "Apply this reduced list",
        })
        .check();
      await dialog
        .getByRole("button", {
          name: ru ? "Подтвердить ключ роли" : "Confirm this role key",
        })
        .click();
      await dialog
        .getByRole("combobox", {
          name: ru ? "Аккаунт роли" : "Role account",
          exact: true,
        })
        .click();
      await dialog
        .getByRole("option", { name: suggestedAccount(locale), exact: true })
        .click();
      await dialog
        .getByRole("button", {
          name: ru ? "Проверить выбор" : "Review choices",
        })
        .click();
      await expect(confirm).toBeEnabled();
      await confirm.click();
      await expect(dialog.getByRole("status")).toContainText(
        ru ? "Сохранено" : "Saved",
      );
      expect(
        await page.evaluate(
          () => Reflect.get(window, "ADE_IMPORT_CALLS") as string[],
        ),
      ).toContain("account.import.confirm");
    });
  }
}

// ADE-417 (import.md, Answer language): what the import does with a role's
// language, and which roles got one.
const languageLines = {
  ru: [
    "Язык ответов: Русский",
    "Язык ответов: Английский. Он уже задан у роли, импорт его не меняет.",
    "compact.json, sessions[].language, роль «Unknown role»: adehq не знает этот язык. Язык ответов роли не изменится.",
    "Выбор языка ответов для программы агента пока недоступен. Импорт не сохранит этот язык.",
  ],
  en: [
    "Answer language: Russian",
    "Answer language: English. The role already has it, and the import keeps it.",
    "compact.json, sessions[].language, role “Unknown role”: adehq does not know this language. The role's answer language stays as it is.",
    "Reply language selection is currently unavailable for the agent program. The import will not save this language.",
  ],
};
for (const locale of ["en", "ru"] as const) {
  const ru = locale === "ru";
  for (const width of [390, 1024, 1200, 1440])
    test(`router import names the answer languages at ${width} in ${locale}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const found = [
        ["Fixture PM", { status: "copied", answer_language: "ru" }],
        ["Kept role", { status: "kept", answer_language: "en" }],
        ["Unknown role", { status: "unknown", answer_language: null }],
        [
          "OpenCode role",
          { status: "client_unavailable", answer_language: "ru" },
        ],
      ] as const;
      await addCoreBridge(page, bridge, {
        locale,
        preview: {
          ...preview,
          pins: [],
          roles: found.map(([title, language], index) => ({
            ...pmRole,
            title,
            session_id: `fixture-session-${String(index)}`,
            key: index ? `role-${String(index)}` : "pm",
            language,
          })),
        },
      });
      await page.goto("/?section=settings&settings=accounts");
      await page
        .getByRole("button", {
          name: ru ? "Импорт настроек роутера" : "Import router settings",
        })
        .click();
      const dialog = page.getByRole("dialog");
      await dialog.getByRole("button", { name: /accounts\.json/ }).click();
      await dialog.getByRole("button", { name: /compact\.json/ }).click();
      await dialog
        .getByRole("button", {
          name: ru ? "Предпросмотр" : "Preview",
          exact: true,
        })
        .click();
      for (const line of languageLines[locale])
        await expect(dialog.getByText(line, { exact: true })).toBeVisible();
      const warning = dialog.getByText(languageLines[locale][2]!, {
        exact: true,
      });
      await expect(warning).toHaveClass(/accounts-warning/);
      await warning.scrollIntoViewIfNeeded();
      await expect
        .poll(() =>
          dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
        )
        .toBe(0);
      await shot(page, {
        path: info.outputPath(`ade-417-import-${locale}-${width}.png`),
        animations: "disabled",
      });
    });

  test(`router import lists the roles that got a language in ${locale}`, async ({
    page,
  }) => {
    await addCoreBridge(page, bridge, {
      locale,
      preview: {
        ...preview,
        roles: [
          { ...pmRole, language: { status: "copied", answer_language: "ru" } },
        ],
      },
      languages: [
        { role_id: project, title: "Fixture PM", answer_language: "ru" },
      ],
    });
    await page.goto("/?section=settings&settings=accounts");
    const press = (name: string | RegExp) =>
      page.getByRole("button", { name, exact: true }).click();
    await press(ru ? "Импорт настроек роутера" : "Import router settings");
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("button", { name: /accounts\.json/ }).click();
    await dialog.getByRole("button", { name: /compact\.json/ }).click();
    await press(ru ? "Предпросмотр" : "Preview");
    for (const name of [
      ru ? /временные паузы/ : /active timed holds/,
      ru ? "Сохранить сокращённый список" : "Apply this reduced list",
    ])
      await dialog.getByRole("checkbox", { name }).check();
    await press(ru ? "Подтвердить ключ роли" : "Confirm this role key");
    await dialog
      .getByRole("combobox", {
        name: ru ? "Аккаунт роли" : "Role account",
        exact: true,
      })
      .click();
    await dialog
      .getByRole("option", { name: suggestedAccount(locale), exact: true })
      .click();
    await press(ru ? "Проверить выбор" : "Review choices");
    await press(ru ? "Подтвердить импорт" : "Confirm import");
    await expect(
      dialog.getByText(
        ru
          ? "Язык ответов сохранён для ролей:"
          : "Answer language saved for these roles:",
        { exact: true },
      ),
    ).toBeVisible();
    await expect(dialog.getByRole("listitem")).toHaveText(
      ru ? "Fixture PM: Русский" : "Fixture PM: Russian",
    );
  });
}

// ADE-418 (import.md): the permission a role has, before the import and after.
for (const locale of ["en", "ru"] as const) {
  const ru = locale === "ru";
  const asClient = ru ? "Как у агента" : "As the agent has it";
  for (const width of [390, 1024, 1200, 1440])
    test(`router import names the permissions at ${width} in ${locale}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, bridge, {
        locale,
        preview: { ...preview, roles: [{ ...pmRole, permission: "default" }] },
        permissions: [
          { role_id: project, title: "Fixture PM", permission: "default" },
          { role_id: project, title: "Fixture lead", permission: "full" },
        ],
      });
      await page.goto("/?section=settings&settings=accounts");
      const press = (name: string) =>
        page.getByRole("button", { name, exact: true }).click();
      await press(ru ? "Импорт настроек роутера" : "Import router settings");
      const dialog = page.getByRole("dialog");
      const frame = async (name: string) => {
        await expect
          .poll(() =>
            dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
          )
          .toBe(0);
        await shot(page, {
          path: info.outputPath(`ade-418-${name}-${locale}-${width}.png`),
          animations: "disabled",
        });
      };
      await dialog.getByRole("button", { name: /accounts\.json/ }).click();
      await dialog.getByRole("button", { name: /compact\.json/ }).click();
      await press(ru ? "Предпросмотр" : "Preview");
      const line = dialog.getByText(
        `${ru ? "Права" : "Permissions"}: ${asClient}`,
        { exact: true },
      );
      await expect(line).toBeVisible();
      await line.scrollIntoViewIfNeeded();
      await frame("import-preview");
      for (const name of [
        ru ? /временные паузы/ : /active timed holds/,
        ru ? "Сохранить сокращённый список" : "Apply this reduced list",
      ])
        await dialog.getByRole("checkbox", { name }).check();
      await press(ru ? "Подтвердить ключ роли" : "Confirm this role key");
      await dialog
        .getByRole("combobox", {
          name: ru ? "Аккаунт роли" : "Role account",
          exact: true,
        })
        .click();
      await dialog
        .getByRole("option", { name: suggestedAccount(locale), exact: true })
        .click();
      await press(ru ? "Проверить выбор" : "Review choices");
      await press(ru ? "Подтвердить импорт" : "Confirm import");
      await expect(
        dialog.getByText(
          ru ? "Права этих ролей:" : "Permissions of these roles:",
          { exact: true },
        ),
      ).toBeVisible();
      await expect(dialog.getByRole("listitem")).toHaveText([
        `Fixture PM: ${asClient}`,
        `Fixture lead: ${ru ? "Полный доступ" : "Full access"}`,
      ]);
      await frame("import-result");
    });
}

const rules = [
  "accounts.json/accounts[]/api/billing",
  "accounts.json/accounts[]/api/grantOnly",
  "accounts.json/ownerPolicy/noClaudeReviews",
];
const skipped = [
  "accounts.json/accounts[]/usageConfigDir",
  "accounts.json/limits",
  "compact.json/duty/restoreWaitMin",
  "compact.json/sessions[]/client",
];
const manySkipped = Array.from(
  { length: 40 },
  (_, index) =>
    `${index < 20 ? "accounts.json/accounts[]" : "compact.json/sessions[]"}/futureSetting${index + 1}`,
);

for (const locale of ["en", "ru"] as const) {
  const ru = locale === "ru";
  for (const [name, width, ordinary] of [
    ["rules", 390, skipped],
    ["rules", 1024, skipped],
    ["rules", 1200, skipped],
    ["rules", 1440, skipped],
    ["many", 390, manySkipped],
  ] as const) {
    test(`router import names left out fields, ${name} at ${width} in ${locale}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      await addCoreBridge(page, bridge, {
        locale,
        preview: {
          ...preview,
          not_imported: [...ordinary, ...rules].sort(),
          without_effect: rules,
        },
      });
      await page.goto("/?section=settings&settings=accounts");
      await page
        .getByRole("button", {
          name: ru ? "Импорт настроек роутера" : "Import router settings",
        })
        .click();
      const dialog = page.getByRole("dialog");
      await dialog.getByRole("button", { name: /accounts\.json/ }).click();
      await dialog.getByRole("button", { name: /compact\.json/ }).click();
      await dialog
        .getByRole("button", {
          name: ru ? "Предпросмотр" : "Preview",
          exact: true,
        })
        .click();

      // Rules have their own open list. The ordinary list does not repeat them.
      const withoutEffect = dialog.getByRole("region", {
        name: ru
          ? "Эти правила в adehq не действуют"
          : "These rules have no effect in adehq",
      });
      await expect(withoutEffect.locator("code")).toHaveText(rules);
      await expect(withoutEffect).toContainText(
        ru ? "Claude не делает ревью" : "Claude does no reviews",
      );
      const notImported = dialog.locator("details").filter({
        has: page.getByText(ru ? "Не переносится" : "Not imported", {
          exact: true,
        }),
      });
      await expect(notImported.locator("summary")).toContainText(
        String(ordinary.length),
      );
      await notImported.locator("summary").click();
      await expect(notImported.locator("code")).toHaveText(
        [...ordinary].sort(),
      );
      await expect(notImported.locator("code").last()).toBeVisible();
      await expect(
        dialog.getByRole("button", {
          name: ru ? "Подтвердить импорт" : "Confirm import",
        }),
      ).toBeDisabled();

      expect(
        await dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
      ).toBe(0);
      // A long path wraps between its parts, never inside a name.
      expect(
        await dialog.locator(".import-fields code").evaluateAll((paths) =>
          paths.flatMap((path) =>
            Array.from(path.childNodes)
              .filter((node) => node.nodeType === Node.TEXT_NODE)
              .filter((node) => {
                const range = document.createRange();
                range.selectNodeContents(node);
                return range.getClientRects().length > 1;
              })
              .map((node) => node.textContent),
          ),
        ),
      ).toEqual([]);
      await withoutEffect.evaluate((node) =>
        node.scrollIntoView({ block: "start", behavior: "instant" }),
      );
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(page, {
        path: info.outputPath(`ade-443-import-${name}-${locale}-${width}.png`),
        animations: "disabled",
      });
    });
  }
}

for (const expiry of ["review", "confirm"] as const) {
  test(`router choices survive expiry during ${expiry}`, async ({ page }) => {
    const source =
      expiry === "review"
        ? preview
        : {
            ...preview,
            roles: [
              ...preview.roles,
              {
                ...pmRole,
                title: "Changed role",
                session_id: "fixture-second-session",
                source_revision: "b".repeat(64),
                key: "design",
                seat: "worker" as const,
              },
            ],
          };
    await addCoreBridge(page, bridge, {
      locale: "en",
      preview: source,
      expiry,
    });
    await page.goto("/?section=settings&settings=accounts");
    await page.getByRole("button", { name: "Import router settings" }).click();
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("button", { name: /accounts\.json/ }).click();
    await dialog.getByRole("button", { name: /compact\.json/ }).click();
    await dialog.getByRole("button", { name: "Preview", exact: true }).click();
    const holds = dialog.getByRole("checkbox", { name: /active timed holds/ });
    const reduced = dialog.getByRole("checkbox", {
      name: "Apply this reduced list",
    });
    const pm = dialog.locator("article").filter({
      has: page.getByRole("heading", { name: "Fixture PM", exact: true }),
    });
    const changed = dialog.locator("article").filter({
      has: page.getByRole("heading", { name: "Changed role", exact: true }),
    });
    const review = dialog.getByRole("button", { name: "Review choices" });
    const confirm = dialog.getByRole("button", { name: "Confirm import" });
    if (expiry === "confirm") {
      await changed.getByRole("checkbox", { name: "Skip this row" }).check();
    }
    await holds.check();
    await reduced.check();
    const account = dialog.locator("article").filter({
      has: page.getByRole("heading", { name: /^work/ }),
    });
    const ceiling = account.getByRole("spinbutton", {
      name: "Subscription ceiling (%)",
    });
    await ceiling.fill("93");
    await pm.getByRole("button", { name: "Confirm this role key" }).click();
    const roleAccount = pm.getByRole("combobox", {
      name: "Role account",
      exact: true,
    });
    await roleAccount.click();
    await pm
      .getByRole("option", { name: suggestedAccount("en"), exact: true })
      .click();
    await review.click();
    await expect(confirm).toBeEnabled();
    if (expiry === "confirm") {
      await confirm.click();
    }
    await expect(dialog.getByRole("status")).toContainText(
      "Choices for unchanged rows were kept",
    );
    await expect(holds).toBeChecked();
    await expect(reduced).toBeChecked();
    await expect(ceiling).toHaveValue("93");
    await expect(
      pm.getByLabel("Role key (pm, lead or a worker slug)"),
    ).toHaveValue("pm");
    await expect(pm.getByText(/New or changed/)).toHaveCount(0);
    if (expiry === "confirm") {
      await expect(roleAccount).toHaveText("work · Codex");
      await expect(changed.getByText(/New or changed/)).toBeVisible();
      const skip = changed.getByRole("checkbox", { name: "Skip this row" });
      await expect(skip).not.toBeChecked();
      await expect(confirm).toBeDisabled();
      await skip.check();
      await review.click();
    } else {
      await expect(roleAccount).toHaveText(suggestedAccount("en"));
      await expect(dialog.getByText(/New or changed/)).toHaveCount(0);
    }
    await confirm.click();
    await expect(dialog.getByRole("status")).toContainText("Saved");
  });
}

// ADE-512: the lists of the window are the app's own dropdown.
const manyProjects = Array.from({ length: 14 }, (_, index) => ({
  id: index
    ? `01a254bc-f780-7000-8000-${String(100 + index).padStart(12, "0")}`
    : project,
  name: index ? `Studio project ${String(index)}` : "Fixture project",
}));
const openChoices = {
  ...preview,
  accounts: [
    ...preview.accounts,
    {
      ...preview.accounts[0]!,
      source_id: "studio",
      label: "studio",
      disposition: "new",
      kind: null,
      overage: null,
      is_default: false,
    },
  ],
  roles: [{ ...pmRole, project_id: null }],
  projects: manyProjects,
} satisfies Accounts_import_preview_result;

async function openImport(page: Page, locale: "en" | "ru") {
  const text = catalogs[locale].accounts.importRouter;
  await addCoreBridge(page, bridge, { locale, preview: openChoices });
  await page.goto("/?section=settings&settings=accounts");
  await page.getByRole("button", { name: text.title, exact: true }).click();
  const dialog = page.getByRole("dialog");
  for (const file of ["accounts.json", "compact.json"])
    await dialog.getByRole("button", { name: text.selectFile(file) }).click();
  await dialog.getByRole("button", { name: text.preview, exact: true }).click();
  const field = (name: string) =>
    dialog.getByRole("combobox", { name, exact: true });
  await expect(field(text.roleAccount)).toHaveText(text.choose);
  await expect(dialog.locator("select")).toHaveCount(0);
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  return { text, dialog, field };
}

for (const locale of ["en", "ru"] as const) {
  test(`import lists are chosen by keyboard in ${locale}`, async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const { text, dialog, field } = await openImport(page, locale);
    const kind = field(text.kind);
    await kind.focus();
    await page.keyboard.press("ArrowDown");
    await expect(kind).toHaveAttribute("aria-expanded", "true");
    await page.keyboard.press("ArrowDown");
    // Escape leaves the value and closes the list alone, not the window.
    await page.keyboard.press("Escape");
    await expect(kind).toHaveAttribute("aria-expanded", "false");
    await expect(dialog).toBeVisible();
    await expect(kind).toBeFocused();
    await expect(kind).toHaveText(text.choose);

    await page.keyboard.press("Enter");
    await page.keyboard.press("ArrowDown");
    await page.keyboard.press("Enter");
    await expect(kind).toHaveText(text.kinds.subscription);
    await expect(kind).toBeFocused();
    const overage = field(text.overage);
    await overage.focus();
    await page.keyboard.press("End");
    await page.keyboard.press("Enter");
    await expect(overage).toHaveText(text.overages.unknown);
    const place = field(text.project);
    await place.focus();
    await page.keyboard.press("End");
    await page.keyboard.press("Enter");
    await expect(place).toHaveText("Studio project 13");
    // Typing a label's first letters finds it, as in the system list.
    const roleAccount = field(text.roleAccount);
    await roleAccount.focus();
    await page.keyboard.type("work");
    await page.keyboard.press("Enter");
    await expect(roleAccount).toHaveText(suggestedAccount(locale));

    await dialog.getByLabel(text.holds).check();
    await dialog.getByLabel(text.applyReduced).check();
    await dialog.getByRole("button", { name: text.useKey }).click();
    await dialog.getByRole("button", { name: text.refresh }).click();
    // The fixture is ready only for a request with this account.
    await expect(
      dialog.getByRole("button", { name: text.confirm }),
    ).toBeEnabled();
    await expect(roleAccount).toHaveText(suggestedAccount(locale));
  });

  test.describe(`touch in ${locale}`, () => {
    test.use({ hasTouch: true });
    test(`import lists are chosen by touch at 390 in ${locale}`, async ({
      page,
    }) => {
      await page.setViewportSize({ width: 390, height: 844 });
      const { text, dialog, field } = await openImport(page, locale);
      for (const [name, option] of [
        [text.kind, text.kinds.api_key],
        [text.overage, text.overages.possible],
        [text.project, "Studio project 12"],
        [text.roleAccount, suggestedAccount(locale)],
      ] as const) {
        const list = field(name);
        await list.scrollIntoViewIfNeeded();
        expect((await list.boundingBox())!.height).toBeGreaterThanOrEqual(44);
        await list.tap();
        const row = dialog.getByRole("option", { name: option, exact: true });
        await row.scrollIntoViewIfNeeded();
        expect((await row.boundingBox())!.height).toBeGreaterThanOrEqual(44);
        await row.tap();
        await expect(list).toHaveText(option);
        await expect(list).toHaveAttribute("aria-expanded", "false");
      }
      await expect(dialog).toBeVisible();
    });
  });

  for (const width of [390, 1024, 1200, 1440])
    test(`an import list opens whole in the scrolled window at ${width} in ${locale}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const { text, dialog, field } = await openImport(page, locale);
      const capture = (name: string) =>
        shot(page, {
          path: info.outputPath(
            `ade-512-import-${name}-${locale}-${width}.png`,
          ),
          animations: "disabled",
        });
      const kind = field(text.kind);
      await kind.evaluate((node) => node.scrollIntoView({ block: "center" }));
      await capture("account");
      const place = field(text.project);
      const popup = dialog.locator(".dropdown-popup:visible");
      for (const block of ["start", "end"] as const) {
        await place.evaluate(
          (node, at) => node.scrollIntoView({ block: at }),
          block,
        );
        const before = await dialog.evaluate((node) => node.scrollTop);
        expect(before).toBeGreaterThan(0);
        await place.click();
        await expect(popup).toHaveCount(1);
        // Every edge of the list is on the screen and nothing covers or cuts it.
        await expect
          .poll(() =>
            popup.evaluate((node) => {
              const box = node.getBoundingClientRect();
              const middle = (box.left + box.right) / 2;
              return [
                [middle, box.top + 3],
                [middle, box.bottom - 3],
                [box.left + 3, (box.top + box.bottom) / 2],
                [box.right - 3, (box.top + box.bottom) / 2],
              ].every(([x, y]) =>
                node.contains(document.elementFromPoint(x!, y!)),
              );
            }),
          )
          .toBe(true);
        expect(await dialog.evaluate((node) => node.scrollTop)).toBe(before);
        await capture(`list-${block}`);
        await page.keyboard.press("Escape");
        await expect(popup).toHaveCount(0);
      }
      await field(text.roleAccount).click();
      await expect(popup).toHaveCount(1);
      await capture("role-account");
      await page.keyboard.press("Escape");
      expect(
        await dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
      ).toBe(0);
    });
}

/**
 * Scrolls the window in place under a mouse that lies still, sends its move
 * once more from the same point, and says which rows the open list highlights
 * meanwhile and how many moves the page itself heard.
 */
async function rowsOverStillMouse(
  field: Locator,
  mouse: { x: number; y: number },
) {
  return field.evaluate(async (button, { x, y }) => {
    const rows = new Set<string>();
    const sample = async (frames: number) => {
      for (let frame = 0; frame < frames; frame++) {
        await new Promise((done) => requestAnimationFrame(done));
        const row = button.getAttribute("aria-activedescendant");
        rows.add((row && document.getElementById(row)?.textContent) || "");
      }
    };
    let moves = 0;
    const heard = () => moves++;
    window.addEventListener("pointermove", heard, true);
    const scroller = button.closest('[role="dialog"], dialog')!;
    const top = scroller.scrollTop;
    for (const at of [top + 1, top - 1, top]) scroller.scrollTop = at;
    await sample(60);
    window.removeEventListener("pointermove", heard, true);
    const under = document.elementFromPoint(x, y);
    if (!under?.closest('[role="option"]'))
      throw new Error("The mouse does not lie on the list");
    under.dispatchEvent(
      new PointerEvent("pointermove", {
        bubbles: true,
        clientX: x,
        clientY: y,
      }),
    );
    await sample(5);
    return { rows: [...rows], moves };
  }, mouse);
}

// ADE-575: WebKit repeats the last pointermove after a scroll. Only a mouse
// that has moved takes a row, so the keys count from the list's own one.
test("a list keeps its row over a mouse that lies still", async ({
  page,
  browserName,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  const { text, dialog, field } = await openImport(page, "ru");
  const row = (name: string) =>
    dialog.getByRole("option", { name, exact: true });
  /** Opens the list by keyboard and leaves the mouse on the row. */
  const restOn = async (list: Locator, name: string) => {
    await list.focus();
    await page.keyboard.press("ArrowDown");
    await expect(list).toHaveAttribute("aria-expanded", "true");
    const box = await row(name).boundingBox();
    if (!box) throw new Error("The list is not drawn");
    const mouse = {
      x: Math.round(box.x + box.width / 2),
      y: Math.round(box.y + box.height / 2),
    };
    await page.mouse.move(mouse.x, mouse.y);
    await expect(row(name)).toHaveAttribute("data-active", "");
    return mouse;
  };

  const kind = field(text.kind);
  const mouse = await restOn(kind, text.kinds.prepaid);
  await page.keyboard.press("Escape");
  await expect(kind).toHaveAttribute("aria-expanded", "false");
  await expect(kind).toHaveText(text.choose);
  const reopened = async (name: string) => {
    await page.keyboard.press("Enter");
    await expect(kind).toHaveAttribute("aria-expanded", "true");
    const { rows, moves } = await rowsOverStillMouse(kind, mouse);
    if (browserName === "webkit") expect(moves).toBeGreaterThan(0);
    expect(rows).toEqual([name]);
  };
  await reopened(text.choose);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(kind).toHaveText(text.kinds.subscription);
  await reopened(text.kinds.subscription);
  await page.keyboard.press("Escape");
  await expect(kind).toHaveText(text.kinds.subscription);

  // The keys scroll a long list under the mouse.
  const place = field(text.project);
  const still = await restOn(place, "Studio project 2");
  await page.keyboard.press("End");
  const { rows } = await rowsOverStillMouse(place, still);
  expect(rows).toEqual(["Studio project 13"]);
  await page.keyboard.press("Enter");
  await expect(place).toHaveText("Studio project 13");
});

// ADE-549: a name is as wide as the lists above and below it.
for (const width of [390, 1440])
  test(`the role key is as wide as the lists beside it at ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const { text, dialog, field } = await openImport(page, "ru");
    const span = async (item: Locator) => {
      const box = (await item.boundingBox())!;
      return [Math.round(box.x), Math.round(box.width)];
    };
    const key = dialog.getByLabel(text.roleKey);
    expect(await span(key)).toEqual(await span(field(text.roleAccount)));
    expect(
      await span(dialog.getByRole("textbox", { name: text.label })),
    ).toEqual(await span(field(text.kind)));
    expect(
      await dialog.evaluate((node) => node.scrollWidth - node.clientWidth),
    ).toBe(0);
    await key.evaluate((node) => node.scrollIntoView({ block: "center" }));
    await shot(page, {
      path: info.outputPath(`ade-549-import-key-ru-${width}.png`),
      animations: "disabled",
    });
  });

test(
  "ADE-914 router import offers the newly added subscription as an explicit default in English",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const paid: Common_Account = {
      id: "01a254bc-f780-7000-8000-5eed00000041",
      label: "Usage-billed account for production and incident response",
      client: "codex",
      kind: "prepaid",
      overage: "none",
      home: {
        path: "/fixture/codex-paid",
        canonical_path: "/fixture/codex-paid",
        location: "elsewhere",
        origin: "adopted",
        state: "ok",
      },
      is_default: true,
      sign_in: {
        state: "unknown",
        source: "none",
        method: null,
        checked_at: null,
        identity: null,
        plan: null,
        expires_at: null,
      },
      limits: null,
      projection: "none",
      created_at: "2026-12-26T00:00:00.000Z",
      updated_at: "2026-12-26T00:00:00.000Z",
    };
    const row = {
      ...preview.accounts[0]!,
      disposition: "new",
      is_default: false,
    };
    const added: Common_Account = {
      ...paid,
      id: "01a254bc-f780-7000-8000-5eed00000042",
      label: row.label,
      kind: "subscription",
      is_default: false,
      home: { ...paid.home, path: row.home, canonical_path: row.home },
    };
    await page.setViewportSize({ width: 800, height: 600 });
    await addCoreBridge(page, bridge, {
      locale: "en",
      preview: {
        ...preview,
        accounts: [row],
        pins: [],
        roles: [],
        ready: true,
      },
      defaultImport: { paid, added },
    });
    await page.goto("/?section=settings&settings=accounts");
    await page
      .getByRole("button", { name: "Import router settings", exact: true })
      .click();
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("button", { name: /accounts\.json/ }).click();
    await dialog.getByRole("button", { name: /compact\.json/ }).click();
    await dialog.getByRole("button", { name: "Preview", exact: true }).click();
    await dialog
      .getByRole("button", { name: "Confirm import", exact: true })
      .click();
    const offer = dialog.getByRole("button", {
      name: "Make default: work",
      exact: true,
    });
    await expect(offer).toHaveAccessibleDescription(
      `The default is now “${paid.label}”, and it is paid.`,
    );
    const calls = () =>
      page.evaluate(() => Reflect.get(window, "ADE_IMPORT_CALLS") as string[]);
    expect(await calls()).not.toContain("account.set_default");
    await offer.click();
    await expect(offer).toHaveCount(0);
    expect(
      (await calls()).filter((op) => op === "account.set_default"),
    ).toHaveLength(1);
  },
);
