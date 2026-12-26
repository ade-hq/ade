import { expect, test, type Page } from "@playwright/test";
import type {
  Common_AdapterRole,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import {
  addControlCore,
  agentTerminal,
  ago,
  heldRoleLists,
  leadRole,
  publishTerminal,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const tabUrl = `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`;
const mark = "не прочитал писем: 1";
const row = `[data-waiting="${workerTerminal}"]`;
const tab = terminals.find((item) => item.id === workerTerminal)!;
const queued: Common_Terminal = {
  ...tab,
  agent: {
    ...tab.agent!,
    state: "running",
    session: { ...tab.agent!.session, verification: "verified" },
  },
  unread_mail: true,
  unread_mail_count: 1,
};
const unread: Common_Terminal = {
  ...queued,
  agent: { ...queued.agent!, state: "waiting_input" },
  waits: { id: "unread:1:1796718330000", reason: "unread", since: ago(2) },
};
const solo = terminals.find((item) => item.id === agentTerminal)!;
const soloQueued: Common_Terminal = {
  ...solo,
  agent: {
    ...solo.agent!,
    state: "waiting_input",
    session: { ...solo.agent!.session, verification: "verified" },
  },
  unread_mail: true,
  unread_mail_count: 1,
};
const soloWaiting: Common_Terminal = {
  ...soloQueued,
  waits: {
    id: "resumed_idle:2:1796718330000",
    reason: "resumed_idle",
    since: ago(2),
  },
};

async function stand(
  page: Page,
  terminal: Common_Terminal,
  unreadWait: ControlSetup["unreadWait"],
  seat: "pm" | "lead" | "worker" | "reviewer" | null,
  startedByOwner = seat === "lead",
  single = soloWaiting,
  holdRoleList = false,
) {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const setup = nothingWaits();
  setup.waiting.terminals = [terminal, single];
  await addControlCore(page, {
    ...setup,
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    unreadWait,
    holdRoleList,
    dialogueTurn: null,
    dialogueRead: {
      state: "available",
      client: terminal.agent!.client,
      session_id: terminal.agent!.session.id!,
      generation: terminal.generation,
      items: [],
      start: 0,
      end: 0,
      size: 0,
      older: false,
      more: false,
    },
    roles: roles.map<Common_AdapterRole>((role) =>
      role.id === workerRole
        ? {
            ...role,
            state: terminal.agent!.state,
            control: seat
              ? {
                  ...role.control!,
                  set: seat,
                  started_by: startedByOwner
                    ? { kind: "owner" }
                    : role.control!.started_by,
                  launch: {
                    generation: terminal.generation,
                    state: "brief_running",
                    evidence: "report",
                    spawned_at: terminal.created_at,
                    at: terminal.created_at,
                  },
                }
              : undefined,
          }
        : role,
    ),
  });
}

test.use({ viewport: { width: 390, height: 844 } });

test(
  "ADE-930 the roster fallback keeps queued mail for a never-started role without control",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
    );
    const standing = roles.find((role) => role.id === leadRole)!;
    const title = "Дежурный по поставке";
    const neverStarted: Common_AdapterRole = {
      ...standing,
      title,
      terminal_id: null,
      session: null,
      state: "never_started",
      unread_mail: true,
      unread_mail_count: 1,
    };
    await addControlCore(page, {
      available: false,
      approvals: [],
      consents: [],
      sessions: [],
      unreadWait: "unread_wait",
      roles: [neverStarted],
      terminals: [],
    });
    await page.goto(`/?project=${teamId}&tab=agents`);
    await expect(page.getByText(title, { exact: true })).toBeVisible();
    await expect(
      page.getByRole("img", { name: "1 непрочитанное сообщение", exact: true }),
    ).toHaveText("1 непрочитанное");
  },
);

test(
  "ADE-930 the lead's mark follows the core's unread wait instead of queued mail",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(page, queued, "unread_wait_routing", "lead");
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(header).toBeVisible();
    await expect(header.locator(".unread-mail-mark")).toHaveCount(0);

    await publishTerminal(page, unread);
    await expect(
      header.getByRole("img", { name: mark, exact: true }),
    ).toBeVisible();
    await publishTerminal(page, queued);
    await expect(header.locator(".unread-mail-mark")).toHaveCount(0);
  },
);

test(
  "ADE-930 a single agent keeps its queued-mail mark and has no unread Overview row",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(page, unread, "unread_wait_routing", "lead", true, soloQueued);
    await page.goto(
      `/?project=${singleId}&tab=terminals&terminal=${agentTerminal}`,
    );
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(
      header.getByRole("img", {
        name: "1 непрочитанное сообщение",
        exact: true,
      }),
    ).toHaveText("1 непрочитанное");

    await page.goto("/?section=overview");
    await expect(page.locator(row)).toBeVisible();
    await expect(page.locator(`[data-waiting="${agentTerminal}"]`)).toHaveCount(
      0,
    );
  },
);

async function queuedWithoutControl(
  page: Page,
  terminal: Common_Terminal,
  url: string,
) {
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const setup = nothingWaits();
  setup.waiting.terminals = [terminal];
  await addControlCore(page, {
    ...setup,
    available: false,
    approvals: [],
    sessions: [],
    consents: [],
    unreadWait: "unread_wait_routing",
  });
  await page.goto(url);
}

test(
  "ADE-930 a single agent without role control keeps its queued-mail mark",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await queuedWithoutControl(
      page,
      soloQueued,
      `/?project=${singleId}&tab=terminals&terminal=${agentTerminal}`,
    );
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(
      header.getByRole("img", {
        name: "1 непрочитанное сообщение",
        exact: true,
      }),
    ).toHaveText("1 непрочитанное");
  },
);

test(
  "ADE-930 a team role without role control keeps its queued-mail mark",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await queuedWithoutControl(page, queued, tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(
      header.getByRole("img", {
        name: "1 непрочитанное сообщение",
        exact: true,
      }),
    ).toHaveText("1 непрочитанное");
  },
);

test(
  "ADE-930 a worker has no mark before or after the role list answers",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(
      page,
      queued,
      "unread_wait_routing",
      "worker",
      false,
      soloWaiting,
      true,
    );
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(header).toBeVisible();
    await expect.poll(() => heldRoleLists(page)).toBeGreaterThan(0);
    const badge = header.locator(".unread-mail-mark");
    await expect(badge, "worker mark while the role list is held").toHaveCount(
      0,
    );

    expect(await heldRoleLists(page, true)).toBeGreaterThan(0);
    await header.locator(".role-tab-more").click();
    await expect(
      header.getByRole("button", { name: "Восстановление", exact: true }),
    ).toBeVisible();
    await expect(badge).toHaveCount(0);
  },
);

test(
  "ADE-930 an idle lead gets only the unread-wait mark after the role list answers",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(
      page,
      unread,
      "unread_wait_routing",
      "lead",
      true,
      soloWaiting,
      true,
    );
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(header).toBeVisible();
    await expect.poll(() => heldRoleLists(page)).toBeGreaterThan(0);
    await expect(
      header.locator(".unread-mail-mark"),
      "lead mark while the role list is held",
    ).toHaveCount(0);

    expect(await heldRoleLists(page, true)).toBeGreaterThan(0);
    await expect(
      header.getByRole("img", { name: mark, exact: true }),
    ).toHaveText(mark);
    await expect(
      header.getByText("1 непрочитанное", { exact: true }),
    ).toHaveCount(0);
  },
);

test(
  "ADE-930 a single agent keeps its queued-mail mark while the role list is held",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(
      page,
      queued,
      "unread_wait_routing",
      "worker",
      false,
      soloQueued,
      true,
    );
    await page.goto(
      `/?project=${singleId}&tab=terminals&terminal=${agentTerminal}`,
    );
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(header).toBeVisible();
    await expect.poll(() => heldRoleLists(page)).toBeGreaterThan(0);
    const badge = header.getByRole("img", {
      name: "1 непрочитанное сообщение",
      exact: true,
    });
    await expect(
      badge,
      "single-agent mark while the role list is held",
    ).toHaveText("1 непрочитанное");

    expect(await heldRoleLists(page, true)).toBeGreaterThan(0);
    await header.locator(".role-tab-more").click();
    await expect(
      header.getByRole("button", { name: "Восстановление", exact: true }),
    ).toBeVisible();
    await expect(badge).toHaveText("1 непрочитанное");
  },
);

test(
  "ADE-930 Dialogue points to the Terminal only while the agent can be written to",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(page, queued, "unread_wait_routing", "lead");
    await page.goto(tabUrl);
    await page
      .getByRole("group", { name: "Что показать у роли" })
      .getByRole("button", { name: "Диалог", exact: true })
      .click();
    const note = page
      .getByRole("region", { name: "Диалог" })
      .locator(".dialogue-note");
    await expect(note).toBeVisible();
    await expect(note).toHaveText(
      "Только чтение. Писать агенту нужно в терминале.",
    );

    const ended = { ...queued.agent!, state: "ended" as const };
    for (const state of ["exited", "lost"] as const) {
      await publishTerminal(page, { ...queued, state, agent: ended });
      await expect(note).toHaveText("Только чтение.");
    }
  },
);

test(
  "ADE-930 a stopped PM keeps the queued-mail mark and its old wording",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(
      page,
      {
        ...queued,
        state: "exited",
        agent: { ...queued.agent!, state: "ended" },
      },
      "unread_wait_routing",
      "pm",
    );
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(
      header.getByRole("img", {
        name: "1 непрочитанное сообщение",
        exact: true,
      }),
    ).toHaveText("1 непрочитанное");

    await page.goto("/?section=agents");
    const row = page.locator(`.agent-row[data-role="${workerRole}"]`);
    await expect(
      row.getByRole("img", { name: "1 непрочитанное сообщение", exact: true }),
    ).toHaveText("1 непрочитанное");
  },
);

test.describe("compact unread header", () => {
  test.use({ viewport: { width: 800, height: 600 } });

  test(
    "ADE-930 the whole idle state remains readable beside both marks at 800x600",
    { tag: "@webkit" },
    async ({ page }) => {
      await stand(
        page,
        { ...unread, deaf: true },
        "unread_wait_routing",
        "lead",
      );
      await page.goto(tabUrl);
      const unreadMark = page.getByRole("img", { name: mark, exact: true });
      const summary = page
        .getByRole("tabpanel", { name: "Терминалы", exact: true })
        .locator(".terminal-head[data-compact] .role-summary")
        .filter({ has: unreadMark, visible: true });
      await expect(
        summary.getByRole("img", { name: mark, exact: true }),
      ).toBeVisible();
      await expect(summary.locator(":scope > .deaf-mark")).toBeVisible();
      const state = summary.locator(":scope > .role-tab-state");
      await expect(state).toHaveText("Свободен");
      await expect
        .poll(() =>
          state.evaluate(
            (element) => element.scrollWidth <= element.clientWidth,
          ),
        )
        .toBe(true);
    },
  );
});

test(
  "ADE-930 mail routed to a worker's dispatcher leaves no mark or row for the person",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const terminal = { ...unread, waits: undefined };
    await stand(page, terminal, "unread_wait_routing", "worker");
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(header).toBeVisible();
    await expect(header.locator(".unread-mail-mark")).toHaveCount(0);

    await page.goto("/?section=overview");
    await expect(
      page.locator(`[data-waiting="${agentTerminal}"]`),
    ).toBeVisible();
    await expect(page.locator(row)).toHaveCount(0);
  },
);

test(
  "ADE-930 a reviewer gets neither mark nor Overview row on an earlier core",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(page, { ...unread, deaf: true }, "unread_wait", "reviewer");
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(header).toBeVisible();
    await expect(header.locator(".unread-mail-mark")).toHaveCount(0);
    await expect(header.getByText(/Напишите ей в терминале/)).toHaveCount(0);

    await page.goto("/?section=overview");
    await expect(
      page.locator(`[data-waiting="${agentTerminal}"]`),
    ).toBeVisible();
    await expect(page.locator(row)).toHaveCount(0);
  },
);

test(
  "ADE-930 a loaded role without a control set gets the deaf advice",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(page, { ...unread, deaf: true }, "unread_wait_routing", null);
    await page.goto(tabUrl);
    const header = page.locator(".role-tab-header").filter({ visible: true });
    await expect(
      header
        .getByText(/Напишите ей в терминале/)
        .filter({ visible: true })
        .first(),
    ).toBeVisible();
  },
);

test(
  "ADE-930 the core can project a worker's unread wait to the person in a project without a PM",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await stand(page, unread, "unread_wait_routing", "worker", true);
    await page.goto("/?section=overview");
    await expect(page.locator(row)).toBeVisible();
    await page.locator(row).getByRole("button").click();
    await expect(
      page.getByRole("img", { name: mark, exact: true }),
    ).toBeVisible();
  },
);
