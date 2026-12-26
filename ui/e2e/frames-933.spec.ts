// ADE-933: the agents of a project as a tree. The roles a person works with
// stand at the top, the agents they started lie folded under them, all but those
// that need the person, and nobody but the person folds or unfolds. The core is
// the bridge of `control-core.ts`.
/* Probe only: frames of ADE-933. */
import { expect, test, type Page } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import type {
  Common_AdapterRole,
  Common_ControlRole,
  Common_RoleRecovery,
  Common_TaskDetail,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { ru } from "../src/i18n/ru";
import {
  addControlCore,
  ago,
  changeTeam,
  mainAccount,
  planQuestions,
  publishTerminal,
  roles,
  teamId,
  terminals,
  unverified,
} from "./support/control-core";
import { everythingWaits, nothingWaits } from "./support/waiting-core";

const words = ru.team.roster.live.branch;
const id = (kind: number, n: number) =>
  `01a254bc-f780-7${String(kind).padStart(3, "0")}-8003-${String(n).padStart(12, "0")}`;

interface Member {
  terminal: Common_Terminal;
  role: Common_AdapterRole;
}

/** `n` is the member's age: a larger one was made later. */
function member(
  n: number,
  title: string,
  set: Common_ControlRole["set"],
  started_by: Common_ControlRole["started_by"] = { kind: "owner" },
  state: "running" | "waiting_input" = "waiting_input",
): Member {
  const base = terminals[0]!;
  const role_id = id(933, n);
  const terminal: Common_Terminal = {
    ...base,
    id: id(934, n),
    title,
    title_user: title,
    position: n,
    agent: {
      ...base.agent!,
      role_id,
      state,
      state_since: ago(4),
      idle_confirmed_at: state === "running" ? null : ago(3),
    },
  };
  return {
    terminal,
    role: {
      ...roles[1]!,
      id: role_id,
      key: `role-${String(n)}`,
      title,
      terminal_id: terminal.id,
      state,
      created_at: ago(60 - n),
      control: { set, started_by, keep: null, launch: null },
    },
  };
}

const development = member(0, "Разработка", "worker");
const pm = member(1, "ПМ", "pm");
const lead = member(2, "Лид", "lead", {
  kind: "role",
  role_id: pm.role.id,
});
const byLead = { kind: "role", role_id: lead.role.id } as const;
const maker = (n: number, state: "running" | "waiting_input" = "running") =>
  member(n, `Агент номер ${String(n)}`, "worker", byLead, state);
/** Made after the lead's agents, so its row stands below their branch. */
const design = member(40, "Дизайн", "worker");

const ended = (
  { terminal }: Member,
  state: "exited" | "lost",
): Common_Terminal => ({
  ...terminal,
  state,
  exit: {
    status: { kind: "unix_code", code: 0 },
    reason: "exited",
    forced: false,
    at: ago(0),
  },
  agent: { ...terminal.agent!, state: "ended", state_since: ago(0) },
});

async function open(
  page: Page,
  team: Member[],
  height = 1400,
  width = 1200,
  tasks: Common_TaskDetail[] = [],
  planPreviews?: Record<string, Result<"account.plan.preview">>,
  recovery?: Record<string, Common_RoleRecovery>,
) {
  await page.setViewportSize({ width, height });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: team.map(({ terminal }) => terminal),
    roles: team.map(({ role }) => role),
    ...(planPreviews ? { planPreviews } : {}),
    ...(recovery ? { recovery } : {}),
    waiting: {
      ...nothingWaits().waiting,
      terminals: team.map(({ terminal }) => terminal),
      tasks,
    },
  });
  await page.goto(`/?project=${teamId}&tab=agents`);
  await expect(row(page, pm)).toBeVisible();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
}

const row = (page: Page, { terminal }: Member) =>
  page.locator(`[data-opener="roster:${terminal.id}"]`);
const fold = (page: Page) =>
  page
    .locator(".row-fold-toggle")
    .and(page.getByRole("button", { name: words.of(lead.role.title) }));

/** What the fold line under the lead says, its button and its numbers. */
const line = (page: Page) => page.locator(".row-fold", { has: fold(page) });

/** The top of every row and fold line, in order, from the list's own top. */
const layout = (page: Page) =>
  page.locator(".roster-table .roster").evaluate((list) =>
    [...list.querySelectorAll<HTMLElement>("[data-opener], .row-fold")].map(
      (each) => {
        const { top, height } = each.getBoundingClientRect();
        const from = list.getBoundingClientRect().top;
        return `${each.dataset.opener ?? "fold"} ${(top - from).toFixed(1)} ${height.toFixed(1)}`;
      },
    ),
  );
const inWindow = (page: Page, member: Member) =>
  row(page, member).evaluate((each) => each.getBoundingClientRect().top);

/** Two frames: what an event changes is drawn, and so is what follows from it. */
const drawn = (page: Page) =>
  page.evaluate(
    () =>
      new Promise<void>((done) =>
        requestAnimationFrame(() => requestAnimationFrame(() => done())),
      ),
  );


void [changeTeam, planQuestions, mainAccount, inWindow, everythingWaits, design, maker, layout, unverified, publishTerminal];
test("frames of a folded branch with one row in sight", async ({ page }) => {
  const done = ["Разработчик экрана оплаты", "Тесты возвратов", "Проверка чеков", "Адреса доставки", "Поиск по заказам"].map((title, n) => {
    const each = member(3 + n, title, "worker", byLead);
    return { ...each, terminal: ended(each, "exited") };
  });
  const silent = member(9, "Уведомления о доставке", "worker", byLead, "running");
  silent.role.control!.launch = unverified;
  silent.terminal.generation = unverified.generation;
  const works = member(10, "Экран корзины", "worker", byLead, "running");
  await open(page, [development, pm, lead, ...done.slice(0, 3), silent, ...done.slice(3), works], 900, 1440);
  for (const [width, height] of [[390, 1040], [800, 900], [1440, 900]] as const) {
    await page.setViewportSize({ width, height });
    await expect(row(page, silent)).toBeVisible();
    for (const each of [...done, works]) await expect(row(page, each)).toHaveCount(0);
    await drawn(page);
    await expect(row(page, silent)).toBeInViewport({ ratio: 1 });
    const seen = await row(page, silent).evaluate((each) => ({ height: each.getBoundingClientRect().height, sideways: document.documentElement.scrollWidth - document.documentElement.clientWidth, notice: (() => { const at = each.querySelector<HTMLElement>(".agent-row-launch")!; return `${String(at.scrollWidth)}/${String(at.clientWidth)}`; })() }));
    console.log(`SEEN ${String(width)} ${JSON.stringify(seen)} name ${await row(page, silent).locator(".agent-row-name-text").evaluate((each) => `${String(each.scrollWidth)}/${String(each.clientWidth)}`)}`);
    await page.screenshot({ path: `artifacts/browser/fold-${test.info().project.name}-${String(width)}.png`, fullPage: true });
  }
});
