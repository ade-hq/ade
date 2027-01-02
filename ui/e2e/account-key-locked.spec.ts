import { expect, test, type Page } from "@playwright/test";
import {
  accounts,
  addControlCore,
  controlRequests,
  keyAccount,
  publishTerminal,
  terminals,
  updateAccount,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";

type KeyOperation =
  | "account.key_add"
  | "account.key_check"
  | "account.key_remove"
  | "account.remove";

type Refusal = { code: "key_unusable" | "account_unusable"; details: object };

async function refuseKeyOperation(
  page: Page,
  operation: KeyOperation,
  refusal: Refusal,
) {
  await page.addInitScript(
    ({ operation, refusal }) => {
      type Bridge = {
        invoke: (command: string, args: unknown) => Promise<unknown>;
        transformCallback: (callback: (frame: unknown) => void) => number;
      };
      const decoder = new TextDecoder();
      const encoder = new TextEncoder();
      let requestId: number | undefined;
      let bridge: Bridge | undefined;
      const existing = (window as unknown as { __TAURI_INTERNALS__?: Bridge })
        .__TAURI_INTERNALS__;
      localStorage.setItem("ade.ui.language.v1", "en");
      Object.defineProperty(window, "__TAURI_INTERNALS__", {
        configurable: true,
        get: () => bridge,
        set: (source: Bridge) => {
          bridge = {
            ...source,
            invoke(command, args) {
              if (command === "core_send") {
                const frame = JSON.parse(
                  decoder.decode((args as Uint8Array).subarray(1)),
                ) as { op?: string; id: number };
                if (frame.op === operation) requestId = frame.id;
              }
              return source.invoke(command, args);
            },
            transformCallback(callback) {
              return source.transformCallback((raw) => {
                const envelope = raw as { index: number; message: Uint8Array };
                if (envelope.message?.[0] === 0) {
                  const frame = JSON.parse(
                    decoder.decode(envelope.message.subarray(1)),
                  ) as { t: string; id: number; ev: number };
                  if (frame.t === "res" && frame.id === requestId) {
                    const body = encoder.encode(
                      JSON.stringify({
                        t: "res",
                        id: frame.id,
                        ev: frame.ev,
                        ok: false,
                        error: {
                          code: refusal.code,
                          message: "The key operation was refused.",
                          admitted: false,
                          retryable: true,
                          details: refusal.details,
                        },
                      }),
                    );
                    const message = new Uint8Array(body.length + 1);
                    message.set(body, 1);
                    callback({ index: envelope.index, message });
                    return;
                  }
                }
                callback(raw);
              });
            },
          };
        },
      });
      if (existing) Object.assign(window, { __TAURI_INTERNALS__: existing });
    },
    { operation, refusal },
  );
}

const fixture = accounts.find(({ id }) => id === keyAccount)!;
const label = "Work OpenAI API";
const cleanupOp = "019c0000-0000-7000-8000-000000000002";

for (const scene of [
  {
    language: "ru",
    width: 390,
    addMenu: "Добавить аккаунт Codex",
    add: "Добавить ключ API",
    replace: "Заменить ключ",
    details: `Подробнее: ${label}`,
    key: "Ключ",
    cancel: "Отмена",
    notice:
      "Запускать агентов с этим ключом adehq пока не умеет. Добавить и проверить ключ можно уже сейчас.",
  },
  {
    language: "en",
    width: 1440,
    addMenu: "Add a Codex account",
    add: "Add API key",
    replace: "Replace key",
    details: `Details: ${label}`,
    key: "Key",
    cancel: "Cancel",
    notice:
      "adehq cannot start agents on this key yet. You can add and check the key now.",
  },
]) {
  test(`key launch notice stands above both fields in ${scene.language}`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize({ width: scene.width, height: 900 });
    await page.addInitScript(
      (language) => localStorage.setItem("ade.ui.language.v1", language),
      scene.language,
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [
        {
          ...fixture,
          label,
          key: {
            state: "stored",
            added_at: fixture.created_at,
            checked_at: fixture.updated_at,
          },
        },
      ],
    });
    await page.goto("/?section=settings&settings=accounts");
    const client = page.locator('[data-client="codex"]');
    const field = page
      .getByLabel(scene.key, { exact: true })
      .and(page.locator('input[type="password"]'));
    const form = page.locator("form").filter({ has: field });
    const notice = form.getByText(scene.notice, { exact: true });
    const verify = async (action: "add" | "replace") => {
      await expect(field).toBeVisible();
      await expect(notice).toBeVisible();
      const noticeBox = await notice.boundingBox();
      const fieldBox = await field.boundingBox();
      expect(
        noticeBox && fieldBox && noticeBox.y + noticeBox.height < fieldBox.y,
      ).toBe(true);
      if (testInfo.project.name === "webkit") {
        await shot(page, {
          path: testInfo.outputPath(
            `key-launch-notice-${action}.${scene.language}.${scene.width}.png`,
          ),
          animations: "disabled",
        });
      }
      await form
        .getByRole("button", { name: scene.cancel, exact: true })
        .click();
      await expect(field).toHaveCount(0);
    };

    const add = client.getByRole("button", { name: scene.add, exact: true });
    if (!(await add.isVisible())) {
      await client
        .getByRole("button", { name: scene.addMenu, exact: true })
        .click();
    }
    await add.click();
    await verify("add");

    await client
      .getByRole("button", { name: scene.details, exact: true })
      .click();
    await client
      .getByRole("button", { name: scene.replace, exact: true })
      .click();
    await verify("replace");
  });

  test(`both key forms open in view and inside their card at 390 in ${scene.language}`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.addInitScript(
      (language) => localStorage.setItem("ade.ui.language.v1", language),
      scene.language,
    );
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [
        {
          ...fixture,
          label,
          key: {
            state: "stored",
            added_at: fixture.created_at,
            checked_at: fixture.updated_at,
          },
        },
      ],
    });
    await page.goto("/?section=settings&settings=accounts");
    await page.evaluate(() => document.fonts.ready.then(() => undefined));
    const client = page.locator('[data-client="codex"]');
    const field = page
      .getByLabel(scene.key, { exact: true })
      .and(page.locator('input[type="password"]'));
    const form = page.locator("form").filter({ has: field });
    const cancel = form.getByRole("button", {
      name: scene.cancel,
      exact: true,
    });
    // Nothing here scrolls after the press: the form has to come by itself.
    const verify = async (action: "add" | "replace") => {
      await expect(cancel).toBeInViewport({ ratio: 1 });
      await shot(page, {
        path: testInfo.outputPath(
          `key-form-opened-${action}.${scene.language}.390.png`,
        ),
        animations: "disabled",
      });
      await expect(
        form.getByText(scene.notice, { exact: true }),
      ).toBeInViewport({ ratio: 1 });
      await expect(field).toBeInViewport({ ratio: 1 });
      await expect(form.locator('button[type="submit"]')).toBeInViewport({
        ratio: 1,
      });
      await expect(field).not.toBeFocused();
      const past = await form.evaluate(
        (element, card) => {
          const innerEnd = (box: Element) => {
            const style = getComputedStyle(box);
            return (
              box.getBoundingClientRect().right -
              Number.parseFloat(style.borderRightWidth) -
              Number.parseFloat(style.paddingRight)
            );
          };
          const input = element.querySelector('input[type="password"]')!;
          return {
            card:
              element.getBoundingClientRect().right -
              innerEnd(element.closest(card)!),
            form: input.getBoundingClientRect().right - innerEnd(element),
          };
        },
        action === "add" ? ".accounts-client" : ".account",
      );
      // Half a pixel is the rounding of a fractional layout.
      expect(past.card, "the form ends inside its card").toBeLessThan(0.5);
      expect(past.form, "the field ends inside its form").toBeLessThan(0.5);
      await cancel.click();
      await expect(field).toHaveCount(0);
    };

    await client
      .getByRole("button", { name: scene.addMenu, exact: true })
      .click();
    await client.getByRole("button", { name: scene.add, exact: true }).click();
    await verify("add");

    await client
      .getByRole("button", { name: scene.details, exact: true })
      .click();
    await client
      .getByRole("button", { name: scene.replace, exact: true })
      .click();
    await verify("replace");
  });
}

test("replacement warns only while a previous key generation is running", async ({
  page,
}, testInfo) => {
  const frame = testInfo.project.name === "webkit";
  const language = frame ? "ru" : "en";
  await page.clock.install();
  await page.addInitScript(
    (locale) => localStorage.setItem("ade.ui.language.v1", locale),
    language,
  );
  const running = {
    ...terminals.find(({ id }) => id === workerTerminal)!,
    accounts: [
      { client: "codex", account_id: keyAccount, resolved_by: "role" } as const,
    ],
  };
  const key = {
    state: "stored" as const,
    added_at: fixture.created_at,
    checked_at: fixture.updated_at,
  };
  const account = { ...fixture, label, key };
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [account],
    terminals: [running],
  });
  await page.goto("/?section=settings&settings=accounts");
  await page
    .getByRole("button", {
      name: frame ? `Подробнее: ${label}` : `Details: ${label}`,
    })
    .click();
  const controls = page.getByRole("region", {
    name: frame ? "Ключ" : "Key",
    exact: true,
  });
  const message = controls.getByText(
    frame
      ? "Агенты, которые уже работают, перейдут на новый ключ в течение минуты. До этого платит прежний."
      : "Agents already running switch to the new key within a minute. Until then the previous key pays.",
    { exact: true },
  );
  await expect(controls).toBeVisible();
  await expect(message).toHaveCount(0);

  const until = () =>
    page.evaluate(() => new Date(Date.now() + 70_000).toISOString());
  const previous_key_use = {
    until: await until(),
    terminals: [{ terminal_id: running.id, generation: running.generation }],
  };
  const replaced = { ...account, key: { ...key, previous_key_use } };
  await updateAccount(page, {
    ...replaced,
    key: { ...replaced.key, cleanup_pending: true, cleanup_op_id: cleanupOp },
  });
  const cleanup = controls.getByRole("link", {
    name: frame
      ? "Отозвать прежний ключ у OpenAI"
      : "Revoke the previous key at OpenAI",
  });
  await expect(cleanup).toBeVisible();
  await expect(message).toBeVisible();
  await updateAccount(page, replaced);
  await expect(cleanup).toHaveCount(0);
  await expect(message).toBeVisible();
  await expect(message).toHaveAttribute("role", "status");
  for (const width of frame ? [390, 1024, 1200, 1440] : [390]) {
    await page.setViewportSize({ width, height: 844 });
    await message.scrollIntoViewIfNeeded();
    await shot(page, {
      path: testInfo.outputPath(`key-replacement.${language}.${width}.png`),
    });
  }
  await publishTerminal(page, { ...running, state: "exited" });
  await expect(message).toHaveCount(0);
  await publishTerminal(page, {
    ...running,
    generation: running.generation + 1,
  });
  await expect(message).toHaveCount(0);
  await updateAccount(page, {
    ...replaced,
    key: {
      ...key,
      previous_key_use: {
        until: await until(),
        terminals: [
          { terminal_id: running.id, generation: running.generation + 1 },
        ],
      },
    },
  });
  await expect(message).toBeVisible();
  await page.clock.fastForward(65_000);
  await expect(message).toBeVisible();
  await page.clock.fastForward(5_001);
  await expect(message).toHaveCount(0);
});

async function openAccounts(
  page: Page,
  operation: KeyOperation,
  refusal: Refusal = {
    code: "key_unusable",
    details: { reason: "store_locked" },
  },
) {
  await refuseKeyOperation(page, operation, refusal);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts:
      operation === "account.key_add"
        ? []
        : [
            {
              ...fixture,
              label,
              key: {
                state: "stored",
                added_at: fixture.updated_at,
                checked_at: fixture.updated_at,
              },
            },
          ],
    clients: [
      {
        client: "codex",
        installed: true,
        program: "/usr/bin/codex",
        version: "0.180.0",
        home_variable: null,
        default_home: "~/.codex",
        multi_account: true,
        checked_at: fixture.updated_at,
      },
    ],
  });
  await page.goto("/?section=settings&settings=accounts");
  return page.locator('[data-client="codex"]');
}

test("pending replacement survives closing and reloading and stands beside a successful check", async ({
  page,
}, testInfo) => {
  const frame = testInfo.project.name === "webkit";
  const language = frame ? "ru" : "en";
  if (frame) await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(
    (locale) => localStorage.setItem("ade.ui.language.v1", locale),
    language,
  );
  const savedKey = {
    state: "stored",
    added_at: fixture.updated_at,
    checked_at: fixture.updated_at,
  } as const;
  const pendingKey = {
    ...savedKey,
    cleanup_pending: true,
    cleanup_op_id: cleanupOp,
  } as const;
  const account = { ...fixture, label, key: pendingKey };
  const checkedAt = new Date(
    Date.parse(savedKey.checked_at) + 7 * 60 * 1000,
  ).toISOString();
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [account],
    keyCheck: {
      key: { ...pendingKey, checked_at: checkedAt },
      payer: "key",
      models: [],
    },
  });
  await page.goto("/?section=settings&settings=accounts");
  const details = page.getByRole("button", {
    name: language === "ru" ? `Подробнее: ${label}` : `Details: ${label}`,
  });
  const previous = page.getByText(
    language === "ru"
      ? "Прежний ключ удалить не удалось, он ещё хранится на этом компьютере. adehq попробует снова."
      : "The previous key could not be deleted and is still stored on this computer. adehq will try again.",
    { exact: true },
  );
  await details.click();
  await expect(previous).toBeVisible();
  await details.click();
  await expect(previous).toHaveCount(0);
  await page.reload();
  await details.click();
  await expect(previous).toBeVisible();
  const controls = page.getByRole("region", {
    name: language === "ru" ? "Ключ" : "Key",
    exact: true,
  });
  const checked = controls.getByRole("status").filter({
    hasText: language === "ru" ? /^Ключ проверен, / : /^Key checked, /,
  });
  const checkTime = await page.evaluate(
    ({ locale, at }) =>
      new Intl.DateTimeFormat(locale, {
        hour: "2-digit",
        minute: "2-digit",
        hourCycle: "h23",
      }).format(new Date(at)),
    { locale: language === "ru" ? "ru-RU" : "en-US", at: checkedAt },
  );
  await expect(checked).toBeVisible();
  await expect(checked).not.toContainText(checkTime);
  await controls
    .getByRole("button", {
      name: language === "ru" ? "Проверить" : "Check",
      exact: true,
    })
    .click();
  await expect(checked).toContainText(checkTime);
  await expect(
    controls.getByText(language === "ru" ? "Ключ работает" : "The key works", {
      exact: true,
    }),
  ).toHaveCount(0);
  await expect(previous).toBeVisible();
  await expect(
    controls.getByRole("link", {
      name:
        language === "ru"
          ? "Отозвать прежний ключ у OpenAI"
          : "Revoke the previous key at OpenAI",
    }),
  ).toHaveAttribute("href", "https://platform.openai.com/api-keys");
  if (frame) {
    await previous.scrollIntoViewIfNeeded();
    await shot(page, { path: testInfo.outputPath("cleanup-ru-390.png") });
  }
  await updateAccount(page, { ...account, key: savedKey });
  await expect(previous).toHaveCount(0);
  await expect(
    controls.getByRole("button", {
      name: language === "ru" ? "Повторить" : "Try again",
    }),
  ).toHaveCount(0);
});

test("an interrupted add with an unknown vendor can be removed by its operation ID", async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "en"),
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [],
    pendingKeyAdds: [{ op_id: cleanupOp }],
  });
  await page.goto("/?section=settings&settings=accounts");
  const copy = page.getByText(
    "A key that was not added could not be deleted and is still stored on this computer. adehq will try again.",
    { exact: true },
  );
  await expect(copy).toBeVisible();
  await expect(
    page.getByRole("link", { name: /^Revoke the (?:previous )?key at / }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "Try again", exact: true }).click();
  await expect(copy).toHaveCount(0);
  expect(
    (await controlRequests(page)).filter(
      ({ op }) => op === "account.key_cleanup",
    ),
  ).toEqual([{ op: "account.key_cleanup", args: { op_id: cleanupOp } }]);
});

test("closing a rejected key form clears the submitted value", async ({
  page,
}) => {
  const client = await openAccounts(page, "account.key_add");
  const open = async () => {
    const add = client.getByRole("button", {
      name: "Add API key",
      exact: true,
    });
    if (!(await add.isVisible())) {
      await client.getByRole("button", { name: "Add a Codex account" }).click();
    }
    await add.click();
  };
  await open();
  const field = client.getByLabel("Key", { exact: true });
  await expect(field).toBeVisible();
  const input = await field.elementHandle();
  await input.evaluate((element) => {
    const field = element as HTMLInputElement;
    field.value = crypto.randomUUID();
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await client.getByRole("button", { name: "Check", exact: true }).click();
  await expect(client.getByRole("alert")).toContainText(
    "The key was not saved: the key store is locked.",
  );
  await expect(
    client.getByRole("button", { name: "Retry", exact: true }),
  ).toBeVisible();
  await client.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(field).toHaveCount(0);
  expect(
    await input.evaluate(
      (element) => (element as HTMLInputElement).value === "",
    ),
  ).toBe(true);
  await open();
  await expect(field).toHaveValue("");
});

test("putting the page in the background clears an unsubmitted key", async ({
  page,
}) => {
  const client = await openAccounts(page, "account.key_add");
  const add = client.getByRole("button", { name: "Add API key", exact: true });
  if (!(await add.isVisible())) {
    await client.getByRole("button", { name: "Add a Codex account" }).click();
  }
  await add.click();
  const field = client.getByLabel("Key", { exact: true });
  await expect(field).toHaveAttribute("autocomplete", "new-password");
  await field.evaluate((element) => {
    const field = element as HTMLInputElement;
    field.value = crypto.randomUUID();
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const check = client.getByRole("button", { name: "Check", exact: true });
  await expect(check).toBeEnabled();
  await page.evaluate(() => window.dispatchEvent(new Event("pagehide")));
  await expect(field).toHaveValue("");
  await expect(check).toBeDisabled();
});

test("a held Enter cannot submit the key after the first press", async ({
  page,
}) => {
  const client = await openAccounts(page, "account.key_add");
  const add = client.getByRole("button", { name: "Add API key", exact: true });
  if (!(await add.isVisible())) {
    await client.getByRole("button", { name: "Add a Codex account" }).click();
  }
  await add.click();
  const field = client.getByLabel("Key", { exact: true });
  await field.evaluate((element) => {
    const field = element as HTMLInputElement;
    field.value = crypto.randomUUID();
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await field.press("Enter");
  await expect(client.getByRole("alert")).toContainText(
    "The key was not saved",
  );
  const accepted = await field.evaluate((element) =>
    element.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Enter",
        repeat: true,
        bubbles: true,
        cancelable: true,
      }),
    ),
  );
  expect(accepted).toBe(false);
});

test("a rejected key deletion keeps the account and shows retry", async ({
  page,
}) => {
  const client = await openAccounts(page, "account.key_remove");
  const details = client.getByRole("button", { name: `Details: ${label}` });
  await details.click();
  const key = client.getByRole("region", { name: "Key", exact: true });
  await key.getByRole("button", { name: "Delete key", exact: true }).click();
  const confirmation = key.getByRole("form", { name: "Delete key" });
  await confirmation.getByRole("button", { name: "Delete key" }).click();
  await expect(key.getByRole("alert")).toContainText(
    "The key was not deleted: the key store is locked.",
  );
  await expect(
    confirmation.getByRole("button", { name: "Retry" }),
  ).toBeVisible();
  await expect(details).toBeVisible();
  await confirmation.getByRole("button", { name: "Cancel" }).click();
  await expect(key.getByRole("button", { name: "Delete key" })).toBeVisible();
});

test("the delete refusal names who is using the key", async ({ page }) => {
  const client = await openAccounts(page, "account.key_remove", {
    code: "account_unusable",
    details: {
      reason: "key_in_use",
      holder: { kind: "role", name: "Planner", project: "Studio" },
      other_holders: 1,
    },
  });
  await client.getByRole("button", { name: `Details: ${label}` }).click();
  const key = client.getByRole("region", { name: "Key", exact: true });
  await key.getByRole("button", { name: "Delete key", exact: true }).click();
  await key
    .getByRole("form", { name: "Delete key" })
    .getByRole("button", { name: "Delete key" })
    .click();
  await expect(key.getByRole("alert")).toContainText(
    "Planner, Studio is working on this key, along with 1 more. Stop the agents or close the terminals and try again.",
  );
});

test("removing a key account explains what is deleted and opens on Cancel", async ({
  page,
}) => {
  const client = await openAccounts(page, "account.key_remove");
  const removeName = `Remove from adehq: ${label}`;
  const remove = client.getByRole("button", { name: removeName });
  if (!(await remove.isVisible())) {
    await client.getByRole("button", { name: `Actions: ${label}` }).click();
  }
  await remove.click();
  const confirmation = client.getByRole("group", { name: removeName });
  await expect(confirmation).toContainText(
    "Remove the account and its key from adehq? The history stays, but adehq cannot bring the key back. With the vendor the key goes on working until you delete it in the OpenAI console.",
  );
  await expect(confirmation.getByRole("link")).toHaveAttribute(
    "href",
    "https://platform.openai.com/api-keys",
  );
  await expect(
    confirmation.getByRole("button", { name: "Cancel" }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(confirmation).toHaveCount(0);
  await expect(
    client.getByRole("button", { name: `Details: ${label}` }),
  ).toBeVisible();
});

test("a silent vendor is described at the saved key's check", async ({
  page,
}) => {
  const client = await openAccounts(page, "account.key_check", {
    code: "key_unusable",
    details: { reason: "vendor_silent" },
  });
  await client.getByRole("button", { name: `Details: ${label}` }).click();
  const key = client.getByRole("region", { name: "Key", exact: true });
  await key.getByRole("button", { name: "Check", exact: true }).click();
  await expect(key.getByRole("alert")).toHaveText(
    "OpenAI did not respond. Check the key again.",
  );
});

for (const [platform, remedy] of [
  ["Linux x86_64", " (for example, KWallet or GNOME Keyring)"],
  ["MacIntel", ""],
  ["Win32", ""],
]) {
  test(`removing a key account with an unavailable store explains what to do on ${platform}`, async ({
    page,
  }) => {
    await page.addInitScript((value) => {
      Object.defineProperty(navigator, "platform", { value });
    }, platform);
    const client = await openAccounts(page, "account.remove", {
      code: "key_unusable",
      details: { reason: "store_unavailable" },
    });
    await client.getByRole("button", { name: `Actions: ${label}` }).click();
    await client
      .getByRole("button", { name: `Remove from adehq: ${label}` })
      .click();
    await client.getByRole("button", { name: "Remove account" }).click();
    await expect(client.getByRole("alert")).toHaveText(
      `The key was not deleted: the key store is unavailable. Check that it is running on your system${remedy}.`,
    );
    await expect(
      client.getByRole("button", { name: `Details: ${label}` }),
    ).toBeVisible();
  });
}
