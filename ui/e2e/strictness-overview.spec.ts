// ADE-740: the second provider of a project is gone, and its step asks for a
// review by one. «Обзор» of all projects says so among what waits for the
// person, with both ways out (docs/contracts/strictness.md 4).
import { expect, test, type Page } from "@playwright/test";
import type { Common_strictness_get_result } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  accounts,
  addControlCore,
  ago,
  nightAccount,
  publishTerminal,
  singleId,
  spareAccount,
  teamId,
  terminals,
} from "./support/control-core";
import {
  addSteps,
  changeAccounts,
  everShown,
  failReads,
  holdReads,
  putTasks,
  stepsAsked,
  stepsSet,
} from "./support/strictness-core";
import {
  everythingWaits,
  longProject,
  nothingWaits,
  storeId,
} from "./support/waiting-core";

const lostText =
  "Проверять некому: модели другого поставщика в проекте больше нет. Задачи не вливаются.";

/** What the refusal of a deleted branch says after its name. */
const noBranch = "» в проекте нет.";

/** A project at Careful, and the branches that have it too. */
const careful = (
  one_maker: boolean,
  ...branches: string[]
): Common_strictness_get_result => ({
  places: [null, ...branches].map((branch) => ({
    branch,
    strictness: { step: "careful", by: { kind: "owner" }, at: ago(300) },
    one_maker,
  })),
  makers: one_maker ? ["anthropic"] : ["anthropic", "openai"],
});

const [sample] = everythingWaits().waiting.tasks;
if (!sample) throw new Error("the fixture has no task");
const unfinished = { ...sample, step: "worker" as const };

async function open(
  page: Page,
  waiting: Partial<ReturnType<typeof nothingWaits>["waiting"]>,
  others: Record<string, Common_strictness_get_result>,
) {
  await addSteps(page, careful(false), ["main"], others);
  const setup = nothingWaits();
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    approvals: setup.approvals,
    waiting: { ...setup.waiting, ...waiting },
  });
  await page.goto("/?section=overview");
  await expect(page.locator("[data-ui-ready]")).toBeVisible();
  const list = page.getByRole("region", { name: /^Строгость/ });
  return {
    list,
    row: (id: string) => list.locator(`[data-waiting="${id}"]`),
    count: page.locator(
      ".workspace > .sections .section-count .visually-hidden",
    ),
  };
}

for (const width of [390, 1440])
  test(
    `a lost provider on the overview of all projects at ${String(width)}px`,
    {
      tag: "@webkit",
      annotation: {
        type: "why-widths",
        description:
          "a phone has the sentence, the project and both ways out on a narrow row, a desktop on a wide one",
      },
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const frame = (name: string) =>
        shot(page, {
          path: info.outputPath(`${name}-${String(width)}.png`),
          animations: "disabled",
        });
      // The team has an agent at work; the shop has only an unfinished task.
      const { list, row } = await open(
        page,
        {
          tasks: [{ ...unfinished, project_id: storeId, key: "STORE-3" }],
        },
        {
          [teamId]: careful(true, "test-server"),
          [storeId]: careful(true),
          [singleId]: careful(true),
        },
      );
      const team = row(teamId);
      await expect(team).toContainText(lostText);
      await expect(team).toContainText("Платёжный шлюз · Тщательно · и ещё 1");
      await expect(row(storeId)).toContainText(`${longProject} · Тщательно`);
      // Nobody reviews in a project with one agent, so its step is not read.
      await expect(list.locator("[data-waiting]")).toHaveCount(2);
      expect(await stepsAsked(page)).not.toContain(singleId);
      await page.evaluate(() => document.fonts.ready);
      await frame("closed");

      await team.getByRole("button", { name: lostText }).click();
      await expect(team).toContainText("Строгость проекта: Тщательно.");
      await expect(team).toContainText(
        "Строгость ветки «test-server»: Тщательно.",
      );
      await frame("opened");

      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);

      const usual = team.getByRole("button", { name: "Поставить «Обычно»" });
      await usual.first().click();
      await expect(usual).toHaveCount(1);
      expect(await stepsSet(page)).toEqual([{ step: "usual" }]);

      // An account of another provider ends the rest without a press here.
      const [any] = accounts;
      if (!any) throw new Error("the fixture has no account");
      await changeAccounts(
        page,
        {
          name: "account.added",
          data: {
            account: {
              ...any,
              id: spareAccount,
              client: "codex",
              sign_in: { ...any.sign_in, method: "chatgpt" },
            },
          },
        },
        { [teamId]: careful(false, "test-server") },
      );
      await expect(team).toHaveCount(0);
      await expect(row(storeId)).toBeVisible();
    },
  );

// Event: a person has old projects at Careful and removes an account. A row
// for each would stand there although nothing waits in them.
test(
  "a quiet project has no row, and it comes with an agent or an open task",
  { tag: "@chromium" },
  async ({ page }) => {
    const { list, row, count } = await open(
      page,
      { terminals: [] },
      { [teamId]: careful(false) },
    );
    await expect.poll(() => stepsAsked(page)).toContain(teamId);
    await changeAccounts(
      page,
      { name: "account.removed", data: { account_id: nightAccount } },
      { [teamId]: careful(true) },
    );
    const reads = () =>
      stepsAsked(page).then((ids) => ids.filter((id) => id === teamId).length);
    await expect.poll(reads).toBeGreaterThan(1);
    await expect(page.getByText("Ничего не ждёт")).toBeVisible();
    await expect(list).toHaveCount(0);
    await expect(count).toHaveCount(0);

    const agent = terminals.find(({ project_id }) => project_id === teamId);
    if (!agent?.agent) throw new Error("the fixture has no agent");
    await publishTerminal(page, agent);
    await expect(row(teamId)).toBeVisible();
    await expect(count).toHaveText("Ждёт вас: 1");
    await publishTerminal(page, {
      ...agent,
      state: "exited",
      agent: { ...agent.agent, state: "ended" },
    });
    await expect(list).toHaveCount(0);

    await putTasks(page, [unfinished]);
    await expect(row(teamId)).toBeVisible();
    await putTasks(page, [{ ...unfinished, state: "closed" }]);
    await expect(list).toHaveCount(0);

    await putTasks(page, [unfinished]);
    await expect(row(teamId)).toBeVisible();
    const { board } = unfinished;
    if (!board) throw new Error("the fixture's task has no board");
    await putTasks(page, [
      { ...unfinished, board: { ...board, archived_at: ago(0) } },
    ]);
    await expect(list).toHaveCount(0);
  },
);

// Event: the person presses twice, since the row still stands while the steps
// are read again.
test(
  "a second press sends nothing before the steps are read again",
  { tag: "@chromium" },
  async ({ page }) => {
    const { row } = await open(
      page,
      {},
      { [teamId]: careful(true, "test-server") },
    );
    const team = row(teamId);
    await team.getByRole("button", { name: lostText }).click();
    const usual = team.getByRole("button", { name: "Поставить «Обычно»" });
    await expect(usual).toHaveCount(2);
    // The projects are read one after another, so the held answers must be
    // none of the first ones.
    await expect
      .poll(() => stepsAsked(page))
      .toEqual(expect.arrayContaining([teamId, storeId]));
    const reads = () => stepsAsked(page).then((ids) => ids.length);
    const before = await reads();
    await holdReads(page, true);
    await usual.first().click();
    // The step is set by now: the page asks again only after that answer.
    await expect.poll(reads).toBe(before + 1);
    // Without Playwright's own wait for a button that is free.
    await usual.first().click({ force: true });
    await usual.nth(1).click({ force: true });
    await holdReads(page, false);
    await expect(usual).toHaveCount(1);
    expect(await stepsSet(page)).toEqual([{ step: "usual" }]);
    await expect(usual).not.toHaveAttribute("aria-disabled");
  },
);

// Event: branches with a step of their own were deleted after the last reading.
// The core refuses «Обычно» for each, and the row would never go.
test(
  "a deleted branch leaves the row without a word, and the last place takes the row with it",
  { tag: "@chromium" },
  async ({ page }) => {
    const { list, row, count } = await open(
      page,
      {},
      { [teamId]: careful(true, "test-server", "try") },
    );
    const team = row(teamId);
    await team.getByRole("button", { name: lostText }).click();
    const usual = team.getByRole("button", { name: "Поставить «Обычно»" });
    await expect(usual).toHaveCount(3);
    await expect(count).toHaveText("Ждёт вас: 1");
    const refused = await everShown(page, noBranch);

    await usual.nth(1).click();
    await expect(usual).toHaveCount(2);
    await expect(team).not.toContainText("test-server");
    await expect(usual.nth(1)).toBeFocused();

    await usual.first().click();
    await expect(usual).toHaveCount(1);
    await expect(usual).toBeFocused();

    await usual.click();
    await expect(list).toHaveCount(0);
    await expect(count).toHaveCount(0);
    await expect(page.locator("#section-title")).toBeFocused();
    expect(await refused()).toBe(false);
    expect(await stepsSet(page)).toEqual([
      { branch: "test-server", step: "usual" },
      { step: "usual" },
      { branch: "try", step: "usual" },
    ]);
  },
);

// Event: the same while the core cannot read the steps, so the line stays and
// the press needs its answer.
test(
  "the refusal of a deleted branch stands in the row while the steps cannot be read",
  { tag: "@chromium" },
  async ({ page }) => {
    const { row } = await open(
      page,
      {},
      { [teamId]: careful(true, "test-server") },
    );
    const team = row(teamId);
    await team.getByRole("button", { name: lostText }).click();
    const usual = team.getByRole("button", { name: "Поставить «Обычно»" });
    await expect(usual).toHaveCount(2);
    await failReads(page, true);
    await usual.nth(1).click();
    await expect(
      page.getByText("Не удалось прочитать строгость проекта"),
    ).toBeVisible();
    await expect(usual.nth(1)).not.toHaveAttribute("aria-disabled");
    await expect(
      team.getByText("Ветки «test-server» в проекте нет.", { exact: true }),
    ).toBeVisible();
    await expect(usual).toHaveCount(2);

    await failReads(page, false);
    await page.getByRole("button", { name: "Повторить" }).click();
    await expect(usual).toHaveCount(1);
    await expect(team).not.toContainText(noBranch);
  },
);
