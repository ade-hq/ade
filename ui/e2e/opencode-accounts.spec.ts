import { expect, test } from "@playwright/test";
import { expectColumns } from "./support/columns";
import { addCoreBridge, shot, type FixtureBuild } from "./support/core-build";
import type {
  Common_Account,
  Common_account_create_args,
} from "../src/ipc/wire.generated";

/** With `language` OpenCode 2 can be set up, and the screen speaks it. */
type Setup = FixtureBuild & { language?: "ru" | "en" };

/** What the page holds for the cases that set OpenCode 2 up. */
interface Bridge {
  calls: { op: string; args: unknown }[];
  /** The core's word after the sign-in tab has stored a sign-in. */
  signedIn(): void;
}

function coreBridge(setup: Setup) {
  if (setup.language)
    localStorage.setItem("ade.ui.language.v1", setup.language);
  const at = "2026-12-16T00:00:00.000Z";
  const epoch = "01a254bc-f780-7000-8000-1c0000000000";
  const core = {
    version: setup.build,
    build: setup.build,
    instance_id: epoch,
    boot: "fixture",
    state: "ready",
    started_at: at,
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
    store: {
      state: "ok",
      schema_version: 18,
      path: "/state/ade.sqlite3",
      last_backup: null,
      last_backup_missing: false,
    },
    environment: { source: "inherited", warning: null, read_at: at },
    git: { available: true, version: null },
    projects_root: "/projects",
  };
  const clients = [
    "claude_code",
    "codex",
    "qwen_code",
    "antigravity",
    "open_code2",
  ].map((client) => ({
    client,
    installed: false,
    program: null,
    version: null,
    home_variable: null,
    default_home: null,
    multi_account: client !== "antigravity",
    checked_at: at,
    ...(client === "open_code2" && {
      launch_available: false,
      home_variables: [
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_STATE_HOME",
      ],
    }),
    ...(client === "open_code2" &&
      setup.language && {
        launch_available: undefined,
        installed: true,
        program: "/usr/local/bin/opencode2",
        version: "2.5.1",
      }),
  }));
  const callbacks = new Map<number, (message: unknown) => void>();
  let channel: ((message: unknown) => void) | undefined;
  let index = 0;
  let callbackId = 0;
  const encoder = new TextEncoder();
  const decoder = new TextDecoder();
  const send = (frame: object) => {
    const payload = encoder.encode(JSON.stringify(frame));
    const message = new Uint8Array(payload.length + 1);
    message.set(payload, 1);
    channel?.({ index: index++, message });
  };
  let ev = 1;
  const accounts: Common_Account[] = [];
  const calls: Bridge["calls"] = [];
  const emit = (name: string, data: object) =>
    send({ t: "evt", sub: 1, ev: ++ev, name, data });
  const create = (args: Common_account_create_args) => {
    const path = "/state/accounts/open_code2/01a254bc";
    const account: Common_Account = {
      id: "01a254bc-f780-7006-8006-1c0000000006",
      client: args.client,
      label: args.label,
      kind: args.kind,
      overage: args.overage ?? "unknown",
      home: {
        path,
        canonical_path: path,
        location: "ade",
        origin: "created",
        state: "ok",
      },
      is_default: true,
      projection: "ade",
      sign_in: {
        state: "unknown",
        source: "none",
        method: null,
        identity: null,
        plan: null,
        expires_at: null,
        checked_at: null,
      },
      limits: null,
      created_at: at,
      updated_at: at,
    };
    accounts.push(account);
    emit("account.added", { account });
    return { account, outcome: "created" };
  };
  const bridge: Bridge = {
    calls,
    signedIn() {
      const account = accounts[0]!;
      account.sign_in = {
        ...account.sign_in,
        state: "configured",
        source: "credential_present",
        checked_at: at,
      };
      emit("account.updated", { account });
    },
  };
  const results: Record<string, object> = {
    "core.status": { ...status, limits },
    "events.subscribe": {
      sub: 1,
      cursor: { epoch, ev },
      snapshot: {
        core: status,
        projects: [],
        terminals: [],
        operations: [],
        worktrees: [],
        accounts: [],
      },
    },
    "account.list": { accounts },
    "account.detect": { clients, candidates: [] },
    ...(setup.language && {
      "account.sign_in": {
        terminal_id: "01a254bc-f780-7007-8007-1c0000000007",
      },
    }),
  };
  Object.assign(window, {
    isTauri: true,
    ADE_BRIDGE: bridge,
    __TAURI_INTERNALS__: {
      transformCallback(callback: (message: unknown) => void) {
        callbacks.set(++callbackId, callback);
        return callbackId;
      },
      unregisterCallback(id: number) {
        callbacks.delete(id);
      },
      async invoke(command: string, args: unknown) {
        switch (command) {
          case "core_open":
            channel = callbacks.get(
              (args as { channel: { id: number } }).channel.id,
            );
            index = 0;
            return { conn: 1 };
          case "desktop_build":
            return setup.desktop;
          case "list_repositories":
            return [];
          case "core_send": {
            const frame = JSON.parse(
              decoder.decode((args as Uint8Array).subarray(1)),
            ) as { t: string; id: number; op: string; args: unknown };
            if (frame.t === "hello") {
              send({
                t: "welcome",
                protocol: 1,
                core,
                features: ["agents", "accounts"],
                limits,
                principal: { kind: "owner", via: "peer" },
                grants: [{ ops: ["*"], scope: { kind: "all" } }],
              });
            }
            if (frame.t === "req") {
              calls.push({ op: frame.op, args: frame.args });
              const result =
                frame.op === "account.create"
                  ? create(frame.args as Common_account_create_args)
                  : results[frame.op];
              send(
                result
                  ? { t: "res", id: frame.id, ev, ok: true, result }
                  : {
                      t: "res",
                      id: frame.id,
                      ev,
                      ok: false,
                      error: {
                        code: "unsupported",
                        message: "unsupported",
                        retryable: false,
                        admitted: false,
                        details: {},
                      },
                    },
              );
            }
            return null;
          }
          default:
            return null;
        }
      },
    },
  });
}

for (const width of [390, 1024, 1200, 1440]) {
  test(`OpenCode 2 is listed with account setup held at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: 900 });
    await addCoreBridge(page, coreBridge, {});
    await page.goto("/?section=settings&settings=accounts");
    await expectColumns(page);
    const card = page.locator(
      'section.accounts-client[data-client="open_code2"]',
    );
    await expect(
      card.getByRole("heading", { name: "OpenCode 2", exact: true }),
    ).toBeVisible();
    await expect(card.locator("p")).toHaveCount(3);
    await expect(card.getByRole("button")).toHaveCount(0);
    await expect(card.getByRole("combobox")).toHaveCount(0);
    await card.scrollIntoViewIfNeeded();
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth),
    ).toBeLessThanOrEqual(width);
    await shot(page, {
      path: info.outputPath(`opencode-accounts-${width}.png`),
    });
  });

  test(`the OpenCode 2 option is unavailable on the Agents page at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: 900 });
    await page.goto("/?project=demo-lotos&tab=agents");
    await expectColumns(page);
    await expect(
      page.getByRole("tab", { name: "Агенты", exact: true }),
    ).toBeVisible();
    if (width > 390) {
      await expect(page.locator(".rail .project-list")).toBeVisible();
    }
    await shot(page, { path: info.outputPath(`opencode-agents-${width}.png`) });
    await page
      .getByRole("button", { name: "Добавить роль", exact: true })
      .click();
    const form = page.getByRole("form", { name: "Добавить роль", exact: true });
    await expect(form).toBeVisible();
    const client = form.getByRole("combobox", {
      name: "Программа агента",
      exact: true,
    });
    await client.click();
    const choices = form.getByRole("listbox", {
      name: "Программа агента",
      exact: true,
    });
    await expect(
      choices.getByRole("option", { name: "Claude", exact: true }),
    ).toBeVisible();
    await expect(
      choices.getByRole("option", { name: "OpenCode 2", exact: true }),
    ).toHaveCount(0);
    await client.press("Escape");
    await expect(choices).toBeHidden();
    await expectColumns(page);
    await shot(page, {
      path: info.outputPath(`opencode-role-form-${width}.png`),
    });
  });
}

/** The same words as in `ui/src/i18n`, so that a change there is seen here. */
const words = {
  ru: {
    about: [
      "Текущая версия OpenCode, для новых настроек и плагинов OpenCode 2.",
      "Создание картинок и видео, автоматизации OpenCode и публикация файлов в OpenCode Console в adehq выключены.",
      "При первом поиске в интернете OpenCode сам спросит в своей вкладке: разрешить поиск, выбрать сервис или выключить его. Если не ответить за минуту, этот поиск отменится. Слова разрешённого поиска уходят в сторонний сервис: его выберет OpenCode, если вы не выбрали сами.",
    ],
    menu: "Добавить аккаунт OpenCode 2",
    add: "Новый аккаунт",
    create: "Создать",
    step: "Остался один шаг, вход: откроется терминал, в нём вы выберете поставщика моделей и войдёте. Для модели на этом компьютере вход не нужен.",
    keyStep:
      "Остался один шаг, вход: откроется терминал, в нём вы выберете поставщика моделей и введёте ключ.",
    signIn: "Войти",
    more: "Действия: OpenCode 2",
    keyHelp: "Как настроить ключ",
    done: "Вход настроен",
    key: "Ключ API, оплата по использованию",
    keyNote:
      "adehq не хранит ключи. После добавления нажмите «Войти» и введите ключ в терминале: его сохранит сам OpenCode.",
  },
  en: {
    about: [
      "Current OpenCode. Choose it for new setups and OpenCode 2 plugins.",
      "Image and video generation, OpenCode automations and publishing files to OpenCode Console are off in adehq.",
      "At its first web search OpenCode asks in its own tab: allow searching, choose a service, or switch it off. With no answer in a minute, that search is cancelled. The words of an allowed search go to an outside service: OpenCode picks it unless you choose one.",
    ],
    menu: "Add an OpenCode 2 account",
    add: "New account",
    create: "Create",
    step: "One step is left, the sign-in: a terminal opens, and you choose a model provider there and sign in. A model on this computer needs no sign-in.",
    keyStep:
      "One step is left, the sign-in: a terminal opens, and you choose the model provider there and enter the key.",
    signIn: "Sign in",
    more: "Actions: OpenCode 2",
    keyHelp: "How to set up the key",
    done: "Sign-in set up",
    key: "API key, pay per use",
    keyNote:
      "adehq keeps no keys. After adding, press Sign in and type the key in the terminal: OpenCode itself keeps it.",
  },
} as const;

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1440])
    test(`a new OpenCode 2 account leaves one step, the sign-in, in ${language} at ${width}px`, async ({
      page,
    }, info) => {
      const text = words[language];
      const frame = (name: string) =>
        info.outputPath(`opencode-${name}-${language}-${width}.png`);
      const calls = (op: string) =>
        page.evaluate(
          (op) =>
            (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.calls
              .filter((call) => call.op === op)
              .map((call) => call.args),
          op,
        );
      await page.setViewportSize({ width, height: 900 });
      await addCoreBridge(page, coreBridge, { language });
      await page.goto("/?section=settings&settings=accounts");
      const card = page.locator(
        'section.accounts-client[data-client="open_code2"]',
      );
      const sizes: number[] = [];
      for (const line of text.about) {
        const shown = card.getByText(line, { exact: true });
        await expect(shown).toBeVisible();
        sizes.push(
          await shown.evaluate((line) =>
            Number.parseFloat(getComputedStyle(line).fontSize),
          ),
        );
      }
      // What OpenCode is comes first; the two hints under it are smaller.
      expect(sizes[1]).toBeLessThan(sizes[0]!);
      expect(sizes[2]).toBe(sizes[1]);

      await card.getByRole("button", { name: text.menu, exact: true }).click();
      await card.getByRole("button", { name: text.add, exact: true }).click();
      const form = card.getByRole("textbox").first();
      await expect(form).toHaveValue("OpenCode 2");
      await card.scrollIntoViewIfNeeded();
      await shot(card, { path: frame("new-account") });
      await card
        .getByRole("button", { name: text.create, exact: true })
        .click();
      await expect
        .poll(() => calls("account.create"))
        .toEqual([
          expect.objectContaining({
            client: "open_code2",
            label: "OpenCode 2",
            make_default: true,
          }),
        ]);

      // The step stands in the row, with nothing to open first.
      const row = card.locator("li.account");
      const step = row.getByText(text.step, { exact: true });
      const signIn = row.getByRole("button", {
        name: text.signIn,
        exact: true,
      });
      await expect(step).toBeVisible();
      await expect(signIn).toHaveCount(1);
      for (const line of text.about)
        await expect(card.getByText(line, { exact: true })).toBeVisible();
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(card, { path: frame("sign-in-step") });
      await signIn.click();
      await expect
        .poll(() => calls("account.sign_in"))
        .toEqual([{ account_id: await row.getAttribute("data-account-id") }]);

      await page.evaluate(() =>
        (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.signedIn(),
      );
      await expect(row.getByText(text.done, { exact: true })).toBeVisible();
      await expect(step).toHaveCount(0);
      await shot(card, { path: frame("signed-in") });
    });

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1440])
    test(`an OpenCode 2 account saved as an API key has its sign-in in the open, in ${language} at ${width}px`, async ({
      page,
    }, info) => {
      const text = words[language];
      const calls = (op: string) =>
        page.evaluate(
          (op) =>
            (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.calls
              .filter((call) => call.op === op)
              .map((call) => call.args),
          op,
        );
      // The whole form fits, so no picture is taken of a page that has scrolled.
      await page.setViewportSize({ width, height: 1600 });
      await addCoreBridge(page, coreBridge, { language });
      await page.goto("/?section=settings&settings=accounts");
      const card = page.locator(
        'section.accounts-client[data-client="open_code2"]',
      );
      await card.getByRole("button", { name: text.menu, exact: true }).click();
      await card.getByRole("button", { name: text.add, exact: true }).click();
      await card.getByRole("radio", { name: text.key, exact: true }).check();
      await expect(card.getByText(text.keyNote, { exact: true })).toBeVisible();
      await shot(card, {
        path: info.outputPath(`opencode-key-form-${language}-${width}.png`),
      });
      await card
        .getByRole("button", { name: text.create, exact: true })
        .click();
      await expect
        .poll(() => calls("account.create"))
        .toEqual([
          expect.objectContaining({ client: "open_code2", kind: "api_key" }),
        ]);

      // A provider's key is typed in the same terminal, and the step says so.
      const row = card.locator("li.account");
      const step = row.getByText(text.keyStep, { exact: true });
      const help = row.getByText(text.keyHelp, { exact: true });
      const signIn = row.getByRole("button", {
        name: text.signIn,
        exact: true,
      });
      await expect(step).toBeVisible();
      await expect(signIn).toHaveCount(1);
      await expect(help).toHaveCount(1);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(card, {
        path: info.outputPath(`opencode-key-step-${language}-${width}.png`),
      });
      await signIn.click();
      await expect
        .poll(() => calls("account.sign_in"))
        .toEqual([{ account_id: await row.getAttribute("data-account-id") }]);

      await page.evaluate(() =>
        (window as unknown as { ADE_BRIDGE: Bridge }).ADE_BRIDGE.signedIn(),
      );
      await expect(row.getByText(text.done, { exact: true })).toBeVisible();
      await expect(step).toHaveCount(0);
      // The account still pays by use.
      await row.locator(".account-label").click();
      await expect(row.getByText(text.key, { exact: true })).toBeVisible();
      await expect(help).toHaveCount(0);
      await shot(card, {
        path: info.outputPath(`opencode-key-set-${language}-${width}.png`),
      });

      // Another key is typed in the same sign-in, from the account's menu.
      await expect(signIn).toBeHidden();
      await row.getByRole("button", { name: text.more, exact: true }).click();
      await expect(signIn).toBeVisible();
      await shot(page, {
        path: info.outputPath(`opencode-key-menu-${language}-${width}.png`),
      });
      await signIn.click();
      await expect
        .poll(async () => (await calls("account.sign_in")).length)
        .toBe(2);
    });
