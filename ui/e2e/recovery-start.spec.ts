import { expect, test, type Locator, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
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
  releaseAnswers,
} from "./support/late-answer";

const unreadable = "handover_transcript_unavailable";
const longTitle = "Разработчик платёжного шлюза и сопровождения переводов";
const newStart = "Запустить с новой сессией";
const account = {
  ...accounts.find(({ id }) => id === mainAccount)!,
  overage: "none" as const,
};

async function openStoppedRole(
  page: Page,
  resumable: boolean,
  reason: typeof unreadable | "sign_in",
  options: {
    roster?: boolean;
    managed?: boolean;
    width?: number;
    language?: "ru" | "en";
  } = {},
) {
  await page.setViewportSize({ width: options.width ?? 1200, height: 900 });
  await page.addInitScript(
    (language) => localStorage.setItem("ade.ui.language.v1", language),
    options.language ?? "ru",
  );
  const source = {
    ...terminals[0]!,
    ...(options.roster && { title: longTitle, title_user: longTitle }),
  };
  const stateSince = ago(2);
  const agent = {
    ...source.agent!,
    state: "ended" as const,
    state_since: stateSince,
    notes: options.managed
      ? ["managed_dialogue" as const]
      : source.agent!.notes,
    session: {
      ...source.agent!.session,
      verification: "verified" as const,
      resumable,
    },
  };
  if (!options.roster) await addLateAnswers(page, "account.resolve");
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    accounts: [account],
    launches: options.managed
      ? ["package_unavailable", "started"]
      : ["started"],
    terminals: [
      {
        ...source,
        agent,
        state: "exited",
        exit: {
          reason: "core_stop",
          status: { kind: "unix_code", code: 0 },
          forced: false,
          at: stateSince,
        },
      },
    ],
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            title: source.title,
            state: agent.state,
            session: agent.session,
            control: {
              ...role.control!,
              started_by: { kind: "owner" },
              launch: {
                state: "exited",
                generation: source.generation,
                spawned_at: ago(10),
                at: stateSince,
              },
            },
          }
        : role,
    ),
    dialogueTurn: null,
    recovery: {
      [workerRole]: {
        on_reboot: true,
        on_reset: false,
        on_crash: false,
        pm_role_id: null,
        authority: "ade",
        revision: 1,
        duty_role_id: null,
        state: "idle",
        cause: null,
        attempts: 0,
        waiting: null,
        next_check_at: null,
        deadline_at: null,
        last: { outcome: "failed", cause: "reboot", reason, at: ago(1) },
      },
    },
  });
  await page.goto(
    options.roster
      ? `/?project=${teamId}&tab=agents`
      : `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  if (options.roster) return;
  await answerIsLate(page);
  await answerWith(page, "account.resolve", {
    binding: source.accounts![0],
    account,
  });
  await releaseAnswers(page);
}

const relaunches = async (page: Page) =>
  (await controlRequests(page))
    .filter(({ op }) => op === "agent.relaunch")
    .map(({ args }) => args);

async function expectLaunch(page: Page, session: "resume" | "new") {
  await expect
    .poll(() => relaunches(page))
    .toMatchObject([
      {
        role_id: workerRole,
        expect_generation: 1,
        expect_account_id: mainAccount,
        session,
      },
    ]);
}

for (const [title, resumable, reason, session] of [
  [
    "starts fresh even with a verified resumable binding",
    true,
    unreadable,
    "new",
  ],
  ["still starts fresh without a resumable binding", false, unreadable, "new"],
  ["still resumes after a sign-in refusal", true, "sign_in", "resume"],
] as const) {
  test(`ADE-1090 ${title} @nightly-webkit`, async ({ page }) => {
    await openStoppedRole(page, resumable, reason);
    const header = page.locator(".project-terminals .role-tab-header");
    if (reason === unreadable)
      await expect(header).toContainText(
        "Не восстановлен: прежний разговор не удалось прочитать.",
      );
    const line = header.locator("[data-launch-account]");
    await expect(line).toContainText(account.label);
    const accountText = await line.innerText();
    const start = page.locator(".stopped-role").getByRole("button", {
      name: /^(Запустить|Запустить с новой сессией)$/,
    });
    const label = await start.innerText();
    await start.click();

    // The wire mode is the primary assertion. The old label still lets the
    // red case press the same button and show which mode it sent.
    await expectLaunch(page, session);
    expect(label.trim()).toBe(reason === unreadable ? newStart : "Запустить");
    expect(accountText).toContain(
      `${session === "new" ? "Начнётся" : "Продолжится"} на «${account.label}»`,
    );
  });
}

test("ADE-1090 leaves explicit Resume in the menu @nightly-webkit", async ({
  page,
}) => {
  await openStoppedRole(page, true, unreadable);
  const header = page.locator(".project-terminals .role-tab-header");
  await header.getByRole("button", { name: "Ещё действия" }).click();
  const menu = header.getByRole("group", { name: "Ещё действия" });
  await expect(menu).toContainText(account.label);
  await menu.getByRole("button", { name: "Продолжить", exact: true }).click();
  await expectLaunch(page, "resume");
});

test("ADE-1090 the project roster names the new session and fits at 390 @webkit", async ({
  page,
}) => {
  await openStoppedRole(page, true, unreadable, { roster: true, width: 390 });
  const row = page.locator(".roster-item").filter({
    has: page.locator(`[data-opener="roster:${workerTerminal}"]`),
  });
  const start = row.locator(".roster-start .role-tab-action > button.primary");
  await expect(row.getByText(longTitle, { exact: true })).toBeVisible();
  const label = await start.innerText();
  const name = await start.getAttribute("aria-label");
  const bounds = (await start.boundingBox())!;
  const rowBounds = (await row.boundingBox())!;
  const wordsFit = await start
    .locator(".role-action-label")
    .evaluate((element) => element.scrollWidth <= element.clientWidth);

  await start.click();
  await expect
    .poll(() => relaunches(page))
    .toMatchObject([
      { role_id: workerRole, expect_generation: 1, session: "new" },
    ]);
  expect(label.trim()).toBe(newStart);
  expect(name).toBe(`Запустить «${longTitle}» с новой сессией`);
  expect(wordsFit).toBe(true);
  expect(bounds.x).toBeGreaterThanOrEqual(rowBounds.x);
  expect(bounds.x + bounds.width).toBeLessThanOrEqual(
    Math.min(390, rowBounds.x + rowBounds.width),
  );
});

for (const session of ["new", "resume"] as const) {
  test(`ADE-1090 managed terminal fallback keeps the ${session} request @nightly-webkit`, async ({
    page,
  }) => {
    await openStoppedRole(page, true, unreadable, { managed: true });
    const header = page.locator(".project-terminals .role-tab-header");
    const primary = header.getByRole("button", {
      name: /^(Запустить|Запустить с новой сессией)$/,
    });
    if (session === "resume") {
      await header.getByRole("button", { name: "Ещё действия" }).click();
      await header
        .getByRole("group", { name: "Ещё действия" })
        .getByRole("button", { name: "Продолжить", exact: true })
        .click();
    } else {
      await primary.click();
    }
    await expect(header.locator(".managed-notice")).toBeVisible();
    const label = await primary.innerText();
    await primary.click();

    await expect
      .poll(() => relaunches(page))
      .toMatchObject([
        { role_id: workerRole, session },
        { role_id: workerRole, session, managed: false },
      ]);
    expect(label.trim()).toBe(session === "new" ? newStart : "Запустить");
  });
}

const startLabelLines = (start: Locator) =>
  start.locator(".role-action-label").evaluate((label) => {
    const range = document.createRange();
    range.selectNodeContents(label);
    return range.getClientRects().length;
  });

const startInsets = (start: Locator) =>
  start.evaluate((button) => {
    const label = button.querySelector(".role-action-label");
    const icon = button.querySelector("svg");
    if (!label || !icon) throw new Error("Start must have a label and icon");
    const range = document.createRange();
    range.selectNodeContents(label);
    const box = button.getBoundingClientRect();
    const style = getComputedStyle(button);
    return {
      paddingStart: Number.parseFloat(style.paddingInlineStart),
      paddingEnd: Number.parseFloat(style.paddingInlineEnd),
      iconInset: icon.getBoundingClientRect().left - box.left,
      labelInset: box.right - range.getBoundingClientRect().right,
    };
  });

const ordinaryStartPadding = 12;
const centerY = ({ y, height }: { y: number; height: number }) =>
  y + height / 2;

for (const [language, label, menuLabel] of [
  ["ru", newStart, "Ещё действия"],
  ["en", "Start with a new session", "More actions"],
] as const) {
  for (const view of ["managed", "dialogue"] as const) {
    test(
      `ADE-1090 keeps the ${view} start and menu clear of the terminals bar at 390 (${language})`,
      {
        annotation: {
          type: "why-engines",
          description:
            "The header grid must leave the menu tappable in Chromium and WebKit.",
        },
      },
      async ({ page }) => {
        await openStoppedRole(page, true, unreadable, {
          managed: view === "managed",
          language,
          width: 390,
        });
        const head = page.locator(".project-terminals > .terminal-head");
        const dialogue = head.locator(".role-tab-dialog");
        if (view === "dialogue") await dialogue.click();
        await expect(page.locator(".role-view-dialogue")).toBeVisible();
        const start = head.locator(".role-tab-lead").getByRole("button", {
          name: label,
          exact: true,
        });
        const menu = head.getByRole("button", { name: menuLabel, exact: true });
        const bar = head.locator(".terminals-bar");
        await expect(start).toBeEnabled();
        await expect(menu).toBeVisible();
        await expect(bar).toBeVisible();
        await page.evaluate(() => document.fonts.ready);
        const [startBox, menuBox, barBox] = await Promise.all([
          start.boundingBox(),
          menu.boundingBox(),
          bar.boundingBox(),
        ]);
        if (!startBox || !menuBox || !barBox)
          throw new Error(
            "The header actions and terminals bar must have boxes",
          );

        expect(
          startBox.x,
          "the start is inside the viewport",
        ).toBeGreaterThanOrEqual(0);
        expect(
          startBox.x + startBox.width,
          "the start clears the role menu",
        ).toBeLessThanOrEqual(menuBox.x);
        expect(
          menuBox.x + menuBox.width,
          "the role menu clears the terminals bar",
        ).toBeLessThanOrEqual(barBox.x);
        expect(
          barBox.x + barBox.width,
          "the terminals bar fits at 390 px",
        ).toBeLessThanOrEqual(390);
        const russianDialogue = language === "ru" && view === "dialogue";
        // With the other controls present, Chromium measured a 140 px button.
        const maxLines = russianDialogue ? 3 : 2;
        expect(
          await startLabelLines(start),
          russianDialogue
            ? `the Russian Dialogue label fits on three lines with a measured 140 px button (actual: ${startBox.width} px)`
            : `the start label fits on two lines at ${startBox.width} px`,
        ).toBeLessThanOrEqual(maxLines);
        const insets = await startInsets(start);
        expect(insets.paddingStart).toBe(insets.paddingEnd);
        expect(
          insets.iconInset,
          "the Start icon keeps its left inset",
        ).toBeGreaterThanOrEqual(ordinaryStartPadding);
        expect(
          insets.labelInset,
          "the Start label keeps its right inset",
        ).toBeGreaterThanOrEqual(ordinaryStartPadding);
        expect(
          centerY(menuBox),
          "the role menu is centred on Start",
        ).toBeCloseTo(centerY(startBox), 0);
        expect(
          centerY(barBox),
          "the terminals bar is centred on Start",
        ).toBeCloseTo(centerY(startBox), 0);
        const controls = [
          ["New terminal", bar.locator(".terminal-new")],
          ["Client menu", bar.locator(".more-menu > button")],
          ...(view === "dialogue" ? [["Dialogue", dialogue] as const] : []),
        ] as const;
        for (const [name, control] of controls) {
          const box = await control.boundingBox();
          if (!box) throw new Error(`${name} must have a box`);
          expect(centerY(box), `${name} is centred on Start`).toBeCloseTo(
            centerY(startBox),
            0,
          );
        }
        await menu.click();
        await expect(menu).toHaveAttribute("aria-expanded", "true");
        await expect(
          head.getByRole("group", { name: menuLabel }),
        ).toBeVisible();
      },
    );
  }
}

test(
  "ADE-1090 keeps the long managed start on one line at 1200",
  {
    annotation: {
      type: "why-engines",
      description: "Preserve the desktop header layout in Chromium and WebKit.",
    },
  },
  async ({ page }) => {
    await openStoppedRole(page, true, unreadable, {
      managed: true,
      width: 1200,
    });
    const head = page.locator(".project-terminals > .terminal-head");
    const actions = head.locator(".role-tab-actions");
    const refusal = head.getByText(
      "Не восстановлен: прежний разговор не удалось прочитать.",
    );
    const layoutWith = async (label: string) => {
      const start = actions.getByRole("button", { name: label, exact: true });
      await expect(start).toBeEnabled();
      await expect(refusal).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      expect(await startLabelLines(start), label).toBe(1);
      const rowHeight = await actions.evaluate(
        (element) => element.getBoundingClientRect().height,
      );
      return { rowHeight, insets: await startInsets(start) };
    };

    const fresh = await layoutWith(newStart);
    await actions.getByRole("button", { name: "Ещё действия" }).click();
    await head
      .getByRole("group", { name: "Ещё действия" })
      .getByRole("button", { name: "Продолжить", exact: true })
      .click();
    await expectLaunch(page, "resume");
    await expect(head.locator(".managed-notice")).toBeVisible();
    const ordinary = await layoutWith("Запустить");
    expect(fresh.rowHeight).toBe(ordinary.rowHeight);
    expect(fresh.insets.paddingStart).toBe(fresh.insets.paddingEnd);
    expect(fresh.insets.iconInset).toBeGreaterThanOrEqual(
      ordinary.insets.paddingStart,
    );
    expect(fresh.insets.labelInset).toBeGreaterThanOrEqual(
      ordinary.insets.paddingEnd,
    );
  },
);

test(
  "ADE-1090 keeps the ordinary managed Start at its present size at 390",
  {
    annotation: {
      type: "why-engines",
      description:
        "Preserve the short action's width and height in both engines.",
    },
  },
  async ({ page }) => {
    await openStoppedRole(page, true, "sign_in", { managed: true, width: 390 });
    const start = page
      .locator(".terminal-head .role-tab-lead")
      .getByRole("button", { name: "Запустить", exact: true });
    await expect(start).toBeEnabled();
    await page.evaluate(() => document.fonts.ready);
    expect(await startLabelLines(start)).toBe(1);
    expect(await start.boundingBox()).toMatchObject({ width: 128, height: 44 });
    expect(await startInsets(start)).toMatchObject({
      paddingStart: ordinaryStartPadding,
      paddingEnd: ordinaryStartPadding,
    });
  },
);

test("ADE-1090 stopped payer at 390 @webkit", async ({ page }, info) => {
  await openStoppedRole(page, true, unreadable, { width: 390 });
  const line = page.locator(
    ".project-terminals .role-tab-header [data-launch-account]",
  );
  await expect(line).toContainText(`Начнётся на «${account.label}»`);
  await expect(
    page
      .locator(".stopped-role")
      .getByRole("button", { name: newStart, exact: true }),
  ).toBeEnabled();
  await page.evaluate(() => document.fonts.ready);
  const buttons = page.locator(".stopped-role .role-tab-start-actions");
  for (const width of [390, 1200]) {
    await page.setViewportSize({ width, height: 900 });
    await expect(
      buttons.locator(".dialogue-mode-buttons button"),
    ).toBeVisible();
    await buttons.evaluate((row) => row.scrollIntoView({ block: "center" }));
    await shot(page, {
      path: info.outputPath(`ade-1090-buttons-ru-${width}.png`),
      animations: "disabled",
    });
  }
});
