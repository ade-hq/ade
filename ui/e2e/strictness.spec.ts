// ADE-694: the person sets how strictly agents work, for the project and for
// a branch (docs/contracts/strictness.md 4). A press on Draft lets agents
// lose data, so the warning has to be on the screen before it.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Common_ControlApproval,
  Common_StrictnessStep,
  Common_StrictnessValues,
  Common_TaskAssignment,
  Common_TaskCiChecks,
  Common_TaskDetail,
  Common_TaskStrictnessChoice,
  Common_strictness_get_result,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ago,
  ahead,
  agentRole,
  controlRequests,
  leadRole,
  nightAccount,
  publishTerminal,
  roles,
  singleId,
  teamId,
  terminals,
  workerRole,
} from "./support/control-core";
import {
  addSteps,
  changeAccounts,
  changeSteps,
  cutCore,
  everShown,
  failReads,
  putReviewTask,
  putTasks,
  roundGrants,
  stepsAsked,
  stepsSet,
  taskStepsSet,
} from "./support/strictness-core";
import { everythingWaits, nothingWaits } from "./support/waiting-core";

const by = { kind: "owner" } as const;
const usual: Common_strictness_get_result = {
  places: [
    {
      branch: null,
      strictness: { step: "usual", by: { kind: "core" }, at: ago(3 * 24 * 60) },
      one_maker: false,
    },
  ],
  makers: ["anthropic"],
};
const careful: Common_strictness_get_result = {
  places: [
    {
      branch: null,
      strictness: { step: "careful", by, at: ago(20) },
      one_maker: false,
    },
    {
      branch: "test-server",
      strictness: { step: "draft", by, at: ago(26 * 60) },
      one_maker: false,
    },
  ],
  makers: ["anthropic", "openai"],
  unread: [leadRole, workerRole],
};
/** The account of the second provider is gone, and the step stays. */
const lost: Common_strictness_get_result = {
  places: careful.places.map((place) =>
    place.branch === null ? { ...place, one_maker: true } : place,
  ),
  makers: ["anthropic"],
};

const warning = "Данные могут пропасть";

/** All of the element is in the window, and nothing lies over it. */
const onTop = (element: Locator) =>
  element.evaluate((own) => {
    const { left, right, top, bottom, width, height } =
      own.getBoundingClientRect();
    const [x, y] = [left + width / 2, top + height / 2];
    return [
      [x, y],
      [left + 2, y],
      [right - 2, y],
      [x, top + 2],
      [x, bottom - 2],
    ].every(([x = 0, y = 0]) => own.contains(document.elementFromPoint(x, y)));
  });

const noSideScroll = (page: Page, width: number) =>
  page
    .evaluate(() => document.documentElement.scrollWidth)
    .then((scroll) => expect(scroll).toBeLessThanOrEqual(width));

/** The page of a project on a core that has these steps. */
async function open(
  page: Page,
  read: Common_strictness_get_result,
  project = teamId,
  ofRoles = roles,
) {
  await addSteps(page, read, ["main", "test-server"]);
  const { waiting, approvals } = nothingWaits();
  await addControlCore(page, {
    available: true,
    waiting,
    approvals,
    roles: ofRoles,
    sessions: [],
    consents: [],
    ci: { state: "connect_github" },
  });
  await page.goto(`/?project=${project}`);
  const row = page.getByRole("region", { name: "Строгость" });
  const name = project === singleId ? "Строгость" : "Строгость для всех веток";
  const list = page.getByRole("listbox", { name, exact: true });
  // By its beginning: a description names another step.
  const option = (name: string) => ({ name: new RegExp(`^${name}`) });
  return {
    row,
    steps: row.getByRole("combobox", { name, exact: true }),
    list,
    option,
    step: (name: string) => list.getByRole("option", option(name)),
    // At the icon: the list's button can stand over the middle of the row.
    toggle: () =>
      row
        .getByRole("button", { name: "Строгость", exact: true })
        .click({ position: { x: 24, y: 24 } }),
  };
}

for (const width of [390, 1440])
  test(
    `the strictness of a project and of a branch at ${String(width)}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "the list is a sheet from below on a phone; on a desktop it stands at its button and over the cards under the row",
      },
    },
    async ({ page }, info) => {
      const frame = (name: string) => ({
        path: info.outputPath(`${name}-${String(width)}.png`),
        animations: "disabled" as const,
      });
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const { row, steps, list, option, step, toggle } = await open(
        page,
        usual,
      );
      await expect(steps).toHaveText("Обычно");
      await expect(row).toContainText("так начинает каждый новый проект");
      await page.evaluate(() => document.fonts.ready);
      await shot(page, frame("closed"));

      // One provider: Careful cannot be pressed and says what it needs.
      await steps.click();
      await expect(list).toContainText(warning);
      await expect(step("Тщательно")).toContainText(
        "Нужен аккаунт другого поставщика",
      );
      await expect(step("Тщательно")).toHaveAttribute("aria-disabled", "true");
      await expect(step("Максимум")).toContainText(
        "Нужен аккаунт другого поставщика",
      );
      await expect(step("Максимум")).toHaveAttribute("aria-disabled", "true");
      expect(await onTop(list.getByText(warning))).toBe(true);
      expect(await onTop(step("Черновик"))).toBe(true);
      await noSideScroll(page, width);
      await shot(page, frame("list-one-provider"));
      await row.getByRole("link", { name: "Добавить аккаунт" }).last().click({
        trial: true,
      });
      await step("Черновик").click();
      await expect(steps).toHaveText("Черновик");
      await expect(row).toContainText("выбрали вы");

      // A branch that Git does not find is refused by its name.
      await toggle();
      const field = row.getByLabel("Ветка со своей строгостью");
      const all = row.getByRole("combobox", {
        name: "Строгость для всех веток",
        exact: true,
      });
      const start = row.getByRole("button", {
        name: "+ Своя строгость для ветки",
        exact: true,
      });
      await expect(all).toHaveText("Черновик");
      await expect(row).toContainText(
        "Перед слиянием adehq не требует проверки другим агентом и CI.",
      );
      await expect(field).toHaveCount(0);

      // The wide desktop case also supplies the PM's 1200 px frames.
      const frameWidth = width === 390 ? width : 1200;
      const capture = async (name: string) => {
        await noSideScroll(page, frameWidth);
        await shot(row, {
          path: info.outputPath(
            `strictness-${name}-ru-${String(frameWidth)}.png`,
          ),
          animations: "disabled",
        });
      };
      if (frameWidth !== width)
        await page.setViewportSize({ width: frameWidth, height: 900 });
      await capture("all-branches");
      await start.click();
      await expect(field).toBeFocused();
      await expect(field).toHaveAccessibleDescription(
        /ветка тестового сервера/,
      );
      await capture("add-branch");
      await field.fill("test-server");
      await field.press("Escape");
      await expect(field).toHaveCount(0);
      await expect(start).toBeFocused();
      await start.click();
      await expect(field).toHaveValue("");
      await row.getByRole("button", { name: "Отмена", exact: true }).click();
      await expect(field).toHaveCount(0);
      await expect(start).toBeFocused();
      expect(await stepsSet(page)).toEqual([{ step: "draft" }]);
      if (frameWidth !== width)
        await page.setViewportSize({ width, height: 900 });
      const add = row.getByRole("button", { name: "Добавить", exact: true });
      const choose = async (branch: string, name: string) => {
        await row.getByRole("combobox", { name: branch }).click();
        await page
          .getByRole("listbox")
          .getByRole("option", option(name))
          .click();
      };
      await start.click();
      await field.fill("tets-server");
      await add.click();
      await choose("tets-server", "Быстро");
      await expect(row.getByRole("alert")).toContainText(
        "Ветки «tets-server» в проекте нет. Проверьте имя.",
      );
      await noSideScroll(page, width);
      await shot(row, frame("no-such-branch"));
      await choose("tets-server", "Как у проекта");
      await expect(
        row.getByRole("combobox", { name: "tets-server" }),
      ).toHaveCount(0);

      await expect(start).toBeFocused();
      await start.click();
      await field.fill("test-server");
      await add.click();
      await choose("test-server", "Обычно");
      await expect(
        row.getByRole("combobox", { name: "test-server" }),
      ).toHaveText("Обычно");
      await choose("test-server", "Как у проекта");
      await expect(start).toBeFocused();
      await expect(all).toHaveText("Черновик");
      await expect(
        row.getByRole("combobox", { name: "test-server" }),
      ).toHaveCount(0);
      await expect(field).toHaveCount(0);
      expect(await stepsSet(page)).toEqual([
        { step: "draft" },
        { branch: "tets-server", step: "fast" },
        { branch: "test-server", step: "usual" },
        { branch: "test-server", step: null },
      ]);

      // Changed elsewhere: two providers, a branch, and two who have not heard.
      await changeSteps(page, teamId, careful);
      await expect(row).toContainText(
        "Лид, Разработчик 2 узнают о новой строгости, когда снова начнут работу.",
      );
      await expect(row).toContainText("CI не подключён");
      await expect(all).toHaveText("Тщательно");
      await expect(row).toContainText(
        "Нужна ли проверка другим агентом и CI, adehq сверяет перед слиянием.",
      );
      await expect(
        row.getByRole("combobox", { name: "test-server" }),
      ).toHaveText("Черновик");
      await noSideScroll(page, width);
      await shot(row, frame("open-branch-unread"));
      await toggle();
      await steps.click();
      await expect(step("Тщательно")).not.toHaveAttribute("aria-disabled");
      await expect(step("Максимум")).not.toHaveAttribute("aria-disabled");
      expect(await onTop(list.getByText(warning))).toBe(true);
      expect(await onTop(step("Черновик"))).toBe(true);
      await shot(page, frame("list-two-providers"));
      await steps.press("Escape");

      await steps.click();
      await shot(page, frame("list-careful"));
      await step("Максимум").click();
      await expect(steps).toHaveText("Максимум");
      await steps.click();
      await shot(page, frame("list-maximum"));
      await steps.press("Escape");

      // The second provider is gone: the closed row says so and has the way out.
      await changeSteps(page, teamId, lost);
      await expect(row).toContainText("Проверять некому");
      await noSideScroll(page, width);
      await shot(page, frame("provider-lost"));
      await row.getByRole("button", { name: "Поставить «Обычно»" }).click();
      await expect(steps).toHaveText("Обычно");
      await expect(row).not.toContainText("Проверять некому");
      expect((await stepsSet(page)).at(-1)).toEqual({ step: "usual" });

      // The header picker still sets the project step with the row open.
      await toggle();
      await all.click();
      await row
        .getByRole("listbox", { name: "Строгость для всех веток", exact: true })
        .getByRole("option", option("Быстро"))
        .click();
      await expect(steps).toHaveText("Быстро");
      await expect(row).toContainText(
        "Перед слиянием adehq проверяет, что работу посмотрел другой агент. CI не требуется.",
      );
      expect((await stepsSet(page)).at(-1)).toEqual({ step: "fast" });
      await expect(
        row.getByRole("combobox", { name: "test-server" }),
      ).toHaveText("Черновик");
      await row.getByRole("button", { name: "Убрать: test-server" }).click();
      await expect(start).toBeFocused();
      await expect(field).toHaveCount(0);
      expect((await stepsSet(page)).at(-1)).toEqual({
        branch: "test-server",
        step: null,
      });

      // Enter in the typed form names a branch without setting a step.
      await start.press("Enter");
      await field.fill("main");
      await field.press("Enter");
      const main = row.getByRole("combobox", { name: "main", exact: true });
      await expect(main).toBeFocused();
      await expect(field).toHaveCount(0);
      await row.getByRole("button", { name: "Убрать: main" }).click();
      await expect(main).toHaveCount(0);
      await expect(start).toBeFocused();
      expect((await stepsSet(page)).at(-1)).toEqual({
        branch: "test-server",
        step: null,
      });
    },
  );

for (const width of [390, 1440])
  test(`an extra review round is offered only when needed at ${String(width)}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
    const setup = nothingWaits();
    const fixture = everythingWaits().waiting.tasks[0]!;
    const opening = fixture.created_at;
    const task: Common_TaskDetail = {
      ...fixture,
      review: {
        opening,
        rounds_used: 2,
        max_rounds: 2,
        covers: false,
        verdict: "approve",
        accepted_by: null,
      },
    };
    setup.waiting.tasks = [task];
    await addSteps(page, careful, ["main"], {}, task);
    await addControlCore(page, {
      ...setup,
      available: true,
      roles,
      sessions: [],
      consents: [],
      ci: { state: "connect_github" },
    });
    await page.goto(`/?project=${teamId}&tab=tasks`);
    await page
      .getByRole("button", { name: `${task.key} ${task.title}`, exact: true })
      .click();
    const review = page.getByRole("region", { name: "Ревью", exact: true });
    const toggle = review.locator(".task-part-toggle");
    await expect(review).toBeVisible();
    if (width === 390) await expect(toggle).toBeVisible();
    if (
      (await toggle.count()) > 0 &&
      (await toggle.getAttribute("aria-expanded")) === "false"
    )
      await toggle.click();
    const allow = review.getByRole("button", {
      name: "Разрешить ещё один круг",
    });
    await expect(allow).toBeVisible();

    const running: Common_TaskAssignment = {
      id: "01a254bc-f780-7001-8001-00000000a110",
      task_id: task.id,
      parent_id: null,
      holder: { kind: "role", role_id: workerRole },
      purpose: "review",
      attempt: 1,
      by: { kind: "role", role_id: leadRole, generation: 1 },
      budget_round: 2,
      note: null,
      subject: { kind: "commit", base: "a".repeat(40), head: task.head! },
      continues: null,
      same_maker_id: null,
      state: "open",
      end: null,
      worker_ended: null,
      generations: [],
      started_at: task.updated_at,
    };
    const part: Common_TaskAssignment = {
      ...running,
      part: {
        id: "a",
        scope: "Форма",
        paths: ["form.ts"],
        position: 1,
        total: 2,
      },
      state: "ended",
      end: { reason: "reviewed", at: task.updated_at },
    };
    for (const state of [
      {
        ...task,
        review: {
          ...task.review!,
          covers: true,
          accepted_by: "review" as const,
        },
      },
      { ...task, assignments: [running] },
      {
        ...task,
        review: {
          ...task.review!,
          parts: { round: 2, declared: 2, submitted: 1, can_continue: true },
        },
        assignments: [part],
      },
    ]) {
      await putReviewTask(page, state);
      await expect(allow).toHaveCount(0);
      await putReviewTask(page, task);
      await expect(allow).toBeVisible();
    }
    await review.evaluate((element) =>
      element.scrollIntoView({ block: "start" }),
    );
    await page.evaluate(() => document.fonts.ready);
    await noSideScroll(page, width);
    await shot(page, {
      path: info.outputPath(`round-permission-before-${String(width)}.png`),
      animations: "disabled",
    });
    await allow.click();
    await expect(review.getByText("Ещё один круг разрешён.")).toBeVisible();
    await expect(allow).toHaveCount(0);
    expect(await roundGrants(page)).toEqual([
      { opening, rounds_used: 2, max_rounds: 2 },
    ]);
    await shot(page, {
      path: info.outputPath(`round-permission-after-${String(width)}.png`),
      animations: "disabled",
    });
  });

test(
  "the longest reviewer requirement fits the merge list at 390px",
  { tag: "@webkit" },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const setup = nothingWaits();
    const { waiting } = everythingWaits();
    const task = waiting.tasks[0]!;
    const check = waiting.checks[task.id]!;
    setup.waiting.tasks = [task];
    setup.waiting.checks[task.id] = check;
    check.ready = false;
    check.members[0]!.items.push({
      name: "review_independent",
      state: "fail",
      reason: "unknown_vendor",
      evidence: {},
    });
    await addControlCore(page, {
      ...setup,
      available: true,
      roles,
      sessions: [],
      consents: [],
      ci: { state: "connect_github" },
    });
    await page.goto(`/?project=${teamId}&tab=tasks`);
    await page
      .getByRole("button", { name: `${task.key} ${task.title}`, exact: true })
      .click();
    const merge = page.getByRole("region", { name: "Слияние", exact: true });
    const toggle = merge.locator(".task-part-toggle");
    await expect(toggle).toHaveAttribute("aria-expanded", "true");
    const line = merge.getByText(
      "поставщик ревьюера неизвестен, нужен известный и другой",
      { exact: true },
    );
    await expect(line).toBeVisible();
    await line.scrollIntoViewIfNeeded();
    await page.evaluate(() => document.fonts.ready);
    await expect
      .poll(() =>
        line.evaluate((element) => {
          const row = element.closest("li")!.getBoundingClientRect();
          const range = document.createRange();
          range.selectNodeContents(element);
          const lines = Array.from(range.getClientRects());
          return (
            lines.length > 0 &&
            lines.every(
              (box) =>
                box.left >= Math.max(row.left, 0) &&
                box.right <= Math.min(row.right, innerWidth) &&
                box.top >= Math.max(row.top, 0) &&
                box.bottom <= Math.min(row.bottom, innerHeight),
            )
          );
        }),
      )
      .toBe(true);
    await noSideScroll(page, 390);
    await shot(page, {
      path: info.outputPath("merge-reviewer-requirement-390.png"),
      animations: "disabled",
    });
  },
);

// Event: a person on a small laptop goes from Careful up to Fast or Draft by
// the arrow keys and presses Enter, and the warning stood above the list's
// visible part.
test(
  "in a low window the arrow keys bring the warning with Fast and with Draft",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 650 });
    const { steps, list, step } = await open(page, careful);
    await expect(steps).toHaveText("Тщательно");
    await page.evaluate(() => document.fonts.ready);
    await steps.click();
    await expect.poll(() => onTop(step("Тщательно"))).toBe(true);
    expect(await onTop(list.getByText(warning))).toBe(false);
    await steps.press("ArrowUp");
    for (const loose of ["Быстро", "Черновик"]) {
      await steps.press("ArrowUp");
      await expect(step(loose)).toHaveAttribute("data-active", "");
      expect(await onTop(list.getByText(warning))).toBe(true);
      expect(await onTop(step(loose))).toBe(true);
    }
  },
);

// Event: the step is changed from the phone, and the window's one reading of it
// fails. The old step would stand there with no word and no way to read again.
test(
  "a reading that fails over an older one says so, and not while the core is away",
  { tag: "@chromium" },
  async ({ page }) => {
    const { row, steps, toggle } = await open(page, usual);
    await expect(steps).toHaveText("Обычно");
    const failed = row.getByText("Не удалось прочитать строгость.");
    await failReads(page, true);
    await changeSteps(page, teamId, careful);
    await expect(failed).toBeVisible();
    await expect(steps).toHaveText("Обычно");
    await failReads(page, false);
    await row.getByRole("button", { name: "Повторить" }).click();
    await expect(steps).toHaveText("Тщательно");
    await expect(failed).toHaveCount(0);

    await failReads(page, true);
    await changeSteps(page, teamId, usual);
    await expect(failed).toBeVisible();
    await cutCore(page);
    await expect(failed).toHaveCount(0);
    await toggle();
    await expect(row).toContainText("Здесь то, что прочитано последним.");
    await expect(steps).toHaveText("Тщательно");
  },
);

test(
  "a project with one agent is told of no reviewer, and who tells its agent",
  { tag: "@webkit" },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 390, height: 844 });
    // Antigravity brings the one agent nothing before a new start.
    const { row, steps, list, step, toggle } = await open(
      page,
      { ...usual, unread: [agentRole] },
      singleId,
      roles.map((role) =>
        role.id === agentRole ? { ...role, client: "antigravity" } : role,
      ),
    );
    const tab = terminals.find(
      (terminal) => terminal.agent?.role_id === agentRole,
    );
    if (!tab?.agent)
      throw new Error("The single agent fixture needs a terminal.");
    await publishTerminal(page, {
      ...tab,
      agent: {
        ...tab.agent,
        client: "antigravity",
        session: { ...tab.agent.session, client: "antigravity" },
      },
    });
    await expect(steps).toHaveText("Обычно");
    await page.evaluate(() => document.fonts.ready);
    await steps.click();
    await expect(step("Быстро")).toContainText(
      "Агент сам открывает результат.",
    );
    await expect(list).not.toContainText("проверка другим агентом");
    expect(await onTop(list.getByText(warning))).toBe(true);
    await shot(page, {
      path: info.outputPath("list-one-agent-390.png"),
      animations: "disabled",
    });
    await steps.press("Escape");
    await toggle();
    await expect(row).toContainText(
      "В проекте с одним агентом слияния нет. Все правила строгости это указания агенту.",
    );
    await expect(row).toContainText(
      "Агент работает по прежней строгости. Перезапустите агента или напишите ему о новой.",
    );
    await noSideScroll(page, 390);
    await shot(row, {
      path: info.outputPath("open-one-agent-390.png"),
      animations: "disabled",
    });
  },
);

// Event: the page stands open in the window, and the account of the second
// provider is removed on the phone. The core names no project then.
test(
  "an account that goes while the page is open is said there",
  { tag: "@chromium" },
  async ({ page }) => {
    const { row, steps } = await open(page, careful);
    await expect(steps).toHaveText("Тщательно");
    await expect(row).not.toContainText("Проверять некому");
    await changeAccounts(
      page,
      { name: "account.removed", data: { account_id: nightAccount } },
      { [teamId]: lost },
    );
    await expect(row).toContainText("Проверять некому");
    await expect(row).toContainText("нужен второй поставщик");
  },
);

// Event: the same in a project with one agent, where nothing is reviewed or
// merged, so nothing has stopped.
test(
  "a project with one agent is not told that nobody can review",
  { tag: "@chromium" },
  async ({ page }) => {
    const { row, steps, toggle } = await open(page, lost, singleId);
    await expect(steps).toHaveText("Тщательно");
    await expect(
      row.getByRole("button", { name: "Строгость", exact: true }),
    ).toHaveAccessibleDescription(/^выбрали вы /);
    await expect(row).not.toContainText("Проверять некому");
    await expect(row).not.toContainText("нужен второй поставщик");

    await toggle();
    await expect(
      row.getByRole("combobox", { name: "test-server", exact: true }),
    ).toHaveText("Черновик");
  },
);

/** The second provider is gone, and the project has these branches too. */
const lostWith = (
  branches: Record<string, boolean>,
): Common_strictness_get_result => ({
  ...lost,
  places: [
    ...lost.places.filter((place) => place.branch === null),
    ...Object.entries(branches).map(([branch, one_maker]) => ({
      branch,
      strictness: { step: "careful" as const, by, at: ago(20) },
      one_maker,
    })),
  ],
});

// Event: branches with a step of their own were deleted after the last reading,
// so every press on them is refused.
test(
  "a deleted branch leaves the page without a word once the core has refused it",
  { tag: "@chromium" },
  async ({ page }) => {
    const { row, toggle, option } = await open(
      page,
      lostWith({ "old-server": true, "old-try": false }),
    );
    const setUsual = row.getByRole("button", { name: "Поставить «Обычно»" });
    await expect(setUsual).toHaveCount(2);
    const refused = await everShown(page, "» в проекте нет.");
    await setUsual.nth(1).click();
    await expect(setUsual).toHaveCount(1);
    await expect(row).not.toContainText("old-server");
    await expect(setUsual).toBeFocused();

    await setUsual.click();
    await expect(setUsual).toHaveCount(0);
    await expect(
      row.getByRole("button", { name: "Строгость", exact: true }),
    ).toBeFocused();

    await toggle();
    const listed = row.getByRole("combobox", { name: "old-try" });
    await listed.click();
    await page
      .getByRole("listbox")
      .getByRole("option", option("Обычно"))
      .click();
    await expect(listed).toHaveCount(0);
    await expect(
      row.getByRole("button", { name: "+ Своя строгость для ветки" }),
    ).toBeFocused();
    await expect(row.getByLabel("Ветка со своей строгостью")).toHaveCount(0);
    expect(await refused()).toBe(false);
  },
);

// Event: the same while the core cannot read the steps, so the line stays and
// the press needs its answer.
test(
  "the refusal of a deleted branch stands on the page while the steps cannot be read",
  { tag: "@chromium" },
  async ({ page }) => {
    const { row } = await open(page, lostWith({ "old-server": true }));
    const setUsual = row.getByRole("button", { name: "Поставить «Обычно»" });
    await expect(setUsual).toHaveCount(2);
    await failReads(page, true);
    await setUsual.nth(1).click();
    await expect(
      row.getByText("Не удалось прочитать строгость."),
    ).toBeVisible();
    await expect(setUsual.nth(1)).not.toHaveAttribute("aria-disabled");
    await expect(
      row.getByText("Ветки «old-server» в проекте нет.", { exact: true }),
    ).toBeVisible();
    await expect(setUsual).toHaveCount(2);

    await failReads(page, false);
    await row.getByRole("button", { name: "Повторить" }).click();
    await expect(setUsual).toHaveCount(1);
    await expect(row).not.toContainText("» в проекте нет.");
  },
);

test(
  "opening strictness without overrides keeps one project picker",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1200, height: 900 });
    const { row, toggle } = await open(page, usual);
    const pickers = row.getByRole("combobox");
    await expect(pickers).toHaveCount(1);

    await toggle();
    await expect(
      row.getByRole("button", { name: "Строгость", exact: true }),
    ).toHaveAttribute("aria-expanded", "true");
    await expect(pickers).toHaveCount(1);
    await expect(pickers).toHaveAccessibleName("Строгость для всех веток");
  },
);

// ADE-1130: a task has a step of its own (strictness.md 3 and 4).
const everyCheck: Common_TaskCiChecks = { mode: "all" };
const stepValues = {
  draft: { tests: "none", review: "none", rounds: 1, care: "go", ci: "skip" },
  fast: {
    tests: "none",
    review: "session",
    rounds: 1,
    care: "look",
    ci: "skip",
  },
  usual: {
    tests: "own_change",
    review: "session",
    rounds: 2,
    care: "ask",
    ci: "project",
  },
  careful: {
    tests: "own_change",
    review: "vendor",
    rounds: 2,
    care: "plan",
    ci: "all",
  },
  maximum: {
    tests: "first",
    review: "vendor",
    rounds: 4,
    care: "plan",
    ci: "all",
  },
} satisfies Record<string, Common_StrictnessValues>;
type Named = keyof typeof stepValues;

/** What a choice gives a task for `main`, which waits for every check. */
const choiceFor = (
  step: Named,
  more: Partial<Common_TaskStrictnessChoice> = {},
): Common_TaskStrictnessChoice => ({
  step,
  counts: step,
  source: "task",
  values: stepValues[step],
  rounds: stepValues[step].rounds,
  checks: everyCheck,
  ...more,
});

/**
 * PAY-7 is set to Fast in a project at Usual with models of one maker; PAY-8
 * goes by the project.
 */
const tasksWithSteps = (): [Common_TaskDetail, Common_TaskDetail] => {
  const [first, second] = everythingWaits().waiting.tasks;
  const at = ago(40);
  return [
    {
      ...first!,
      strictness: {
        step: "fast",
        source: "task",
        values: stepValues.fast,
        by,
        at,
      },
      destination_checks: everyCheck,
      strictness_picker: {
        destination: "main",
        choices: [
          {
            step: null,
            counts: "usual",
            source: "project",
            values: stepValues.usual,
            rounds: 2,
            checks: everyCheck,
          },
          choiceFor("draft", { destination_checks: everyCheck }),
          choiceFor("fast", { destination_checks: everyCheck }),
          choiceFor("usual"),
          choiceFor("careful", { unavailable: "one_maker" }),
          choiceFor("maximum", { unavailable: "one_maker" }),
        ],
      },
    },
    {
      ...second!,
      strictness: {
        step: "usual",
        source: "project",
        values: stepValues.usual,
        by: { kind: "core" },
        at: ago(3 * 24 * 60),
      },
    },
  ];
};

const taskSource = "Выбрано для этой задачи";
const stillChecked = "Для ветки main всё равно нужны проверки: CI.";
const noMaker =
  "Нужен аккаунт другого поставщика: код проверяет не та модель, что его писала.";

// Event: the person makes one small fix quick. The list must mark that task
// alone, and the page must say before the press that data may be lost and that
// `main` still waits for its checks.
for (const width of [390, 800, 1440])
  test(
    `the step of a task is read in the list and chosen on its page at ${String(width)}px`,
    {
      annotation: [
        {
          type: "why-widths",
          description:
            "the chip beside the status, the lines of the picker and the line about the branch wrap differently on a phone, a tablet and a desktop",
        },
        {
          type: "why-engines",
          description:
            "the window on Linux and the iPhone are WebKit, Windows and Android are Chromium, and the list that opens over the task page is placed by each engine itself",
        },
      ],
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const [task, other] = tasksWithSteps();
      const setup = nothingWaits();
      setup.waiting.tasks = [task, other];
      await addSteps(page, usual, ["main"], {}, task);
      await addControlCore(page, {
        ...setup,
        available: true,
        roles,
        sessions: [],
        consents: [],
        ci: { state: "connect_github" },
      });
      await page.goto(`/?project=${teamId}&tab=tasks`);
      const row = (of: Common_TaskDetail) =>
        page.getByRole("button", {
          name: `${of.key} ${of.title}`,
          exact: true,
        });
      await expect(row(other)).toBeVisible();

      // One chip: a task that goes by the project has none.
      const chip = page.locator(".board-step");
      await expect(chip).toHaveCount(1);
      await expect(chip).toHaveText("Быстро");
      await expect(chip).toHaveAttribute("title", taskSource);
      await page.evaluate(() => document.fonts.ready);
      await noSideScroll(page, width);
      await shot(page, {
        path: info.outputPath(`task-step-list-${String(width)}.png`),
        animations: "disabled",
      });

      await row(task).click();
      const part = page.getByRole("region", {
        name: "Строгость задачи",
        exact: true,
      });
      const toggle = part.locator(".task-part-toggle");
      await expect(part).toBeVisible();
      if (width === 390) await expect(toggle).toBeVisible();
      if (
        (await toggle.count()) > 0 &&
        (await toggle.getAttribute("aria-expanded")) === "false"
      )
        await toggle.click();
      // The page names the source in the words of the chip's hint.
      const now = part.locator(".task-strictness-now");
      await expect(now).toHaveText(`Быстро · ${taskSource}`);
      const branch = part.locator(".task-strictness-destination");
      await expect(branch).toHaveText(stillChecked);

      const name = "Строгость задачи";
      const steps = part.getByRole("combobox", { name, exact: true });
      await steps.click();
      const list = page.getByRole("listbox", { name, exact: true });
      const option = (name: string) =>
        list.getByRole("option", { name: new RegExp(`^${name}`) });
      await expect(list.getByRole("option")).toHaveCount(6);
      await expect(option("Как у проекта \\(Обычно\\)")).toBeVisible();
      // Each step says what it gives this task, from its settings.
      const ci = "Слияние ждёт CI.";
      for (const [step, line] of [
        ["Черновик", `Без тестов. Код никто не проверяет. ${ci}`],
        [
          "Быстро",
          `Без тестов. Код читает другой агент, один круг проверки. ${ci}`,
        ],
        [
          "Обычно",
          `Тесты к своей правке. Код читает другой агент, до 2 кругов проверки. ${ci}`,
        ],
        [
          "Тщательно",
          `Тесты к своей правке. Код проверяет модель другого поставщика, до 2 кругов проверки. ${ci}`,
        ],
        [
          "Максимум",
          `Сначала тест, потом код. Код проверяет модель другого поставщика, до 4 кругов проверки. ${ci}`,
        ],
      ] as const)
        await expect(option(step)).toContainText(line);
      // The warning stands over Draft and Fast and over nothing else.
      const loose = list
        .locator(".dropdown-group")
        .filter({ hasText: warning });
      await expect(loose).toHaveCount(1);
      await expect(loose.getByRole("option")).toHaveCount(2);
      await expect(loose.getByRole("option").nth(0)).toContainText("Черновик");
      await expect(loose.getByRole("option").nth(1)).toContainText("Быстро");
      // The project has models of one maker.
      for (const step of ["Тщательно", "Максимум"]) {
        await expect(option(step)).toHaveAttribute("aria-disabled", "true");
        await expect(option(step)).toContainText(noMaker);
      }
      for (const step of ["Черновик", "Быстро", "Обычно"])
        await expect(option(step)).not.toHaveAttribute("aria-disabled", "true");
      await page.evaluate(() => document.fonts.ready);
      await noSideScroll(page, width);
      await shot(page, {
        path: info.outputPath(`task-step-picker-${String(width)}.png`),
        animations: "disabled",
      });

      // Draft: the warning and the branch's checks are read before the press.
      await option("Черновик").click();
      const preview = part.locator(".task-strictness-preview");
      await expect(preview).toContainText(warning);
      await expect(preview).toContainText("Код никто не проверяет.");
      await expect(preview).toContainText(stillChecked);
      await preview.getByRole("button", { name: "Отмена" }).click();
      await expect(preview).toHaveCount(0);
      await expect(now).toHaveText(`Быстро · ${taskSource}`);
      expect(await taskStepsSet(page)).toEqual([]);

      // Usual asks for the checks itself, so the branch adds none.
      await steps.click();
      await option("Обычно").click();
      await expect(preview).toContainText("Тесты к своей правке.");
      await expect(preview).not.toContainText(warning);
      await expect(preview.locator(".task-strictness-destination")).toHaveCount(
        0,
      );
      await preview.getByRole("button", { name: "Применить" }).click();
      await expect(now).toHaveText(`Обычно · ${taskSource}`);
      await expect(branch).toHaveCount(0);
      expect(await taskStepsSet(page)).toEqual([
        { task_id: task.id, step: "usual" },
      ]);
      await noSideScroll(page, width);
    },
  );

// Event: in a project of one agent the person writes down a small fix and,
// before anybody has it, makes it quick on their phone. The step is the
// task's own, so it is chosen on the page and stands in the list without a
// holder. Then the same task is set from the window beside the phone, and the
// phone must show that word, not the one it applied itself. A step picked
// and not yet applied stays theirs when the core's word of the applied one
// comes.
for (const width of [390, 1440])
  test(
    `the step of a task that nobody holds yet is chosen on its page and stands in the list at ${String(width)}px`,
    {
      tag: "@chromium",
      annotation: [
        {
          type: "why-widths",
          description:
            "the part of the step is a line that opens in place on a phone and a block on a desktop, and the chip stands in the list with no state beside it at both",
        },
      ],
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const [held] = tasksWithSteps();
      const own = (step: Named) => ({
        strictness: {
          step,
          source: "task" as const,
          values: stepValues[step],
          by,
          at: ago(1),
        },
        ...(step === "draft" || step === "fast"
          ? { destination_checks: everyCheck }
          : {}),
      });
      const task: Common_TaskDetail = {
        ...held,
        // As the core makes a task where nobody can take it yet.
        step: "lead",
        status: "waiting",
        holder: null,
        head: null,
        ci: "none",
        strictness: {
          step: "usual",
          source: "project",
          values: stepValues.usual,
          by: { kind: "core" },
          at: ago(3 * 24 * 60),
        },
      };
      delete task.destination_checks;
      const setup = nothingWaits();
      setup.waiting.tasks = [task];
      await addSteps(page, usual, ["main"], {}, task);
      await addControlCore(page, {
        ...setup,
        available: true,
        roles,
        sessions: [],
        consents: [],
        ci: { state: "connect_github" },
      });
      await page.goto(`/?project=${teamId}&tab=tasks`);
      const row = page.getByRole("button", {
        name: `${task.key} ${task.title}`,
        exact: true,
      });
      await expect(row).toBeVisible();
      await putTasks(page, [task]);
      const chip = page.locator(".board-step");
      await expect(chip).toHaveCount(0);

      await row.click();
      const name = "Строгость задачи";
      const part = page.getByRole("region", { name, exact: true });
      const toggle = part.locator(".task-part-toggle");
      const opened = async () => {
        await expect(part).toBeVisible();
        if (width === 390) await expect(toggle).toBeVisible();
        if (
          (await toggle.count()) > 0 &&
          (await toggle.getAttribute("aria-expanded")) === "false"
        )
          await toggle.click();
      };
      await opened();
      const now = part.locator(".task-strictness-now");
      await expect(now).toHaveText("Обычно · От проекта");
      const steps = part.getByRole("combobox", { name, exact: true });
      const value = steps.locator(".dropdown-value");
      await expect(value).toHaveText("Как у проекта (Обычно)");
      const list = page.getByRole("listbox", { name, exact: true });
      const preview = part.locator(".task-strictness-preview");
      const choose = async (step: string) => {
        await steps.click();
        await list
          .getByRole("option", { name: new RegExp(`^${step}`) })
          .click();
        await preview.getByRole("button", { name: "Применить" }).click();
        await expect(preview).toHaveCount(0);
      };
      await page.evaluate(() => document.fonts.ready);
      await noSideScroll(page, width);
      await part.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`task-step-unheld-page-${String(width)}.png`),
        animations: "disabled",
      });
      await steps.click();
      await expect(list.getByRole("option")).toHaveCount(6);
      await page.keyboard.press("Escape");
      await expect(list).toBeHidden();

      await choose("Быстро");
      await expect(now).toHaveText(`Быстро · ${taskSource}`);
      await expect(value).toHaveText("Быстро");
      expect(await taskStepsSet(page)).toEqual([
        { task_id: task.id, step: "fast" },
      ]);

      // The window beside the phone sets Draft for the same task.
      await putReviewTask(page, { ...task, ...own("draft") });
      await expect(now).toHaveText(`Черновик · ${taskSource}`);
      await expect(value).toHaveText("Черновик");
      await expect(preview).toHaveCount(0);
      // Fast can be chosen again: it is no longer what the task has.
      await choose("Быстро");
      await expect(now).toHaveText(`Быстро · ${taskSource}`);
      await expect(value).toHaveText("Быстро");
      expect(await taskStepsSet(page)).toEqual([
        { task_id: task.id, step: "fast" },
        { task_id: task.id, step: "fast" },
      ]);

      // The person picks Draft without applying it. Another window sets Usual,
      // and Draft is still the person's choice in this picker.
      await steps.click();
      await list.getByRole("option", { name: /^Черновик/ }).click();
      await expect(preview).toContainText(warning);
      await putReviewTask(page, { ...task, ...own("usual") });
      await expect(now).toHaveText(`Обычно · ${taskSource}`);
      await expect(value).toHaveText("Черновик");
      await expect(preview).toContainText("Код никто не проверяет.");
      await preview.getByRole("button", { name: "Отмена" }).click();
      await expect(preview).toHaveCount(0);
      await expect(value).toHaveText("Обычно");
      expect(await taskStepsSet(page)).toHaveLength(2);

      // The list marks the task, though it has no state to name beside it yet.
      await page.locator(".team-back").click();
      await expect(row).toBeVisible();
      await expect(chip).toHaveCount(1);
      await expect(chip).toBeVisible();
      await expect(chip).toHaveText("Обычно");
      await expect(chip).toHaveAttribute("title", taskSource);
      await noSideScroll(page, width);
      await chip.scrollIntoViewIfNeeded();
      await shot(page, {
        path: info.outputPath(`task-step-unheld-list-${String(width)}.png`),
        animations: "disabled",
      });
    },
  );

/** The PM proposes this step for a task that is merged into `main`. */
const taskProposal = (
  serial: number,
  key: string,
  from: Common_StrictnessStep | null,
  step: Common_StrictnessStep | null,
  words: string,
): Common_ControlApproval => ({
  id: `01a254bc-f780-7005-8005-00000001130${String(serial)}`,
  project_id: teamId,
  requester: {
    kind: "role",
    role_id: "01a254bc-f780-7002-8002-000000001130",
    key: "pm",
    title: "PM",
  },
  op: "strictness.set",
  reasons: ["strictness"],
  subject: {
    terms: {
      strictness: {
        branch: "main",
        from,
        before: from ?? "usual",
        step,
        after: step ?? "usual",
        task: {
          task_id: `01a254bc-f780-7006-8006-00000001130${String(serial)}`,
          key,
          before_source: from ? "task" : "project",
          after_source: step ? "task" : "project",
          checks: everyCheck,
          ...(step === "fast" ? { destination_checks: everyCheck } : {}),
        },
      },
    },
    branch: "main",
    text: words,
    text_truncated: false,
  },
  state: "pending",
  created_at: ago(serial),
  expires_at: ahead(12 * 60 - serial),
  decided_at: null,
});

// Event: the PM proposes Careful for a task while the project has accounts of
// two makers. The person removes one of them while the card waits, so a yes
// would be refused, and later adds it again.
for (const width of [390, 800, 1440])
  test(
    `a step proposed for a task closes its yes while a second maker is missing at ${String(width)}px`,
    {
      annotation: [
        {
          type: "why-widths",
          description:
            "the task, the two steps with their sources, the checks that stay and the reason under them stand in columns that a phone, a tablet and a desktop wrap differently",
        },
        {
          type: "why-engines",
          description:
            "the window on Linux and the iPhone are WebKit, Windows and Android are Chromium, and each draws a closed button and the reason under it in its own way",
        },
      ],
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const quick = taskProposal(
        1,
        "PAY-7",
        null,
        "fast",
        "Срок карты правьте быстро, это одна строка.",
      );
      const strict = taskProposal(
        2,
        "PAY-8",
        null,
        "careful",
        "Журнал возвратов проверяйте как следует.",
      );
      const reset = taskProposal(
        3,
        "PAY-9",
        "careful",
        null,
        "Для выгрузки ничего отдельного, пусть будет как у проекта.",
      );
      await addSteps(page, careful, ["main"]);
      // A core that has a task's step to approve offers tasks.
      await addControlCore(page, {
        available: true,
        waiting: nothingWaits().waiting,
        approvals: [quick, strict, reset],
        roles,
        sessions: [],
        consents: [],
        ci: { state: "connect_github" },
      });
      await page.goto(`/?project=${teamId}`);
      const waiting = page.getByRole("region", { name: "Ждёт вас" });
      const card = ({ id }: Common_ControlApproval) =>
        waiting.locator(`[data-approval="${id}"]`);
      const shown = async (of: Common_ControlApproval) => {
        const row = card(of).locator(".approval-row");
        if ((await row.getAttribute("aria-expanded")) === "false")
          await row.click();
        return card(of);
      };
      const yes = (of: Common_ControlApproval) =>
        card(of).getByRole("button", { name: "Разрешить" });

      // The PM's card: the task, its step now and after, the checks that stay.
      const fast = await shown(quick);
      await expect(fast.locator(".approval-what")).toHaveText(
        `Строгость задачи PAY-7: Быстро · ${taskSource}`,
      );
      const facts = fast.locator(".approval-facts");
      await expect(facts).toContainText("Обычно · От проекта");
      await expect(facts).toContainText(`Быстро · ${taskSource}`);
      await expect(facts).toContainText("Останутся проверки");
      await expect(facts).toContainText("CI");
      await expect(fast).toContainText(warning);
      await expect(fast).toContainText(
        "Срок карты правьте быстро, это одна строка.",
      );
      await page.evaluate(() => document.fonts.ready);
      await noSideScroll(page, width);
      await shot(fast, {
        path: info.outputPath(`task-step-card-${String(width)}.png`),
        animations: "disabled",
      });

      // Two makers: every yes is open.
      const closed = await shown(strict);
      await shown(reset);
      await expect(closed.locator(".approval-what")).toHaveText(
        `Строгость задачи PAY-8: Тщательно · ${taskSource}`,
      );
      for (const asked of [quick, strict, reset])
        await expect(yes(asked)).toBeEnabled();
      await expect(closed).not.toContainText(noMaker);

      // The second maker leaves: the reason stands there without a press.
      await changeAccounts(
        page,
        { name: "account.removed", data: { account_id: nightAccount } },
        { [teamId]: lost },
      );
      await expect(closed).toContainText(noMaker);
      await expect(yes(strict)).toBeDisabled();
      await expect(
        closed.getByRole("button", { name: "Отклонить" }),
      ).toBeEnabled();
      // A step that asks for no second maker, and a step taken away, stay open.
      await expect(yes(quick)).toBeEnabled();
      await expect(yes(reset)).toBeEnabled();
      await expect(card(quick)).not.toContainText(noMaker);
      await expect(card(reset)).not.toContainText(noMaker);
      await noSideScroll(page, width);
      await shot(closed, {
        path: info.outputPath(`task-step-card-closed-${String(width)}.png`),
        animations: "disabled",
      });

      // It comes back, and the yes opens.
      const back = accounts.find(({ id }) => id === nightAccount)!;
      await changeAccounts(
        page,
        { name: "account.added", data: { account: back } },
        { [teamId]: careful },
      );
      await expect(yes(strict)).toBeEnabled();
      await expect(closed).not.toContainText(noMaker);
      expect(
        (await controlRequests(page)).filter(
          ({ op }) => op === "control.approval.decide",
        ),
      ).toEqual([]);
    },
  );

// Event: the person answers the PM's Careful for a task on the waiting list of
// all projects and has opened no project in this window, so nothing follows
// that project's tasks. The account of the second maker is removed on the
// phone, and later added again.
test(
  "a step proposed for a task closes its yes on the waiting list of all projects, where no project is open",
  { tag: "@chromium" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const strict = taskProposal(
      2,
      "PAY-8",
      null,
      "careful",
      "Журнал возвратов проверяйте как следует.",
    );
    await addSteps(page, careful, ["main"]);
    const { waiting } = nothingWaits();
    await addControlCore(page, {
      available: true,
      waiting,
      approvals: [strict],
      sessions: [],
      consents: [],
    });
    await page.goto("/?section=overview");
    const card = page
      .locator(".waiting-page")
      .locator(`[data-approval="${strict.id}"]`);
    // A proposed step stands open at once.
    const row = card.locator(".approval-row");
    if ((await row.getAttribute("aria-expanded")) === "false")
      await row.click();
    const yes = card.getByRole("button", { name: "Разрешить" });
    await expect(yes).toBeEnabled();
    await expect(card).not.toContainText(noMaker);
    // The card has read the steps while the project had two makers.
    await expect.poll(() => stepsAsked(page)).toContain(teamId);

    await changeAccounts(
      page,
      { name: "account.removed", data: { account_id: nightAccount } },
      { [teamId]: lost },
    );
    await expect(card).toContainText(noMaker);
    await expect(yes).toBeDisabled();
    await expect(card.getByRole("button", { name: "Отклонить" })).toBeEnabled();

    const back = accounts.find(({ id }) => id === nightAccount)!;
    await changeAccounts(
      page,
      { name: "account.added", data: { account: back } },
      { [teamId]: careful },
    );
    await expect(yes).toBeEnabled();
    await expect(card).not.toContainText(noMaker);
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "control.approval.decide",
      ),
    ).toEqual([]);
  },
);
