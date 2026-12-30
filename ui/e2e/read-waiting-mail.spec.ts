import { expect, test, type Page } from "@playwright/test";
import { shot } from "./support/core-build";
import {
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

async function setup(
  page: Page,
  older = false,
  result: "started" | "wait_over" | "no_account" = "wait_over",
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
    ...(result === "no_account" ? { holdRelaunch: true as const } : {}),
    roles: roles.map((role) =>
      role.id === workerRole
        ? { ...role, control: { ...role.control!, set: "lead" } }
        : role.id === leadRole
          ? { ...role, terminal_id: null }
          : role,
    ),
  });
}

const action = "Have it read them";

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
