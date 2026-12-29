import { expect, test } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  controlRequests,
  publishTerminal,
  roles,
  terminals,
} from "./support/control-core";

async function openQuestion(
  page: Parameters<typeof addControlCore>[0],
  {
    onB = false,
    nextOfferId,
    language = "en",
  }: { onB?: boolean; nextOfferId?: string; language?: "ru" | "en" } = {},
) {
  const offeredName = "Work subscription";
  const account = {
    ...accounts[0]!,
    label: offeredName,
    overage: "unknown",
  } as const;
  const source = terminals[0]!;
  const tab = {
    ...source,
    state: "lost" as const,
    title: "Worker",
    title_user: "Worker",
    agent: {
      ...source.agent!,
      session: {
        ...source.agent!.session,
        verification: "verified" as const,
        resumable: true,
      },
    },
  };
  const chosen = {
    ...accounts[1]!,
    label: "Chosen subscription",
    overage: "none",
  } as const;
  const role = roles[1]!;
  const preview = {
    active: null,
    next: null,
    outcome: null,
    retry_at: null,
    reason: null,
    limits: [],
    auto_move: false,
    skipped: [],
    choice: null,
  };
  const offerId = "01a254bc-f780-7777-8000-5eed00000000";
  const text = (language === "ru" ? ru : en).core.launchAccount.fullLimit;
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: onB ? [account, chosen] : [account],
    roles: [role],
    terminals: [tab],
    ...(onB && { planPreviews: { [role.id]: preview } }),
    launches: ["started"],
    unknownLimit: {
      account: account.id,
      name: offeredName,
      offerId,
      mayChargeExtra: true,
      ...(nextOfferId && { nextOfferId }),
    },
  });
  await page.goto("/?section=agents");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  await page
    .locator(".global-roster-relaunch")
    .getByRole("button", { name: text.resume })
    .click();
  const dialog = page.getByRole("dialog", { name: text.unknown(offeredName) });
  await expect(dialog).toBeVisible();
  const requests = async () =>
    (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");
  await expect.poll(requests).toHaveLength(1);
  return { dialog, requests, account, offerId, tab, chosen, preview };
}

test(
  "an unknown limit asks once about resuming and extra charges",
  { tag: "@webkit" },
  async ({ page }) => {
    const { dialog, requests, account, offerId } = await openQuestion(page);
    const cancel = dialog.getByRole("button", { name: "Cancel", exact: true });
    const resume = dialog.getByRole("button", { name: "Resume", exact: true });
    await expect(cancel).toBeFocused();
    await expect(
      dialog.getByText(en.core.launchAccount.overageStart, { exact: true }),
    ).toBeVisible();
    await expect(
      dialog.getByText("Resume anyway?", { exact: true }),
    ).toBeVisible();
    await resume.focus();
    const acceptedRepeat = await resume.evaluate((button) =>
      button.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Enter",
          repeat: true,
          bubbles: true,
          cancelable: true,
        }),
      ),
    );
    expect(acceptedRepeat).toBe(false);
    expect(await requests()).toHaveLength(1);
    await resume.click();
    await expect.poll(requests).toHaveLength(2);
    expect((await requests())[1]?.args).toMatchObject({
      expect_account_id: account.id,
      confirm_unknown_limit: { offer_id: offerId, confirm_extra_charge: true },
    });
  },
);

test(
  "a resume in a project without a plan of accounts asks in Russian about unknown limits",
  { tag: "@webkit" },
  async ({ page }) => {
    const account = {
      ...accounts[0]!,
      label: "Рабочая подписка",
      overage: "unknown",
    } as const;
    const tab = terminals[0]!;
    const offerId = "01a254bc-f780-7777-8000-5eed00000001";
    await page.addInitScript(() => {
      localStorage.setItem("ade.ui.language.v1", "ru");
    });
    // The core offers no `account_plan`, so the page knows of no plan in the project.
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      accounts: [account],
      roles: [roles[1]!],
      terminals: [
        {
          ...tab,
          state: "lost",
          title: "Worker",
          title_user: "Worker",
          agent: {
            ...tab.agent!,
            session: {
              ...tab.agent!.session,
              verification: "verified",
              resumable: true,
            },
          },
        },
      ],
      launches: ["started"],
      unknownLimit: {
        account: account.id,
        name: account.label,
        offerId,
        mayChargeExtra: true,
      },
    });
    await page.goto("/?section=agents");
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    await page
      .locator(".global-roster-relaunch")
      .getByRole("button", { name: "Продолжить" })
      .click();
    const dialog = page.getByRole("dialog", {
      name: "Лимиты аккаунта «Рабочая подписка» неизвестны.",
    });
    await expect(
      dialog.getByRole("button", { name: "Отмена", exact: true }),
    ).toBeFocused();
    await expect(
      dialog.getByText("Сверх подписки возможна доплата.", { exact: true }),
    ).toBeVisible();
    await expect(
      dialog.getByText("Всё равно продолжить?", { exact: true }),
    ).toBeVisible();
    const requests = async () =>
      (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");
    await expect.poll(requests).toHaveLength(1);
    const pressed = (await requests())[0]?.args;
    expect(pressed).toMatchObject({ session: "resume" });
    expect(pressed).not.toHaveProperty("confirm_unknown_limit");
    await dialog
      .getByRole("button", { name: "Продолжить", exact: true })
      .click();
    await expect.poll(requests).toHaveLength(2);
    expect((await requests())[1]?.args).toMatchObject({
      session: "resume",
      expect_account_id: account.id,
      confirm_unknown_limit: { offer_id: offerId, confirm_extra_charge: true },
    });
    await expect(dialog).toHaveCount(0);
  },
);

test(
  "leaving an unknown-limit question sends no consent",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const { dialog, requests } = await openQuestion(page);
    await page.evaluate(() => {
      const roster = location.href;
      history.replaceState(null, "", "/");
      history.pushState(null, "", roster);
    });
    await page.goBack();
    await expect(page).toHaveURL(new URL("/", page.url()).href);
    await expect(dialog).toHaveCount(0);
    expect(await requests()).toHaveLength(1);
  },
);

async function startWaitingRoleAtLimit(
  page: Parameters<typeof addControlCore>[0],
  kind: "worker" | "pm",
  limit: "unknown" | "full" = "unknown",
) {
  const account = { ...accounts[0]!, overage: "none" as const };
  const offerId = "01a254bc-f780-7777-8000-5eed00000000";
  const readAt = new Date().toISOString();
  const resetAt =
    limit === "full" ? new Date(Date.now() + 60 * 60_000).toISOString() : null;
  const reason = resetAt ? "vendor_limit_reached" : "vendor_limit_unknown";
  const seed = kind === "pm" ? roles[0]! : roles[1]!;
  const role = {
    ...seed,
    key: kind,
    title: kind === "pm" ? "PM" : "Worker",
    state: "never_started" as const,
    terminal_id: null,
    control: {
      ...seed.control!,
      set: kind,
      started_by: { kind: "owner" as const },
      launch: null,
    },
  };
  await page.setViewportSize({ width: 1200, height: 800 });
  await page.addInitScript(() => {
    localStorage.setItem("ade.ui.language.v1", "en");
  });
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [account],
    roles: kind === "pm" ? [role, roles[1]!] : [roles[0]!, role],
    terminals: kind === "pm" ? [terminals[0]!] : [],
    launches: ["started"],
    ...(resetAt
      ? { fullLimit: { account: account.id, readAt, resetsAt: resetAt } }
      : {
          unknownLimit: {
            account: account.id,
            name: account.label,
            offerId,
            mayChargeExtra: false,
          },
        }),
    planPreviews: {
      [role.id]: {
        active: null,
        next: null,
        outcome: null,
        retry_at: resetAt,
        reason,
        limits: [],
        auto_move: false,
        skipped: [{ account_id: account.id, reason }],
        choice: null,
      },
    },
  });
  await page.goto(`/?project=${role.project_id}&tab=agents`);
  const place =
    kind === "pm"
      ? page.locator(".saved-role-start")
      : page.locator('.agent-row-waiting[data-role-key="worker"]');
  const press = place.getByRole("button", {
    name: en.team.roster.live.start(role.title),
    exact: true,
  });
  if (resetAt)
    await expect(
      place.getByText(en.team.roster.live.full(role.title, resetAt), {
        exact: true,
      }),
    ).toBeVisible();
  await expect(press).toBeEnabled();
  await press.click();

  const text = en.core.launchAccount.fullLimit;
  const dialog = page.getByRole("dialog", {
    name: resetAt ? text.full(account.label) : text.unknown(account.label),
  });
  await expect(dialog.getByText(text.startQuestion)).toBeVisible();
  await expect(dialog.getByRole("button", { name: text.cancel })).toBeFocused();
  const starts = async () =>
    (await controlRequests(page)).filter(({ op }) => op === "agent.start");
  await expect.poll(starts).toHaveLength(1);
  const first = (await starts())[0]?.args;
  expect(first).toMatchObject({ role: { key: kind } });
  expect(first).not.toHaveProperty("account_id");
  expect(first).not.toHaveProperty("confirm_unknown_limit");
  expect(first).not.toHaveProperty("confirm_full_limit");

  await dialog.getByRole("button", { name: text.start, exact: true }).click();
  await expect.poll(starts).toHaveLength(2);
  expect((await starts())[1]?.args).toMatchObject({
    expect_account_id: account.id,
    ...(resetAt
      ? { confirm_full_limit: { read_at: readAt } }
      : { confirm_unknown_limit: { offer_id: offerId } }),
  });
}

// why-engines: Each engine must open the native dialog and put focus on Cancel.
test("a waiting worker can ask about unknown limits from the project list", async ({
  page,
}) => {
  await startWaitingRoleAtLimit(page, "worker");
});

// why-engines: Each engine must open the native dialog and put focus on Cancel.
test("a saved waiting PM can ask about unknown limits without picking an account", async ({
  page,
}) => {
  await startWaitingRoleAtLimit(page, "pm");
  await test.step("the saved role keeps the reset line beside Start", async () => {
    const next = await page.context().newPage();
    try {
      await startWaitingRoleAtLimit(next, "pm", "full");
    } finally {
      await next.close();
    }
  });
});

test(
  "a stale yes starts nobody when the current session already belongs to B",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    const { account, chosen, dialog, offerId, preview, requests, tab } =
      await openQuestion(page, { onB: true });
    await publishTerminal(
      page,
      {
        ...tab,
        generation: tab.generation + 1,
        accounts: [
          { client: chosen.client, account_id: chosen.id, resolved_by: "role" },
        ],
      },
      {
        ...preview,
        choice: {
          account_id: chosen.id,
          client: chosen.client,
          applies: true,
          reason: null,
          retry_at: null,
        },
      },
    );
    await dialog.getByRole("button", { name: "Resume", exact: true }).click();

    await expect(
      page.getByText(
        en.core.launchAccount.changed(account.label, chosen.label),
        {
          exact: true,
        },
      ),
    ).toBeVisible();
    expect(await requests()).toHaveLength(2);
    expect((await requests())[1]?.args).toMatchObject({
      expect_generation: tab.generation,
      expect_account_id: account.id,
      confirm_unknown_limit: { offer_id: offerId, confirm_extra_charge: true },
    });

    const row = page.locator(".global-roster-relaunch");
    await row.getByRole("button", { name: "Resume", exact: true }).click();
    await expect.poll(requests).toHaveLength(3);
    const resumed = (await requests())[2]?.args;
    expect(resumed).toMatchObject({
      session: "resume",
      expect_generation: tab.generation + 1,
      expect_account_id: chosen.id,
    });
    expect(resumed).not.toHaveProperty("confirm_unknown_limit");
    expect(resumed).not.toHaveProperty("account_id");
    expect(resumed).not.toHaveProperty("by_plan");
    await expect(row).toHaveCount(0);
  },
);

test(
  "ADE-1127 changed limit terms wait for another press",
  { tag: "@webkit" },
  async ({ browser, baseURL }, info) => {
    const capture = process.env.ADE_1127_FRAMES === "1";
    const widths = capture ? [390, 1440] : [390];
    const languages = capture ? (["en", "ru"] as const) : (["en"] as const);
    for (const width of widths) {
      for (const language of languages) {
        await test.step(`${language} at ${width}px`, async () => {
          const page = await browser.newPage({
            baseURL,
            colorScheme: "dark",
            locale: language === "ru" ? "ru-RU" : "en-US",
            viewport: { width, height: width === 390 ? 844 : 900 },
          });
          try {
            const text = (language === "ru" ? ru : en).core.launchAccount
              .fullLimit;
            const nextOfferId = "01a254bc-f780-7777-8000-5eed00000003";
            const { dialog, requests } = await openQuestion(page, {
              nextOfferId,
              language,
            });
            const resume = dialog.getByRole("button", {
              name: text.resume,
              exact: true,
            });
            await expect(
              dialog.getByRole("button", { name: text.cancel }),
            ).toBeFocused();
            await resume.click();
            const line = page
              .locator(".core-error.press-answer:visible > p")
              .first();
            await expect(line).toBeVisible();
            if (capture)
              await shot(page, {
                path: info.outputPath(
                  `ade-1127-changed-offer-${language}-${width}.png`,
                ),
                animations: "disabled",
              });
            const expected =
              language === "ru"
                ? "Ничего не запущено: за это время изменился аккаунт или его лимит. Нажмите ещё раз."
                : "Nothing was started: the account or its limit changed in the meantime. Press again.";
            expect.soft(await line.innerText()).toBe(expected);
            await expect(dialog).toHaveCount(0);
            expect(await requests()).toHaveLength(2);
            await page
              .locator(".global-roster-relaunch")
              .getByRole("button", { name: text.resume, exact: true })
              .click();
            await expect(
              dialog.getByRole("button", { name: text.cancel }),
            ).toBeFocused();
            expect(await requests()).toHaveLength(3);
            expect((await requests())[2]?.args).not.toHaveProperty(
              "confirm_unknown_limit",
            );
            await resume.click();
            await expect.poll(requests).toHaveLength(4);
            expect((await requests())[3]?.args).toMatchObject({
              confirm_unknown_limit: {
                offer_id: nextOfferId,
                confirm_extra_charge: true,
              },
            });
          } finally {
            await page.close();
          }
        });
      }
    }
  },
);
