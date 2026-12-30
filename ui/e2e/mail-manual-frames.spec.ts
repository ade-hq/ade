import { expect, test, type Page, type TestInfo } from "@playwright/test";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  leadRole,
  mainAccount,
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

async function setup(page: Page, width: number, quiet = false) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const tab = quiet
    ? {
        ...candidate,
        unread_mail: undefined,
        unread_mail_from_owner: undefined,
        unread_mail_count: undefined,
        waits: undefined,
        read_waiting_mail: undefined,
      }
    : candidate;
  const { waiting } = nothingWaits();
  await addControlCore(page, {
    available: true,
    sessions: [],
    approvals: [],
    consents: [],
    terminals: [tab],
    waiting: { ...waiting, terminals: [tab] },
    launches: ["wait_over"],
    roles: roles.map((role) =>
      role.id === workerRole
        ? { ...role, control: { ...role.control!, set: "lead" } }
        : role.id === leadRole
          ? { ...role, terminal_id: null }
          : role,
    ),
  });
}

async function frame(page: Page, info: TestInfo, label: string, width: number) {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await shot(page, {
    path: info.outputPath("ade-1188-" + label + "-ru-" + width + ".png"),
    animations: "disabled",
    fullPage: true,
  });
}
for (const width of [390, 1200]) {
  test("ADE-1188 manual frames project " + width, async ({ page }, info) => {
    await setup(page, width);
    await page.goto("/?project=" + teamId + "&tab=overview");
    const read = page
      .getByRole("button", { name: "Дать прочитать", exact: true })
      .filter({ visible: true });
    await expect(read).toBeVisible();
    await read.scrollIntoViewIfNeeded();
    await frame(page, info, "project", width);
  });
  test("ADE-1188 manual frames quiet lead " + width, async ({ page }, info) => {
    await setup(page, width, true);
    await page.goto(
      "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
    );
    const header = page.locator(".role-tab-header").filter({ visible: true });
    const words =
      "Агент сейчас не ждёт сообщений. Если письмо останется непрочитанным, adehq покажет его здесь.";
    const mark = header.locator(".deaf-mark").filter({ visible: true });
    await expect(mark).toHaveAttribute("data-quiet", "");
    await expect(mark).toHaveAttribute("title", words);
    await expect(header.getByText(words, { exact: true })).toBeVisible();
    await expect(
      header.getByRole("button", { name: "Дать прочитать", exact: true }),
    ).toHaveCount(0);
    await frame(page, info, "quiet", width);
  });
  test("ADE-1188 manual frames press " + width, async ({ page }, info) => {
    await setup(page, width);
    await page.goto("/?section=overview");
    const row = page.locator('[data-waiting="' + workerTerminal + '"]');
    const read = row.getByRole("button", {
      name: "Дать прочитать",
      exact: true,
    });
    await expect(read).toBeVisible();
    await frame(page, info, "overview", width);
    await read.click();
    await expect(
      row.getByText("Письма уже прочитаны или агент занят. Список обновлён.", {
        exact: true,
      }),
    ).toBeVisible();
    await frame(page, info, "refusal", width);
    await page.goto(
      "/?project=" + teamId + "&tab=terminals&terminal=" + workerTerminal,
    );
    const action = page
      .locator(".role-tab-header")
      .getByRole("button", { name: "Дать прочитать", exact: true })
      .filter({ visible: true });
    await expect(action).toBeVisible();
    await frame(page, info, "header", width);
  });
  test("ADE-1188 manual frames stopped " + width, async ({ page }, info) => {
    const stopped = Date.now();
    await page.clock.install({ time: stopped - 10_000 });
    await page.clock.pauseAt(stopped);
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "ru"),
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
      heldWork: [],
    });

    await page.goto("/?section=overview");
    await expect(page.locator(".waiting-page")).toBeVisible();
    await page.clock.fastForward(60_000);
    const row = page.locator(".waiting-page .waiting-row");
    await expect(row).toHaveCount(1);
    await expect(
      row.getByRole("button", { name: "Запустить", exact: true }),
    ).toBeEnabled();
    await page.clock.resume();
    await frame(page, info, "stopped", width);
  });
}
