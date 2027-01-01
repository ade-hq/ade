import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ago,
  controlRequests,
  heldRelaunches,
  leadRole,
  mainAccount,
  publishTerminal,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const base = terminals.find(({ id }) => id === workerTerminal)!;
const candidate = {
  ...base,
  deaf: true as const,
  unread_mail: true as const,
  unread_mail_count: 1,
  unread_mail_from_owner: false,
  read_waiting_mail: true as const,
  waits: {
    id: "unread:1:1796718330000",
    reason: "unread",
    since: ago(2),
  } as const,
  agent: {
    ...base.agent!,
    state: "waiting_input" as const,
    session: {
      ...base.agent!.session,
      id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
      verification: "verified" as const,
      resumable: true,
    },
  },
  accounts: [
    {
      client: "claude_code" as const,
      account_id: mainAccount,
      resolved_by: "explicit" as const,
    },
  ],
};
const mailboxRoles = roles.map((role) =>
  role.id === workerRole
    ? { ...role, control: { ...role.control!, set: "lead" as const } }
    : role.id === leadRole
      ? { ...role, terminal_id: null }
      : role,
);

async function setup(
  page: Page,
  older = false,
  result:
    "started" | "wait_over" | "no_account" | "draft_possible" = "wait_over",
  full = false,
  mailRelaunchOrder?: "event-first" | "reply-first" | "settled-first",
) {
  await page.setViewportSize({ width: 1200, height: 900 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "en"),
  );
  const tab = older
    ? { ...candidate, read_waiting_mail: undefined }
    : candidate;
  const { waiting } = nothingWaits();
  await addControlCore(page, {
    available: true,
    sessions: [],
    approvals: [],
    consents: [],
    terminals: [tab],
    waiting: { ...waiting, terminals: [tab] },
    launches: [result],
    ...(mailRelaunchOrder ? { mailRelaunchOrder } : {}),
    ...(full
      ? {
          fullLimit: {
            account: mainAccount,
            readAt: ago(1),
            fresh: true as const,
          },
        }
      : {}),
    ...(result === "no_account" || result === "draft_possible"
      ? { holdRelaunch: true as const }
      : {}),
    roles: mailboxRoles,
  });
}

const action = "Have it read them";

test("ADE-1199 the mailbox press explains the removed project account in both languages", async ({
  context,
}, info) => {
  test.setTimeout(45_000);
  const widths = [390, 1024, 1200, 1440];
  for (const [language, button, refusal] of [
    [
      "en",
      action,
      "This agent's account was removed from the project. Restart the agent on another account of the project. Its letters will wait.",
    ],
    [
      "ru",
      "Дать прочитать",
      "Аккаунт этого агента убран из проекта. Перезапустите агента на другом аккаунте проекта. Письма его дождутся.",
    ],
  ] as const) {
    await test.step(language, async () => {
      const page = await context.newPage();
      await page.addInitScript(
        ({ language, account }) => {
          localStorage.setItem("ade.ui.language.v1", language);
          type Packet = { index: number; message: Uint8Array };
          type Bridge = {
            transformCallback(callback: (packet: Packet) => void): number;
          };
          const target = window as unknown as {
            __TAURI_INTERNALS__?: Bridge;
          };
          const decoder = new TextDecoder();
          const encoder = new TextEncoder();
          // Use the control fixture's refusal and supply this case's wire error.
          const install = (bridge: Bridge) => {
            const register = bridge.transformCallback.bind(bridge);
            bridge.transformCallback = (callback) =>
              register((packet) => {
                if (packet.message?.[0] !== 0) return callback(packet);
                const frame = JSON.parse(
                  decoder.decode(packet.message.subarray(1)),
                ) as { t: string; error?: { code: string } };
                if (frame.t !== "res" || frame.error?.code !== "no_account")
                  return callback(packet);
                const body = encoder.encode(
                  JSON.stringify({
                    ...frame,
                    error: {
                      ...frame.error,
                      code: "account_unusable",
                      details: {
                        account_id: account,
                        reason: "outside_plan",
                      },
                    },
                  }),
                );
                const message = new Uint8Array(body.length + 1);
                message.set(body, 1);
                callback({ ...packet, message });
              });
          };
          if (target.__TAURI_INTERNALS__) install(target.__TAURI_INTERNALS__);
          else
            Object.defineProperty(target, "__TAURI_INTERNALS__", {
              configurable: true,
              set(bridge: Bridge) {
                install(bridge);
                Object.defineProperty(target, "__TAURI_INTERNALS__", {
                  configurable: true,
                  writable: true,
                  value: bridge,
                });
              },
            });
        },
        { language, account: mainAccount },
      );
      const { waiting } = nothingWaits();
      await addControlCore(page, {
        available: true,
        sessions: [],
        approvals: [],
        consents: [],
        waiting: { ...waiting, terminals: [candidate] },
        launches: ["no_account"],
        roles: mailboxRoles,
      });
      await page.setViewportSize({ width: 1200, height: 900 });
      await page.goto("/?section=overview");
      const row = page.locator(`[data-waiting="${workerTerminal}"]`);
      const read = row.getByRole("button", { name: button, exact: true });
      const status = row.getByRole("status");
      for (const width of widths) {
        await page.setViewportSize({ width, height: 900 });
        await expect(read).toBeVisible();
        await shot(page, {
          path: info.outputPath(
            `removed-account-${language}-${width}-ready.png`,
          ),
        });
      }
      await read.click();
      for (const width of widths) {
        await page.setViewportSize({ width, height: 900 });
        await expect(status).toHaveText(refusal);
        await shot(page, {
          path: info.outputPath(
            `removed-account-${language}-${width}-refused.png`,
          ),
        });
      }
      await expect(page).toHaveURL(/section=overview/);
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.relaunch",
        ),
      ).toHaveLength(1);
      await page.close();
    });
  }
});

test(
  "ADE-1188 the Overview mailbox press stays in place and presents a refusal",
  {
    tag: "@webkit",
  },
  async ({ page }, info) => {
    await setup(page);
    await page.goto("/?section=overview");
    const row = page.locator('[data-waiting="' + workerTerminal + '"]');
    const read = row.getByRole("button", { name: action, exact: true });
    await expect(
      read,
      "the guarded mailbox action is a separate button",
    ).toBeVisible();
    await expect(
      row.getByRole("button", { name: /Open Letters/ }),
    ).toBeVisible();
    await read.focus();
    await read.press("Enter");
    await expect(row.getByRole("status")).toHaveText(
      "The letters were already read, or the agent is busy. The list is up to date now.",
    );
    await expect(read).toBeFocused();
    await expect(page).toHaveURL(/section=overview/);
    const requests = (await controlRequests(page)).filter(
      ({ op }) => op === "agent.relaunch",
    );
    expect(requests.map(({ args }) => args)).toEqual([
      {
        role_id: workerRole,
        expect_generation: candidate.generation,
        session: "resume",
        read_mail: candidate.agent.session.id,
        expect_account_id: mainAccount,
      },
    ]);
    await shot(page, { path: info.outputPath("read-mail-refused.png") });
  },
);

test(
  "ADE-1188 an older core leaves the status and Open Letters available",
  {
    tag: "@webkit",
  },
  async ({ page }) => {
    await setup(page, true);
    await page.goto("/?section=overview");
    const row = page.locator('[data-waiting="' + workerTerminal + '"]');
    await expect(row.getByRole("button", { name: action })).toHaveCount(0);
    await row.getByRole("button", { name: /Open Letters/ }).click();
    await expect(
      page.getByRole("region", { name: "Letters", exact: true }),
    ).toBeVisible();
    await expect(
      page.locator(".role-tab-header .deaf-mark").filter({ visible: true }),
    ).toBeVisible();
    await expect(
      page.getByText(/Write to it in the terminal/),
      "older cores use the factual status",
    ).toHaveCount(0);
    expect(
      (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch"),
    ).toEqual([]);
  },
);

test(
  "ADE-1188 the header mailbox action preserves Letters until the person leaves",
  {
    tag: "@webkit",
  },
  async ({ page }) => {
    await setup(page, false, "started");
    await page.goto(
      "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
    );
    const header = page.locator(".role-tab-header");
    const views = header.locator(".role-views");
    const terminal = views.getByRole("button", {
      name: "Terminal",
      exact: true,
    });
    const letters = views.getByRole("button", { name: "Letters", exact: true });
    await terminal.click();
    await expect(terminal).toHaveAttribute("aria-pressed", "true");
    await letters.click();
    const inbox = page.getByRole("region", { name: "Letters", exact: true });
    await expect(inbox).toBeVisible();
    const read = header
      .getByRole("button", { name: action, exact: true })
      .filter({ visible: true });
    await expect(read, "the header offers the mailbox action").toBeVisible();
    await read.click();
    await expect
      .poll(
        async () =>
          (await controlRequests(page)).filter(
            ({ op }) => op === "agent.relaunch",
          ).length,
      )
      .toBe(1);
    await expect(letters).toHaveAttribute("aria-pressed", "true");
    const taken = {
      ...candidate,
      generation: candidate.generation + 1,
      unread_mail: undefined,
      unread_mail_from_owner: undefined,
      unread_mail_count: undefined,
      waits: undefined,
      read_waiting_mail: undefined,
    };
    await publishTerminal(page, taken);
    await expect(read).toHaveCount(0);
    await expect(inbox).toBeVisible();
    await expect(letters).toHaveAttribute("aria-pressed", "true");
    await expect(
      header
        .getByRole("status")
        .filter({ visible: true })
        .filter({ hasText: /not listening|does not hear/ }),
    ).toBeFocused();
    await page.getByRole("tab", { name: "Agents", exact: true }).click();
    await page.locator('[data-opener="roster:' + workerTerminal + '"]').click();
    await expect(terminal).toHaveAttribute("aria-pressed", "true");
    await expect(inbox).toBeHidden();
  },
);

test(
  "ADE-1188 the compact header keeps a quiet mark and reports a refusal after the action disappears",
  { tag: "@webkit" },
  async ({ page }) => {
    await setup(page, false, "no_account");
    await page.setViewportSize({ width: 800, height: 600 });
    await page.goto(
      "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
    );
    const header = page.locator(
      ".terminal-head[data-compact] .role-tab-header",
    );
    const read = header.getByRole("button", { name: action, exact: true });
    await expect(read).toBeVisible();
    const quiet = {
      ...candidate,
      unread_mail: undefined,
      unread_mail_from_owner: undefined,
      unread_mail_count: undefined,
      waits: undefined,
      read_waiting_mail: undefined,
    };
    await publishTerminal(page, quiet);
    const mark = header.locator(".deaf-mark").filter({ visible: true });
    const idle =
      "The agent is not listening for messages now. If a message stays unread, adehq will show it here.";
    await expect(mark).toHaveAttribute("data-quiet", "");
    await expect(mark).toHaveAttribute("title", idle);
    await expect(header.getByText(idle, { exact: true })).toHaveCount(0);
    await expect(header.locator("p.read-waiting-mail-status")).toHaveCount(0);
    await publishTerminal(page, candidate);
    await read.click();
    await expect.poll(() => heldRelaunches(page)).toBe(1);
    await publishTerminal(page, { ...candidate, read_waiting_mail: undefined });
    await expect(read).toHaveCount(0);
    const result = header.locator("p.read-waiting-mail-status");
    await expect(result).toBeFocused();
    expect(await heldRelaunches(page, true)).toBe(1);
    const refused =
      "This account cannot start the agent. Check the account and its limits.";
    await expect(page.locator(".notice-region .notice")).toHaveText(refused);
    await expect(result).toHaveText(refused);
    await expect(result).toBeVisible();
    await expect(result).toBeFocused();
    await publishTerminal(page, {
      ...candidate,
      waits: {
        ...candidate.waits,
        id: "unread:1:1796718390000",
        since: ago(1),
      },
    });
    await expect(read).toBeVisible();
    await expect(header.locator(".read-waiting-mail [role=status]")).toHaveText(
      "",
    );
    await expect(result).toHaveText("");
  },
);

for (const dispatch of [false, true]) {
  test(
    "ADE-1188 after Stop one Start row waits a minute for " +
      (dispatch ? "letters and a dispatch" : "letters alone"),
    { tag: "@webkit" },
    async ({ page }) => {
      const stopped = Date.now();
      await page.clock.install({ time: stopped - 10_000 });
      await page.clock.pauseAt(stopped);
      await page.setViewportSize({ width: 1200, height: 900 });
      await page.addInitScript(() =>
        localStorage.setItem("ade.ui.language.v1", "en"),
      );
      const role = roles.find(({ id }) => id === workerRole)!;
      const tab = {
        ...base,
        state: "exited" as const,
        exit: {
          status: { kind: "unknown" as const },
          reason: "exited" as const,
          forced: false,
          at: new Date(stopped).toISOString(),
        },
        agent: { ...base.agent!, state: "ended" as const },
        unread_mail: true as const,
        unread_mail_count: 1,
        unread_mail_from_owner: false,
        mail_work_after: new Date(stopped + 60_000).toISOString(),
      };
      const { waiting } = nothingWaits();
      await addControlCore(page, {
        available: true,
        sessions: [],
        approvals: [],
        consents: [],
        terminals: [tab],
        waiting: { ...waiting, terminals: [tab] },
        roles: [{ ...role, state: "ended" }],
        heldWork: dispatch
          ? [{ role_id: workerRole, project_id: teamId, task: "ADE-21" }]
          : [],
      });
      await page.goto("/?section=overview");
      const list = page.locator(".waiting-page");
      await expect(list).toBeVisible();
      const row = list.locator(".waiting-row");
      await expect(row).toHaveCount(0);
      await page.clock.fastForward(59_999);
      await expect(row).toHaveCount(0);
      await page.clock.fastForward(1);
      await expect(
        row,
        "one stopped-work row when the minute is up",
      ).toHaveCount(1);
      await expect(row).toHaveAttribute("data-waiting", workerTerminal);
      const start = row.getByRole("button", { name: "Start", exact: true });
      await expect(start).toHaveCount(1);
      await expect(start).toBeEnabled();
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.relaunch" || op === "agent.start",
        ),
      ).toEqual([]);
    },
  );
}

const duringTurn = {
  ...candidate,
  waits: undefined,
  deaf: undefined,
  read_waiting_mail: undefined,
  agent: { ...candidate.agent, state: "running" as const },
};

async function mailboxHeader(
  page: Page,
  reply: "full" | "draft_possible" | "no_account" = "no_account",
) {
  await setup(
    page,
    false,
    reply === "full" ? "started" : reply,
    reply === "full",
  );
  await page.setViewportSize({ width: 800, height: 600 });
  await page.goto(
    "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
  );
  const header = page.locator(".terminal-head[data-compact] .role-tab-header");
  const read = header.getByRole("button", { name: action, exact: true });
  await expect(read).toBeVisible();
  return {
    header,
    read,
    result: header.locator("p.read-waiting-mail-status"),
  };
}

test("ADE-1188 mailbox result after cancelling the limit question @webkit", async ({
  page,
}) => {
  const { read, result } = await mailboxHeader(page, "full");
  const dialog = page.locator("dialog.full-limit-dialog[open]");
  await read.click();
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await expect(read).toBeFocused();
  await publishTerminal(page, duringTurn);
  await expect(read).toHaveCount(0);
  expect(
    (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch"),
  ).toHaveLength(1);
  await expect(
    result,
    "a cancelled press cannot report a mailbox restart",
  ).toHaveCount(0);
});

for (const [language, button, warning] of [
  [
    "ru",
    "Дать прочитать",
    "Не удалось подтвердить, что работа спишется с подписки. Проверьте вход в «Аккаунтах» или начните новый разговор.",
  ],
  [
    "en",
    "Have it read them",
    "Could not confirm that this work is paid by the subscription. Check the sign-in in Accounts or start a new conversation.",
  ],
] as const) {
  test(`ADE-1211 the Codex mailbox limit question gives the next step in ${language}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 800, height: 600 });
    await page.addInitScript(
      (locale) => localStorage.setItem("ade.ui.language.v1", locale),
      language,
    );
    const tab = {
      ...candidate,
      agent: {
        ...candidate.agent,
        client: "codex" as const,
        session: { ...candidate.agent.session, client: "codex" as const },
      },
      accounts: candidate.accounts.map((account) => ({
        ...account,
        client: "codex" as const,
      })),
    };
    const { waiting } = nothingWaits();
    await addControlCore(page, {
      available: true,
      sessions: [],
      approvals: [],
      consents: [],
      terminals: [tab],
      waiting: { ...waiting, terminals: [tab] },
      roles: mailboxRoles,
      accounts: accounts.map((account) =>
        account.id === mainAccount ? { ...account, client: "codex" } : account,
      ),
      launches: ["started"],
      fullLimit: {
        account: mainAccount,
        readAt: ago(1),
        fresh: true,
        paidElsewhere: { kind: "way" },
      },
    });
    await page.goto(
      "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
    );
    const header = page.locator(
      ".terminal-head[data-compact] .role-tab-header",
    );
    await header.getByRole("button", { name: button, exact: true }).click();
    const dialog = page.locator("dialog.full-limit-dialog[open]");
    await expect(dialog.getByText(warning, { exact: true })).toBeVisible();
    const cancel = dialog.getByRole("button", {
      name: language === "ru" ? "Отмена" : "Cancel",
      exact: true,
    });
    await expect(cancel).toBeFocused();
    await cancel.press("Enter");
    await expect(dialog).toHaveCount(0);
    expect(
      (await controlRequests(page))
        .filter(({ op }) => op === "agent.relaunch")
        .map(({ args }) => args),
    ).toEqual([
      {
        role_id: workerRole,
        expect_generation: tab.generation,
        session: "resume",
        read_mail: tab.agent.session.id,
        expect_account_id: mainAccount,
      },
    ]);
  });
}

test("ADE-1188 mailbox result after a draft refusal beside the button and a new turn @webkit", async ({
  page,
}) => {
  const { header, read, result } = await mailboxHeader(page, "draft_possible");
  await read.click();
  await expect.poll(() => heldRelaunches(page)).toBe(1);
  expect(await heldRelaunches(page, true)).toBe(1);
  await expect(header.locator(".read-waiting-mail [role=status]")).toHaveText(
    "There is unsent text in the terminal. Send it or clear it.",
  );
  await expect(read).toBeVisible();
  await publishTerminal(page, duringTurn);
  await expect(read).toHaveCount(0);
  await expect(
    result,
    "a refused press cannot report a mailbox restart",
  ).toHaveCount(0);
});

test("ADE-1188 mailbox result when the focused button disappears without a press @webkit", async ({
  page,
}) => {
  const { header, read, result } = await mailboxHeader(page);
  await read.focus();
  await expect(read).toBeFocused();
  await publishTerminal(page, duringTurn);
  await expect(read).toHaveCount(0);
  await expect(result).toHaveCount(0);
  expect(
    (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch"),
  ).toHaveLength(0);
  await expect(
    header,
    "the header takes focus when no status is left",
  ).toBeFocused();
});

test("ADE-1188 mailbox result after a vanished button refusal and a new generation @webkit", async ({
  page,
}) => {
  const { header, read, result } = await mailboxHeader(page);
  await read.click();
  await expect.poll(() => heldRelaunches(page)).toBe(1);
  await publishTerminal(page, { ...candidate, read_waiting_mail: undefined });
  await expect(read).toHaveCount(0);
  expect(await heldRelaunches(page, true)).toBe(1);
  await expect(result).toHaveText(
    "This account cannot start the agent. Check the account and its limits.",
  );
  await publishTerminal(page, {
    ...duringTurn,
    generation: candidate.generation + 1,
  });
  await expect(header.locator(".deaf-mark")).toHaveCount(0);
  await expect(
    result,
    "the next generation cannot own the refusal",
  ).toHaveCount(0);
});

for (const order of ["event-first", "reply-first"] as const) {
  test(
    "ADE-1188 accepted mailbox press follows generation 2 " +
      order +
      " @webkit",
    async ({ page }) => {
      await setup(page, false, "started", false, order);
      await page.goto(
        "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
      );
      const header = page.locator(".role-tab-header");
      const read = header.getByRole("button", { name: action, exact: true });
      const result = header.locator("p.read-waiting-mail-status");
      const waiting = "Waiting for the agent to read its letters.";
      await read.click();
      await expect.poll(() => heldRelaunches(page)).toBe(1);
      if (order === "event-first") {
        await expect(read).toHaveCount(0);
        await expect(result.filter({ hasText: waiting })).toHaveCount(0);
      } else {
        await expect(
          header.locator(".read-waiting-mail [role=status]"),
        ).toHaveText("The agent can now read its letters.");
      }
      expect(await heldRelaunches(page, true)).toBe(1);
      await expect(read).toHaveCount(0);
      await expect(
        result,
        "the new generation is waiting for its letters",
      ).toHaveText(waiting);
      const taken = {
        ...duringTurn,
        generation: candidate.generation + 1,
        unread_mail: undefined,
        unread_mail_count: undefined,
        unread_mail_from_owner: undefined,
      };
      await publishTerminal(page, taken);
      await expect(result).toHaveText("No letters are waiting for this agent.");
      await publishTerminal(page, {
        ...taken,
        unread_mail: true,
        unread_mail_count: 1,
        unread_mail_from_owner: false,
        waits: { ...candidate.waits, id: "unread:2:1796718450000" },
      });
      await expect(result).toHaveCount(0);
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "agent.relaunch",
        ),
      ).toHaveLength(1);
    },
  );
}

test("ADE-1188 a settled mailbox reply before the clearing event ends asking on the same generation @webkit", async ({
  page,
}) => {
  await setup(page, false, "started", false, "settled-first");
  await page.goto(
    "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
  );
  const header = page.locator(".role-tab-header");
  const read = header.getByRole("button", { name: action, exact: true });
  await read.click();
  await expect.poll(() => heldRelaunches(page)).toBe(1);
  await expect(header.locator(".read-waiting-mail [role=status]")).toHaveText(
    "The agent can now read its letters.",
  );
  expect(await heldRelaunches(page, true)).toBe(1);
  await expect(read).toHaveCount(0);
  await expect(header.locator("p.read-waiting-mail-status")).toHaveText(
    "The agent is not listening for messages now. If a message stays unread, adehq will show it here.",
  );
  expect(
    (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch"),
  ).toHaveLength(1);
});

for (const [width, height, reason, en, ru] of [
  [
    390,
    844,
    "room",
    "adehq stopped the agent so it could read its letters but did not start it again: the account has no room left or the project's threshold is reached.",
    "adehq остановил агента, чтобы он прочитал письма, но не запустил снова: лимит аккаунта закончился или достигнут порог проекта.",
  ],
  [
    800,
    600,
    "payer",
    "adehq stopped the agent so it could read its letters but did not start it again: it could not confirm that the subscription pays.",
    "adehq остановил агента, чтобы он прочитал письма, но не запустил снова: не удалось подтвердить, что работу оплатит подписка.",
  ],
  [
    1280,
    900,
    "start",
    "adehq stopped the agent so it could read its letters but could not start it again.",
    "adehq остановил агента, чтобы он прочитал письма, но запустить снова не удалось.",
  ],
] as const) {
  for (const language of ["ru", "en"] as const) {
    test(
      `ADE-1188 a stopped mailbox resume explains ${reason} and offers one Start immediately, ${language} ${width}`,
      { tag: "@webkit" },
      async ({ page }, info) => {
        await page.setViewportSize({ width, height });
        await page.addInitScript(
          (lang) => localStorage.setItem("ade.ui.language.v1", lang),
          language,
        );
        const at = new Date().toISOString();
        const tab = {
          ...base,
          state: "exited" as const,
          exit: {
            status: { kind: "unknown" as const },
            reason: "closed" as const,
            forced: false,
            at,
          },
          agent: { ...candidate.agent, state: "ended" as const },
          unread_mail: true as const,
          unread_mail_count: 1,
          unread_mail_from_owner: false,
          mail_work_after: at,
          mail_resume_refusal: reason,
        };
        const role = roles.find(({ id }) => id === workerRole)!;
        const { waiting } = nothingWaits();
        await addControlCore(page, {
          available: true,
          sessions: [],
          approvals: [],
          consents: [],
          terminals: [tab],
          waiting: { ...waiting, terminals: [tab] },
          roles: [
            {
              ...role,
              state: "ended",
              control: {
                ...role.control!,
                launch:
                  reason === "start"
                    ? null
                    : {
                        state: "exited",
                        generation: tab.generation,
                        spawned_at: tab.created_at,
                        at,
                      },
              },
            },
          ],
          heldWork: [],
        });
        await page.goto("/?section=overview");
        const row = page.locator(".waiting-page .waiting-row");
        await expect(row).toHaveCount(1);
        await expect(row).toHaveAttribute("data-waiting", workerTerminal);
        const start = row.getByRole("button", {
          name: language === "ru" ? "Запустить" : "Start",
          exact: true,
        });
        await expect(start).toBeVisible();
        await expect(start).toBeEnabled();
        await shot(page, {
          path: info.outputPath(`ade-1188-work-${language}-${width}.png`),
        });
        await page.goto(
          "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
        );
        const line = page.locator(
          ".terminal-head .role-tab-header .read-waiting-mail-status",
        );
        await expect(line).toHaveText(language === "ru" ? ru : en);
        await expect(
          page.locator('.terminal-head [data-launch="unverified"]'),
        ).toHaveCount(0);
        await expect(line).toBeVisible();
        await expect(line).toBeInViewport({ ratio: 1 });
        expect(
          await line.evaluate(
            (node) =>
              node.scrollWidth <= node.clientWidth &&
              node.scrollHeight <= node.clientHeight,
          ),
        ).toBe(true);
        await shot(page, {
          path: info.outputPath(`ade-1188-reason-${language}-${width}.png`),
        });
      },
    );
  }
}
