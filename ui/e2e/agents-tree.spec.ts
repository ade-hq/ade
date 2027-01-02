// ADE-933: the agents of a project as a tree. The roles a person works with
// stand at the top, the agents they started lie folded under them, all but those
// that need the person, and nobody but the person folds or unfolds. The core is
// the bridge of `control-core.ts`.
import { expect, test, type Locator, type Page } from "@playwright/test";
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
  publishRole,
  publishTerminal,
  roles,
  teamId,
  terminals,
  unverified,
  type ControlSetup,
} from "./support/control-core";
import { everythingWaits, nothingWaits } from "./support/waiting-core";

const words = ru.team.roster.live.branch;
const id = (kind: number, n: number) =>
  `01a254bc-f780-7${String(kind).padStart(3, "0")}-8003-${String(n).padStart(12, "0")}`;

interface Member {
  /** A role that waits for its first start keeps it to itself (`waiting`). */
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
/** The same role before its first start: it has no tab yet. */
const waiting = (each: Member): Member => ({
  ...each,
  role: { ...each.role, terminal_id: null, state: "never_started" },
});
/** The account and the model that the plan gives a start. */
const planned: Result<"account.plan.preview"> = {
  outcome: null,
  active: null,
  next: {
    account_id: mainAccount,
    client: "claude_code",
    model: "claude-opus-5-5",
    transition: "start",
  },
  reason: null,
  retry_at: null,
  limits: [],
  auto_move: false,
  skipped: [],
};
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
  launches?: ControlSetup["launches"],
) {
  const tabs = team
    .filter(({ role }) => role.terminal_id)
    .map(({ terminal }) => terminal);
  await page.setViewportSize({ width, height });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    terminals: tabs,
    roles: team.map(({ role }) => role),
    ...(planPreviews ? { planPreviews } : {}),
    ...(recovery ? { recovery } : {}),
    ...(launches ? { launches } : {}),
    waiting: {
      ...nothingWaits().waiting,
      terminals: tabs,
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

/** Which of these parts of a row its edges cut off at the end of the line. */
const cutOff = (each: Locator, parts: string[]) =>
  each.evaluate(
    (row, parts) =>
      parts.filter((part) => {
        const shown = row.querySelector(part);
        if (!shown || shown.getClientRects().length === 0) return false;
        let { right } = shown.getBoundingClientRect();
        // A name may end in an ellipsis; a notice and a badge may not.
        if (part !== ".agent-row-name") {
          const words = document.createRange();
          words.selectNodeContents(shown);
          right = Math.max(right, words.getBoundingClientRect().right);
        }
        for (let at = shown; at !== row; at = at.parentElement!) {
          const { display, overflowX } = getComputedStyle(at);
          if (
            display !== "contents" &&
            overflowX !== "visible" &&
            right > at.getBoundingClientRect().right + 0.5
          )
            return true;
        }
        return false;
      }),
    parts,
  );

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

test(
  "main roles stand in view, and only the person unfolds the agents they started",
  { tag: "@webkit" },
  async ({ page }) => {
    const team = [development, pm, lead, maker(3), maker(4, "waiting_input")];
    await open(page, team);
    for (const each of [development, pm, lead])
      await expect(row(page, each)).toBeVisible();
    await expect(row(page, team[3]!)).toHaveCount(0);
    await expect(fold(page)).toHaveAttribute("aria-expanded", "false");
    await expect(line(page)).toContainText(ru.team.roster.count(2));
    await expect(line(page)).toContainText(words.working(1));
    await expect(line(page)).toContainText(words.free(1));
    // The PM first, then the leads, whoever is older.
    expect((await layout(page)).map((each) => each.split(" ")[0])).toEqual([
      `roster:${pm.terminal.id}`,
      `roster:${lead.terminal.id}`,
      "fold",
      `roster:${development.terminal.id}`,
    ]);

    await fold(page).focus();
    await page.keyboard.press("Enter");
    await expect(fold(page)).toHaveAttribute("aria-expanded", "true");
    await expect(
      page.getByRole("list", { name: words.of(lead.role.title) }),
    ).toBeVisible();
    await expect(row(page, team[3]!)).toBeVisible();

    await page.reload();
    await expect(row(page, team[3]!)).toBeVisible();
    await fold(page).click();
    await expect(row(page, team[3]!)).toHaveCount(0);
    await page.reload();
    await expect(row(page, lead)).toBeVisible();
    await expect(fold(page)).toHaveAttribute("aria-expanded", "false");
  },
);

test(
  "in a folded branch an agent that appears or finishes changes only the numbers, and one that fails comes into sight",
  { tag: "@webkit" },
  async ({ page }) => {
    const [first, second, third] = [maker(3), maker(4), maker(5)];
    await open(page, [development, pm, lead, first, second, design]);
    const before = await layout(page);
    const same = async () => {
      await drawn(page);
      expect(await layout(page)).toEqual(before);
    };

    await changeTeam(page, { terminal: third.terminal });
    await same();
    await changeTeam(page, { role: third.role });
    await expect(line(page)).toContainText(ru.team.roster.count(3));
    await same();
    await publishTerminal(page, ended(first, "exited"));
    await expect(line(page)).toContainText(words.stopped(1));
    await same();

    await publishTerminal(page, ended(second, "lost"));
    await expect(line(page)).toContainText(words.attention(1));
    await expect(row(page, second)).toBeVisible();
    await drawn(page);
    const names = (rows: string[]) => rows.map((each) => each.split(" ")[0]);
    const after = await layout(page);
    // The PM, the lead and the folded line stand where they stood.
    expect(after.slice(0, 3)).toEqual(before.slice(0, 3));
    expect(names(after)).toEqual([
      ...names(before).slice(0, 3),
      `roster:${second.terminal.id}`,
      ...names(before).slice(3),
    ]);
    await expect(fold(page)).toHaveAttribute("aria-expanded", "false");

    // Nothing folds away by itself: it stays until the person has folded it.
    await publishTerminal(page, {
      ...second.terminal,
      generation: second.terminal.generation + 1,
    });
    await expect(line(page)).toContainText(words.working(2));
    await drawn(page);
    expect(await layout(page)).toEqual(after);
    await fold(page).click();
    await expect(row(page, third)).toBeVisible();
    await fold(page).click();
    await expect(row(page, second)).toHaveCount(0);
    await same();
  },
);

test(
  "the first agent of a lead moves no row",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(page, [development, pm, lead, design]);
    await expect(page.locator(".row-fold")).toHaveText([words.none]);
    const before = await layout(page);
    const first = maker(3);
    await changeTeam(page, { terminal: first.terminal });
    await changeTeam(page, { role: first.role });
    await expect(line(page)).toContainText(ru.team.roster.count(1));
    await drawn(page);
    expect(await layout(page)).toEqual(before);
  },
);

test(
  "an open branch grows at its end, and an agent that finishes, fails or goes moves no row",
  { tag: "@webkit" },
  async ({ page }) => {
    const [first, second, third] = [maker(3), maker(4), maker(5)];
    await open(page, [development, pm, lead, first, second, design]);
    await fold(page).click();
    await expect(row(page, second)).toBeVisible();
    const before = await layout(page);
    // All but the two top roles that stand below the branch.
    const above = before.slice(0, -2);

    await changeTeam(page, { terminal: third.terminal });
    await drawn(page);
    expect(await layout(page)).toEqual(before);
    await changeTeam(page, { role: third.role });
    await expect(row(page, third)).toBeVisible();
    const grown = await layout(page);
    expect(grown.slice(0, above.length)).toEqual(above);
    expect(grown.map((each) => each.split(" ")[0]).slice(-3)).toEqual([
      `roster:${third.terminal.id}`,
      `roster:${development.terminal.id}`,
      `roster:${design.terminal.id}`,
    ]);

    await publishTerminal(page, ended(first, "exited"));
    await expect(row(page, first)).toContainText("Остановлен");
    await drawn(page);
    expect(await layout(page)).toEqual(grown);
    await publishTerminal(page, ended(second, "lost"));
    await expect(row(page, second)).toHaveAttribute("data-stopped", "");
    await drawn(page);
    expect(await layout(page)).toEqual(grown);

    await changeTeam(page, { roleGone: first.role.id });
    await drawn(page);
    expect(await layout(page)).toEqual(grown);
    await changeTeam(page, { terminalGone: first.terminal.id });
    await expect(row(page, first)).toContainText(words.removed);
    await expect(row(page, first)).toBeDisabled();
    await drawn(page);
    expect(await layout(page)).toEqual(grown);
    // It goes when the page is left, not while it is looked at.
    await fold(page).click();
    await fold(page).click();
    await expect(row(page, first)).toContainText(words.removed);
    await page.getByRole("tab", { name: "Задачи", exact: true }).click();
    await page.getByRole("tab", { name: "Агенты", exact: true }).click();
    await expect(row(page, third)).toBeVisible();
    await expect(row(page, first)).toHaveCount(0);
  },
);

for (const width of [390, 800, 1200])
  test(
    `what a person reads below an open branch stays where it is while the branch grows, ${String(width)}`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "each width scrolls another element: the document, the pane, the tab's body",
      },
    },
    async ({ page }) => {
      const below = Array.from({ length: 14 }, (_, n) =>
        member(41 + n, `Роль ${String(n + 1)}`, "worker"),
      );
      await open(page, [pm, lead, maker(3), design, ...below], 600, width);
      // This WebKit keeps the place by itself, and not every one does: without its
      // help the list has to.
      await page.addStyleTag({
        content: "* { overflow-anchor: none !important }",
      });
      await fold(page).click();
      const read = below[4]!;
      await row(page, read).evaluate((each) =>
        each.scrollIntoView({ block: "start" }),
      );
      await drawn(page);
      const place = await inWindow(page, read);
      expect(await inWindow(page, design)).toBeLessThan(0);
      const from = await layout(page);
      for (const n of [4, 5]) {
        const next = maker(n);
        await changeTeam(page, { terminal: next.terminal });
        await changeTeam(page, { role: next.role });
        await expect(row(page, next)).toHaveCount(1);
        await drawn(page);
        expect(
          Math.abs((await inWindow(page, read)) - place),
          "the row being read has not moved in the window",
        ).toBeLessThanOrEqual(1);
      }
      expect((await layout(page)).length).toBe(from.length + 2);
    },
  );

test(
  "a change of one agent asks for no other agent's launch plan",
  { tag: "@chromium" },
  async ({ page }) => {
    const stopped = (each: Member): Member => ({
      ...each,
      terminal: ended(each, "exited"),
    });
    const [waits, changes] = [stopped(design), stopped(development)];
    const running = maker(3);
    await open(page, [pm, lead, running, waits, changes], 1400, 1200, [], {
      [waits.role.id]: planned,
      [changes.role.id]: planned,
    });
    const asked = async ({ role }: Member) =>
      (await planQuestions(page)).filter(({ role_id }) => role_id === role.id)
        .length;
    await expect.poll(() => asked(waits)).toBe(1);
    await expect.poll(() => asked(changes)).toBe(1);

    await publishTerminal(page, {
      ...running.terminal,
      agent: { ...running.terminal.agent!, state: "waiting_input" },
    });
    await expect(line(page)).toContainText(words.free(1));
    await publishTerminal(page, {
      ...changes.terminal,
      generation: changes.terminal.generation + 1,
    });
    await expect.poll(() => asked(changes)).toBe(2);
    await drawn(page);
    expect(await asked(waits)).toBe(1);
  },
);

test(
  "a link to an agent in a folded branch opens its branch",
  { tag: "@chromium" },
  async ({ page }) => {
    const first = maker(3);
    await open(page, [pm, lead, first]);
    await expect(row(page, first)).toHaveCount(0);
    await page.goto(
      `/?project=${teamId}&tab=agents&role=${encodeURIComponent(first.role.id)}`,
    );
    await expect(row(page, first)).toBeFocused();
    // The link opened it; the person's own choice is still folded.
    await page.reload();
    await expect(row(page, lead)).toBeVisible();
    await expect(row(page, first)).toHaveCount(0);
  },
);

test(
  "a role before its first start that a link opened in a folded branch stays in view when the pane clamps",
  {
    annotation: {
      type: "why-engines",
      description:
        "The browser clamps its own scroll during the temporary height change.",
    },
  },
  async ({ page }) => {
    const first = waiting(maker(9));
    // No account of its client is here, so its card stands in the row.
    const target: Member = {
      ...first,
      role: {
        ...first.role,
        client: "qwen_code",
        model: "qwen3-coder-plus",
      },
    };
    const others = [3, 4, 5, 6, 7, 8].map((n) => maker(n));
    await open(page, [pm, lead, ...others, target], 600, 800);
    await expect(fold(page)).toHaveAttribute("aria-expanded", "false");
    // The core still looks for the account, so the rows do not settle.
    await page.addInitScript(() => {
      const bridge = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke(command: string, args: unknown): Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const invoke = bridge.invoke.bind(bridge);
      bridge.invoke = (command, args) =>
        command === "core_send" &&
        new TextDecoder()
          .decode((args as Uint8Array).subarray(1))
          .includes('"account.resolve"')
          ? Promise.resolve(null)
          : invoke(command, args);
    });
    await page.goto(
      `/?project=${teamId}&tab=agents&role=${encodeURIComponent(target.role.id)}`,
    );
    await page.addStyleTag({
      content: "* { overflow-anchor: none !important }",
    });
    const card = page.locator(
      `.roster-branch [data-role-key="${target.role.key}"] .saved-role-start`,
    );
    await expect(card).toBeFocused();
    await expect(card).toHaveAttribute("data-settling", "");
    await expect(fold(page)).toHaveAttribute("aria-expanded", "true");
    await expect(page.locator(".roster[data-keeping]")).toHaveCount(1);

    const clamp = await card.evaluate(async (element) => {
      await document.fonts.ready;
      const frame = () =>
        new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
      const pane = element.closest<HTMLElement>(".pane")!;
      const list = element.closest(".roster[data-keeping]")!;
      pane.scrollTop = pane.scrollHeight;
      await frame();
      await frame();
      const before = list.getBoundingClientRect().height;
      const from = pane.scrollTop;
      const children = element.querySelectorAll<HTMLElement>(":scope > *");
      // The contents go and come back in one task: no observer sees a new size.
      for (const child of children) child.style.display = "none";
      const clamped = pane.scrollTop;
      for (const child of children) child.style.removeProperty("display");
      return {
        before,
        after: list.getBoundingClientRect().height,
        from,
        clamped,
        clipped:
          element.getBoundingClientRect().bottom -
          pane.getBoundingClientRect().bottom,
      };
    });
    expect(clamp.clamped).toBeLessThan(clamp.from);
    expect(clamp.after).toBe(clamp.before);
    expect(clamp.clipped).toBeGreaterThan(0);

    await expect(card).toBeFocused();
    await expect(fold(page)).toHaveAttribute("aria-expanded", "true");
    await expect(
      card,
      "the scroll clamp leaves the card of the branch in view",
    ).toBeInViewport({ ratio: 1 });
  },
);

test(
  "a press on who needs attention goes to that row and unfolds nothing",
  { tag: "@webkit" },
  async ({ page }) => {
    const lost = maker(5);
    const works = maker(3);
    await open(page, [
      pm,
      lead,
      works,
      maker(4),
      { ...lost, terminal: ended(lost, "lost") },
    ]);
    await expect(fold(page)).toHaveAttribute("aria-expanded", "false");
    await line(page)
      .getByRole("button", { name: words.attention(1) })
      .click();
    await expect(row(page, lost)).toBeFocused();
    await expect(row(page, lost)).toBeInViewport();
    await expect(fold(page)).toHaveAttribute("aria-expanded", "false");
    await expect(row(page, works)).toHaveCount(0);
  },
);

test(
  "the press goes on from a first start that was refused to the next that needs the person, and round again",
  { tag: "@webkit" },
  async ({ page }) => {
    const refused = waiting(maker(3));
    const lost = maker(5);
    const works = maker(4);
    await open(
      page,
      [pm, lead, refused, works, { ...lost, terminal: ended(lost, "lost") }],
      1400,
      1200,
      [],
      { [refused.role.id]: planned },
      undefined,
      ["package_unavailable"],
    );
    const asks = (count: number) =>
      line(page).getByRole("button", { name: words.attention(count) });
    const start = page.getByRole("button", {
      name: ru.team.roster.live.start(refused.role.title),
      exact: true,
    });
    // One that only waits for its start asks for nothing.
    await expect(asks(1)).toBeVisible();
    await expect(start).toHaveCount(0);
    await fold(page).click();
    await expect(start).toBeEnabled();
    await start.click();
    await expect(
      page.locator(".roster-branch").getByRole("alert"),
    ).toBeVisible();
    await fold(page).click();
    await expect(row(page, works)).toHaveCount(0);
    await expect(start).toBeVisible();
    for (const goal of [start, row(page, lost), start]) {
      await asks(2).click();
      await expect(goal).toBeFocused();
    }
    await expect(fold(page)).toHaveAttribute("aria-expanded", "false");
  },
);

test(
  "a role before its first start keeps the focus when the core sends it anew",
  { tag: "@webkit" },
  async ({ page }) => {
    const top = waiting(design);
    const nested = waiting(maker(3));
    await open(page, [pm, lead, nested, top], 1400, 1200, [], {
      [top.role.id]: planned,
      [nested.role.id]: planned,
    });
    await fold(page).click();
    const start = (title: string) =>
      page.getByRole("button", {
        name: ru.team.roster.live.start(title),
        exact: true,
      });
    for (const { role } of [top, nested]) {
      await expect(start(role.title)).toBeEnabled();
      await start(role.title).focus();
      const title = `${role.title}, новое имя`;
      await publishRole(page, { ...role, title });
      await expect(start(title)).toBeFocused();
    }
  },
);

test(
  "whoever needs the person stays in sight in a folded branch at every width, and nobody else does",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description: "a person reads it: WebKit only in the night run",
    },
  },
  async ({ page }) => {
    let age = 3;
    const agent = (
      title: string,
      change: (each: Member) => Partial<Common_Terminal> = () => ({}),
    ): Member => {
      const made = member(age++, title, "worker", byLead, "running");
      return { ...made, terminal: { ...made.terminal, ...change(made) } };
    };
    const inState =
      (state: "waiting_approval" | "at_limit") => (each: Member) =>
        ({ agent: { ...each.terminal.agent!, state } }) as const;
    const waits = (reason: "question" | "limit_reset") => (each: Member) => ({
      waits: { id: `wait-${each.terminal.id}`, reason, since: ago(2) },
    });
    const signIn = agent("Ждёт входа", (each) => ended(each, "exited"));
    // adehq starts both again by itself, and only of one it is known when.
    const someday = agent("Вернётся когда-то", (each) => ended(each, "exited"));
    const atTime = agent("Вернётся через час", (each) => ended(each, "exited"));
    // The same with a task of theirs that the stop left open.
    const heldNoTime = agent("Вернётся к задаче когда-то", (each) =>
      ended(each, "exited"),
    );
    const heldAtTime = agent("Вернётся к задаче через час", (each) =>
      ended(each, "exited"),
    );
    const holds = (
      each: Member,
      serial: number,
      goesOn = false,
    ): Common_TaskDetail => {
      const holder = { kind: "role", role_id: each.role.id } as const;
      const task = everythingWaits().waiting.tasks[0]!;
      const own = id(939, serial);
      return {
        ...task,
        id: own,
        key: `${task.key}${String(serial)}`,
        step: "worker",
        status: goesOn ? "waiting" : "working",
        holder: { holder, purpose: "work", assignment_id: id(938, serial) },
        assignments: [
          {
            id: id(938, serial),
            task_id: own,
            parent_id: null,
            holder,
            purpose: "work",
            attempt: 1,
            by: byLead,
            note: null,
            subject: null,
            continues: null,
            same_maker_id: null,
            state: "open",
            end: null,
            worker_ended: goesOn
              ? {
                  reason: "exited",
                  evidence: "process_exit",
                  at: ago(1),
                  goes_on: true,
                }
              : null,
            generations: [],
            started_at: ago(60),
          },
        ],
      };
    };
    const comesBackWhen = (
      own: Partial<Common_RoleRecovery>,
    ): Common_RoleRecovery => ({
      on_reboot: true,
      on_reset: true,
      on_crash: true,
      pm_role_id: null,
      authority: "ade",
      revision: 1,
      duty_role_id: null,
      state: "waiting",
      cause: "crash",
      attempts: 1,
      waiting: null,
      next_check_at: null,
      deadline_at: null,
      last: null,
      ...own,
    });
    const silent = agent("Не подтверждён у доставки", () => ({
      generation: unverified.generation,
    }));
    silent.role.control!.launch = unverified;
    const blind = agent("Без хуков у шлюза возвратов и чеков", (each) => ({
      agent: { ...each.terminal.agent!, notes: ["hooks_disabled"] },
    }));
    const needs = [
      signIn,
      someday,
      heldNoTime,
      silent,
      agent("Просит разрешения", inState("waiting_approval")),
      agent("У лимита", inState("at_limit")),
      agent("Задал вопрос", waits("question")),
      agent("Лимит обновился", waits("limit_reset")),
      agent("Пропал", (each) => ended(each, "lost")),
      agent("Не запустился", (each) => {
        const over = ended(each, "exited");
        return { ...over, exit: { ...over.exit!, reason: "spawn_failed" } };
      }),
      blind,
    ];
    const rest = [
      agent("Работает"),
      agent("Свободен", (each) => ({
        agent: {
          ...each.terminal.agent!,
          state: "waiting_input",
          idle_confirmed_at: ago(3),
        },
      })),
      agent("Закончил", (each) => ended(each, "exited")),
      atTime,
      heldAtTime,
      agent("Не слышит", () => ({ deaf: true })),
    ];
    await open(
      page,
      // By turns, so no place in the branch decides it.
      [pm, lead, ...rest.slice(0, 2), ...needs, ...rest.slice(2)],
      1400,
      390,
      [holds(heldNoTime, 1, true), holds(heldAtTime, 2, true), holds(blind, 3)],
      undefined,
      {
        [heldNoTime.role.id]: comesBackWhen({}),
        [heldAtTime.role.id]: comesBackWhen({ next_check_at: ago(-60) }),
        [signIn.role.id]: comesBackWhen({ waiting: "sign_in" }),
        [someday.role.id]: comesBackWhen({ waiting: "limit" }),
        [atTime.role.id]: comesBackWhen({
          waiting: "limit",
          next_check_at: ago(-60),
        }),
      },
    );
    await expect(line(page)).toContainText(words.attention(needs.length));
    for (const width of [390, 800, 1440]) {
      await page.setViewportSize({ width, height: 1400 });
      await expect(fold(page)).toHaveAttribute("aria-expanded", "false");
      for (const each of needs)
        await expect(
          row(page, each),
          `${each.role.title} at ${String(width)}`,
        ).toBeVisible();
      for (const each of rest)
        await expect(
          row(page, each),
          `${each.role.title} at ${String(width)}`,
        ).toHaveCount(0);
      // Where the state does not say it, the notice does. It is whole, and so
      // are the name's place and the badge, if the row shows one.
      for (const [each, notice] of [
        [silent, ".agent-row-launch"],
        [blind, ".hook-status-chip"],
      ] as const)
        expect(
          await cutOff(row(page, each), [
            notice,
            ".agent-row-name",
            ".role-set",
          ]),
          `${each.role.title} at ${String(width)}`,
        ).toEqual([]);
      // Whom the row calls the person to, to the last letter.
      expect(
        await row(page, silent)
          .locator(".agent-row-name-text")
          .evaluate((each) => each.scrollWidth - each.clientWidth),
        `the name at ${String(width)}`,
      ).toBeLessThanOrEqual(1);
    }
    // The row is one button: who hears it instead of seeing it hears the notice.
    await expect(row(page, silent)).toContainText(ru.control.role.unverified);
    await expect(row(page, silent)).toHaveAccessibleName(
      new RegExp(`^${silent.role.title} .*${ru.control.role.unverified}$`),
    );
  },
);

test(
  "at the smallest window the PM, the lead and the folded line are seen without scrolling",
  { tag: "@webkit" },
  async ({ page }) => {
    await open(page, [development, pm, lead, maker(3), maker(4)], 600, 800);
    for (const shown of [row(page, pm), row(page, lead), line(page)])
      await expect(shown).toBeInViewport({ ratio: 1 });
    const { bottom } = await line(page).evaluate((each) =>
      each.getBoundingClientRect().toJSON(),
    );
    // Two rows of 72 px and the line of 44 under a head of 371.
    expect(bottom).toBeLessThanOrEqual(590);
  },
);

test(
  "the state stands in one place: at the right edge of a card, under its column in the table",
  { tag: "@webkit" },
  async ({ page }) => {
    const nested = maker(3);
    await open(page, [pm, lead, nested], 900, 800);
    await fold(page).click();
    const side = (member: Member, edge: "left" | "right") =>
      row(page, member)
        .locator(".agent-state")
        .evaluate((each, edge) => each.getBoundingClientRect()[edge], edge);
    const apart = async (edge: "left" | "right") =>
      Math.abs((await side(lead, edge)) - (await side(nested, edge)));
    for (const width of [800, 1200]) {
      await page.setViewportSize({ width, height: 900 });
      await expect.poll(() => apart("right")).toBeLessThanOrEqual(1);
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    await expect(page.locator(".roster-columns")).toBeVisible();
    await expect.poll(() => apart("left")).toBeLessThanOrEqual(1);
  },
);

test(
  "a nested row leaves the folder out on a phone and has it under its column in the table",
  { tag: "@webkit" },
  async ({ page }) => {
    const long = "Исполнитель переноса расчёта комиссий платёжного шлюза";
    const nested = member(3, long, "worker", byLead, "running");
    nested.terminal.worktree_id = id(935, 1);
    nested.terminal.cwd = "/projects/.worktrees/payments/pay-8";
    await open(page, [pm, lead, nested], 844, 390);
    await fold(page).click();
    const shown = row(page, nested);
    const place = shown.locator(".agent-row-more > .agent-row-task");
    await expect(place).toBeHidden();
    for (const cell of [".agent-row-model", ".agent-row-account"])
      expect(
        await shown
          .locator(cell)
          .evaluate((each) => each.scrollWidth - each.clientWidth),
        cell,
      ).toBeLessThanOrEqual(0);
    const [whole, name, badge] = (await Promise.all(
      [shown, shown.locator(".agent-row-name"), shown.locator(".role-set")].map(
        (each) => each.boundingBox(),
      ),
    )) as { x: number; y: number; width: number; height: number }[];
    expect(
      name!.y + name!.height <= badge!.y + 1 ||
        name!.x + name!.width <= badge!.x + 1,
      "a long name and the badge do not overlap",
    ).toBe(true);
    for (const box of [name!, badge!]) {
      expect(box.x).toBeGreaterThanOrEqual(whole!.x);
      expect(box.y).toBeGreaterThanOrEqual(whole!.y);
      expect(box.x + box.width).toBeLessThanOrEqual(whole!.x + whole!.width);
      expect(box.y + box.height).toBeLessThanOrEqual(whole!.y + whole!.height);
    }
    const middle = (each: Element) => {
      const { top, height } = each.getBoundingClientRect();
      return top + height / 2;
    };
    const arrow = await shown.locator(".agent-row-open svg").evaluate(middle);
    expect(Math.abs(arrow - (await shown.evaluate(middle)))).toBeLessThan(2);

    await page.setViewportSize({ width: 1440, height: 900 });
    await expect(place).toHaveText("pay-8");
    await expect(shown.locator(".agent-row-name")).toHaveAttribute(
      "title",
      long,
    );
    const left = (each: Element) => each.getBoundingClientRect().left;
    const heading = page.locator(".roster-columns > *").getByText("Папка");
    expect(
      Math.abs((await place.evaluate(left)) - (await heading.evaluate(left))),
    ).toBeLessThanOrEqual(1);
    await shown.click();
    await expect(page.locator(".role-tab-title")).toContainText(long);
  },
);

test(
  "a nested row says why its agent stopped in place of the task's title",
  { tag: "@webkit" },
  async ({ page }) => {
    const over = maker(3);
    const stopped: Member = { ...over, terminal: ended(over, "exited") };
    const holder = { kind: "role", role_id: over.role.id } as const;
    const task: Common_TaskDetail = {
      ...everythingWaits().waiting.tasks[0]!,
      step: "worker",
      status: "waiting",
      holder: { holder, purpose: "work", assignment_id: id(938, 1) },
      assignments: [
        {
          id: id(938, 1),
          task_id: everythingWaits().waiting.tasks[0]!.id,
          parent_id: null,
          holder,
          purpose: "work",
          attempt: 1,
          by: byLead,
          note: null,
          subject: null,
          continues: null,
          same_maker_id: null,
          state: "open",
          end: null,
          worker_ended: {
            reason: "exited",
            evidence: "process_exit",
            at: ago(1),
          },
          generations: [],
          started_at: ago(60),
        },
      ],
    };
    const other = maker(4);
    const idle: Member = { ...other, terminal: ended(other, "exited") };
    await open(page, [pm, lead, stopped, idle], 900, 1200, [task]);
    await expect(line(page)).toContainText(words.attention(1));
    // A stop with a reason is in sight before anything is unfolded.
    await expect(row(page, stopped)).toBeVisible();
    await expect(row(page, idle)).toHaveCount(0);
    await fold(page).click();
    const shown = row(page, stopped);
    const reason = shown.locator(".roster-task-ended");
    const word = (member: Member) =>
      row(page, member).locator(".agent-state > span:last-child");
    const wide = (member: Member) =>
      word(member).evaluate((each) => each.getBoundingClientRect().width);
    for (const [width, most] of [
      [1200, 56],
      [390, 84],
    ] as const) {
      await page.setViewportSize({ width, height: 900 });
      await expect(shown.locator(".roster-task-key")).toHaveText(task.key);
      await expect(shown.locator(".roster-task-title")).toBeHidden();
      await expect(reason).toBeVisible();
      // Whole in the hint, and cut only where the row has no more room.
      const { title, text, cut, free } = await reason.evaluate((each) => {
        const note = each.closest(".agent-row-note")!.getBoundingClientRect();
        return {
          title: each.getAttribute("title"),
          text: each.textContent,
          cut: each.scrollWidth > each.clientWidth + 1,
          free: note.right - each.getBoundingClientRect().right,
        };
      });
      expect(title).toBe(text);
      expect(
        await shown.evaluate((each) =>
          (each.getAttribute("aria-describedby") ?? "")
            .split(" ")
            .map((id) => document.getElementById(id)?.textContent ?? "")
            .join(" "),
        ),
      ).toContain(text);
      if (cut) expect(free).toBeLessThanOrEqual(1);
      expect((await shown.boundingBox())!.height).toBeLessThanOrEqual(most);
      // On a phone the word gives its room to the reason, but not to a reader.
      if (width === 390) expect(await wide(stopped)).toBeLessThanOrEqual(1);
      else expect(await wide(stopped)).toBeGreaterThan(40);
      expect(await wide(idle)).toBeGreaterThan(40);
      await expect(shown).toHaveAccessibleDescription(/Остановлен/);
    }
  },
);

test(
  "a row names the folder only of an agent that works in another one",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description: "a person reads it: WebKit only in the night run",
    },
  },
  async ({ page }) => {
    const elsewhere = (member: Member): Member => ({
      ...member,
      terminal: {
        ...member.terminal,
        worktree_id: id(935, 1),
        cwd: "/projects/.worktrees/payments/pay-8",
      },
    });
    const [near, far] = [maker(3), elsewhere(maker(4))];
    const design = elsewhere(member(40, "Дизайн", "worker"));
    await open(page, [pm, lead, near, far, design]);
    await fold(page).click();
    for (const each of [far, design])
      await expect(row(page, each)).toContainText("pay-8");
    for (const each of [pm, lead, near])
      await expect(row(page, each)).not.toContainText("payments");
  },
);
