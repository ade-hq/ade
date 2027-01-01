// ADE-694: the person sets how strictly agents work, for the project and for
// a branch (docs/contracts/strictness.md 4). A press on Draft lets agents
// lose data, so the warning has to be on the screen before it.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type {
  Common_TaskAssignment,
  Common_TaskDetail,
  Common_strictness_get_result,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  agentRole,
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
  roundGrants,
  stepsSet,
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
