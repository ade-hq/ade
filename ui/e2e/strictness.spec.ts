// ADE-694: the person sets how strictly agents work, for the project and for
// a branch (docs/contracts/strictness.md 4). A press on Draft lets agents
// lose data, so the warning has to be on the screen before it.
import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Common_strictness_get_result } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  leadRole,
  teamId,
  workerRole,
} from "./support/control-core";
import { addSteps, changeSteps, stepsSet } from "./support/strictness-core";
import { nothingWaits } from "./support/waiting-core";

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
      await addSteps(page, usual, ["main", "test-server"]);
      const { waiting, approvals } = nothingWaits();
      await addControlCore(page, {
        available: true,
        waiting,
        approvals,
        sessions: [],
        consents: [],
        ci: { state: "connect_github" },
      });
      await page.goto(`/?project=${teamId}`);
      const row = page.getByRole("region", { name: "Строгость" });
      const steps = row.getByRole("combobox", { name: "Строгость" });
      const list = page.getByRole("listbox", { name: "Строгость" });
      // By its beginning: a description names another step.
      const option = (name: string) => ({ name: new RegExp(`^${name}`) });
      const step = (name: string) => list.getByRole("option", option(name));
      // At the icon: the list's button can stand over the middle of the row.
      const toggle = () =>
        row
          .getByRole("button", { name: "Строгость" })
          .click({ position: { x: 24, y: 24 } });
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
      await expect(step("Максимум")).toContainText("Скоро");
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
      const add = row.getByRole("button", { name: "Добавить", exact: true });
      const choose = async (branch: string, name: string) => {
        await row.getByRole("combobox", { name: branch }).click();
        await page
          .getByRole("listbox")
          .getByRole("option", option(name))
          .click();
      };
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

      await field.fill("test-server");
      await add.click();
      await choose("test-server", "Обычно");
      await expect(
        row.getByRole("combobox", { name: "test-server" }),
      ).toHaveText("Обычно");
      await choose("test-server", "Как у проекта");
      await expect(row).toContainText("У всех веток строгость проекта.");
      expect(await stepsSet(page)).toEqual([
        { step: "draft" },
        { branch: "tets-server", step: "fast" },
        { branch: "test-server", step: "usual" },
        { branch: "test-server", step: null },
      ]);

      // Changed elsewhere: two providers, a branch, and two who have not heard.
      await changeSteps(page, teamId, careful);
      await expect(row).toContainText(
        "Ещё не знают о смене: Лид, Разработчик 2.",
      );
      await expect(row).toContainText("CI не подключён");
      await expect(
        row.getByRole("combobox", { name: "test-server" }),
      ).toHaveText("Черновик");
      await noSideScroll(page, width);
      await shot(row, frame("open-branch-unread"));
      await toggle();
      await steps.click();
      await expect(step("Тщательно")).not.toHaveAttribute("aria-disabled");
      expect(await onTop(list.getByText(warning))).toBe(true);
      expect(await onTop(step("Черновик"))).toBe(true);
      await shot(page, frame("list-two-providers"));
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
    },
  );
