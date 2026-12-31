import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import { shot } from "./support/core-build";
import {
  addControlCore,
  controlRequests,
  teamId,
  teamProject,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

test.use({ trace: "retain-on-failure" });

type Branch = Result<"project.branches">["branches"][number];
const branch = (
  name: string,
  remote: string | null,
  on_disk = true,
  gone = false,
): Branch => ({
  name,
  remote,
  on_disk,
  gone,
  is_main: name === "main",
  last_commit_at: on_disk ? 1 : null,
});
const policy: Result<"task.policy.get">["policy"] = {
  prefix: "TEAM",
  target: { branch: "main", remote: "origin" },
  independence: "vendor",
  max_review_rounds: 2,
  handin: { pushed: false, ci: { mode: "none" } },
  ci: { mode: "none" },
  refuse_attribution: true,
  require_files_named: false,
};
const reviewSizes = [
  [390, 844],
  [800, 600],
  [1440, 900],
] as const;

async function expectThreeWholeOptions(list: Locator) {
  await expect
    .poll(() =>
      list.evaluate((element) => {
        const box = element.getBoundingClientRect();
        const top = Math.max(box.top, 0);
        const bottom = Math.min(box.bottom, window.innerHeight);
        return [...element.querySelectorAll('[role="option"]')].filter(
          (row) => {
            const bounds = row.getBoundingClientRect();
            return bounds.top >= top - 1 && bounds.bottom <= bottom + 1;
          },
        ).length;
      }),
    )
    .toBeGreaterThanOrEqual(3);
}

async function addReviewCatalogue(page: Page) {
  const long = `long/${"a-branch-name-".repeat(13)}end`;
  const now = Date.now();
  const { waiting, approvals } = nothingWaits();
  await addControlCore(page, {
    available: true,
    waiting,
    approvals,
    sessions: [],
    consents: [],
    branchPicker: {
      manualPrepare: true,
      reading: {
        revision: 3,
        cut: false,
        branches: [
          branch("main", null),
          branch("removed", "origin", true, true),
          branch(long, "gitlab"),
          branch("release", "origin"),
          ...Array.from({ length: 14 }, (_, index) =>
            branch(`topic-${String(index).padStart(3, "0")}`, "origin"),
          ),
          branch("release", "gitlab", false),
          branch("refused", "gitlab", false),
        ],
        remotes: [
          {
            name: "origin",
            asked_at: now,
            answered: true,
            checking: false,
            cut: false,
          },
          {
            name: "gitlab",
            asked_at: now,
            answered: true,
            checking: false,
            cut: false,
          },
          {
            name: "backup",
            asked_at: now,
            answered: true,
            checking: false,
            cut: false,
          },
          {
            name: "silent",
            asked_at: now,
            answered: false,
            checking: false,
            cut: false,
          },
        ],
      },
      policy: { ...policy, target: { branch: "removed", remote: "origin" } },
    },
  });
  return long;
}

async function settingsCatalogue(page: Page, width = 800, height = 600) {
  const long = await addReviewCatalogue(page);
  await page.setViewportSize({ width, height });
  await page.goto(`/?project=${teamId}&tab=settings`);
  return {
    long,
    picker: page.getByRole("combobox", { name: "Целевая ветка" }),
    list: targetList(page),
    search: branchSearch(page),
  };
}

async function openSettingsCatalogue(picker: Locator, search: Locator) {
  await picker.click();
  await expect(search).toBeInViewport();
  await expect(picker).toContainText("removed · origin");
}

test(
  "target search keeps keyboard focus and does not select an ambiguous name",
  {
    annotation: [
      {
        type: "why-engines",
        description:
          "The search focus and Enter handling exercise the popup keyboard routing in both engines.",
      },
    ],
  },
  async ({ page }) => {
    const { picker, list, search } = await settingsCatalogue(page);
    await expect(picker).toContainText("removed · origin");
    await picker.click();
    await picker.press("Tab");
    await expect(search).toBeFocused();
    await expect(list.getByRole("option").first()).toContainText("main");
    await expect(list.getByRole("option", { selected: true })).toContainText(
      "На origin этой ветки больше нет",
    );
    await search.fill("topic-013");
    await expect(list.getByRole("option", { name: /topic-013/ })).toBeVisible();
    await search.fill("release");
    await expect(
      list.getByRole("option", { name: /release.*origin/ }),
    ).toBeVisible();
    await expect(
      list.getByRole("option", { name: /release.*gitlab/ }),
    ).toBeVisible();
    await search.press("Enter");
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "project.branch.prepare",
      ),
    ).toHaveLength(0);
  },
);

for (const [width, height] of reviewSizes) {
  test(
    `target list and offline warning stay in view at ${String(width)}x${String(height)}`,
    {
      annotation: [
        {
          type: "why-engines",
          description:
            "Both engines render and scroll the same popup geometry.",
        },
        {
          type: "why-widths",
          description:
            "The phone sheet and desktop popup have different bounds. Compact desktop also checks field alignment and a partially visible row.",
        },
      ],
    },
    async ({ page }, info) => {
      const { long, picker, list, search } = await settingsCatalogue(
        page,
        width,
        height,
      );
      const frame = (name: string) =>
        shot(page, {
          path: info.outputPath(`${name}.png`),
          animations: "disabled",
        });
      const offline = page.getByText(
        /silent не ответил, показаны ветки с этого компьютера/,
      );
      const refused = list.getByRole("option", { name: /refused.*gitlab/ });
      await openSettingsCatalogue(picker, search);
      await expect(
        list.getByRole("option", { name: new RegExp(long) }),
      ).toBeInViewport({ ratio: 0.99 });
      await expectThreeWholeOptions(list);
      if (width !== 390) {
        const card = await page.locator(".merge-policy").boundingBox();
        const popup = await list.locator("..").boundingBox();
        expect(popup?.x).toBeGreaterThanOrEqual(card!.x);
        expect((popup?.x ?? 0) + (popup?.width ?? 0)).toBeLessThanOrEqual(
          card!.x + card!.width,
        );
        if (width === 800) {
          const field = await picker.boundingBox();
          expect(popup?.x).toBeCloseTo(field!.x, 0);
          await expect
            .poll(() =>
              list.evaluate((element) => {
                const { top, bottom } = element.getBoundingClientRect();
                return [...element.querySelectorAll('[role="option"]')].some(
                  (row) => {
                    const box = row.getBoundingClientRect();
                    return (
                      box.top >= top &&
                      box.top < bottom &&
                      box.bottom > bottom + 2
                    );
                  },
                );
              }),
            )
            .toBe(true);
        }
      }
      await frame(`branches-open-${String(width)}x${String(height)}`);

      await list.hover();
      const scrollBeforeWheel = await list.evaluate(
        (element) => element.scrollTop,
      );
      await page.mouse.wheel(0, 2_000);
      await expect
        .poll(() => list.evaluate((element) => element.scrollTop))
        .toBeGreaterThan(scrollBeforeWheel);
      await expect(offline).toBeInViewport();
      await expect(search).toBeInViewport();
      await expect(offline).toHaveText(
        "silent не ответил, показаны ветки с этого компьютера",
      );
      await expect(list.getByText(/silent: список на/)).toHaveCount(0);
      await frame(`branches-offline-${String(width)}x${String(height)}`);
      if (width === 390 || width === 800) {
        await picker.press("End");
        await picker.press("ArrowUp");
        await picker.press("ArrowDown");
        await expect(refused).toBeInViewport();
        await expect(refused).toHaveAttribute("data-active", "");
      }
    },
  );
}

test(
  "target stays saved when a remote branch fetch is refused",
  {
    annotation: [
      {
        type: "why-engines",
        description:
          "The case follows keyboard navigation and checks progress and refusal visibility after viewport changes in both engines.",
      },
      {
        type: "why-widths",
        description:
          "The existing progress and refusal visibility checks follow the same in-flight and failed request through phone, compact and wide viewports.",
      },
    ],
  },
  async ({ page }, info) => {
    const { picker, list, search } = await settingsCatalogue(page);
    await openSettingsCatalogue(picker, search);
    const frame = (name: string) =>
      shot(page, {
        path: info.outputPath(`${name}.png`),
        animations: "disabled",
      });
    const refused = list.getByRole("option", { name: /refused.*gitlab/ });
    await picker.press("End");
    await expect(refused).toBeInViewport();
    await refused.click();
    const working = page
      .getByRole("status")
      .filter({ hasText: "Загружаем ветку refused с gitlab" });
    const stateFrames = async (line: Locator, name: string) => {
      for (const [width, height] of reviewSizes) {
        await page.setViewportSize({ width, height });
        await line.scrollIntoViewIfNeeded();
        await expect(line).toBeInViewport();
        await frame(`${name}-${String(width)}x${String(height)}`);
      }
    };
    await stateFrames(working, "fetch-working");
    await page.evaluate(() => {
      const finish: unknown = Reflect.get(window, "ADE_BRANCH_FINISH");
      if (typeof finish === "function") finish();
    });
    const failure = page.getByRole("alert").filter({
      hasText: "Ветка refused не загружена: gitlab требует вход",
    });
    await expect(failure).toBeVisible();
    await expect(picker).toContainText("removed · origin");
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "task.policy.set",
      ),
    ).toHaveLength(0);
    await stateFrames(failure, "fetch-refused");
    await expect(working, "refusal clears fetch progress").toHaveCount(0);
    await expect(picker).not.toHaveAttribute("aria-disabled", "true");
    await page.setViewportSize({ width: 800, height: 600 });
    await openSettingsCatalogue(picker, search);
  },
);

test(
  "target saves the chosen remote branch after the fetch succeeds",
  {
    annotation: [
      {
        type: "why-engines",
        description:
          "The remote option is selected from the live search popup after opening it in both engines.",
      },
    ],
  },
  async ({ page }) => {
    const { picker, list, search } = await settingsCatalogue(page);
    await openSettingsCatalogue(picker, search);
    await search.fill("release");
    await list.getByRole("option", { name: /release.*gitlab/ }).click();
    await page.waitForFunction(() => {
      const finish: unknown = Reflect.get(window, "ADE_BRANCH_FINISH");
      return typeof finish === "function";
    });
    await page.evaluate(() => {
      const finish: unknown = Reflect.get(window, "ADE_BRANCH_FINISH");
      if (typeof finish === "function") finish();
    });
    await expect(picker).toContainText("release · gitlab");
    const writes = (await controlRequests(page)).filter(
      ({ op }) => op === "task.policy.set",
    );
    expect(writes).toHaveLength(1);
    expect(writes[0]?.args).toMatchObject({
      policy: { target: { branch: "release", remote: "gitlab" } },
    });
  },
);

test(
  "new worktree lists a project branch as its base",
  {
    annotation: [
      {
        type: "why-engines",
        description:
          "Both engines exercise the form layout and reveal the remote branch inside its popup.",
      },
    ],
  },
  async ({ page }) => {
    await addReviewCatalogue(page);
    await page.setViewportSize({ width: 800, height: 600 });
    await page.goto(`/?project=${teamId}&tab=worktree`);
    await page
      .getByRole("button", { name: "Новый worktree", exact: true })
      .click();
    await expect(
      page.getByRole("textbox", { name: "Новая ветка" }),
    ).toBeVisible();
    await page.getByRole("combobox", { name: "От ветки" }).click();
    await expect(
      page
        .getByRole("listbox", { name: "От ветки" })
        .getByRole("option", { name: /release.*origin/ }),
    ).toBeVisible();
  },
);

test(
  "strictness lists a project branch for an override",
  {
    annotation: [
      {
        type: "why-engines",
        description:
          "The branch option must be revealed inside the expanded Strictness section in both engines.",
      },
    ],
  },
  async ({ page }) => {
    await addReviewCatalogue(page);
    await page.setViewportSize({ width: 800, height: 600 });
    await page.goto(`/?project=${teamId}`);
    const strictness = page.getByRole("region", { name: "Строгость" });
    await strictness
      .getByRole("button", { name: "Строгость" })
      .click({ position: { x: 24, y: 24 } });
    await strictness
      .getByRole("button", { name: "+ Своя строгость для ветки" })
      .click();
    await strictness
      .getByRole("combobox", { name: "Ветка со своей строгостью" })
      .click();
    await expect(
      page
        .getByRole("listbox", { name: "Ветка со своей строгостью" })
        .getByRole("option", { name: /release.*origin/ }),
    ).toBeVisible();
  },
);

async function targetField(
  page: Page,
  reading: Result<"project.branches">,
  target = policy.target,
  manualRead = false,
) {
  const { waiting, approvals } = nothingWaits();
  await addControlCore(page, {
    available: true,
    waiting,
    approvals,
    sessions: [],
    consents: [],
    branchPicker: { reading, manualRead, policy: { ...policy, target } },
  });
  await page.goto(`/?project=${teamId}&tab=settings`);
  return page.getByRole("combobox", { name: "Целевая ветка" });
}

async function openTarget(
  page: Page,
  reading: Result<"project.branches">,
  target = policy.target,
) {
  const picker = await targetField(page, reading, target);
  await picker.click();
  return picker;
}

test(
  "the desktop branch menu uses the space above without scrolling the form",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    const picker = await targetField(
      page,
      {
        revision: 1,
        cut: false,
        branches: Array.from({ length: 12 }, (_, index) =>
          branch(index === 0 ? "main" : `topic-${String(index)}`, "origin"),
        ),
        remotes: [],
      },
      policy.target,
      true,
    );
    const policyBody = page.locator(".project-body");
    const scrollTop = () => policyBody.evaluate((body) => body.scrollTop);
    const leaveRoomBelow = async (control: Locator) => {
      await expect(control).toBeVisible();
      await control.evaluate((button) => {
        const body = button.closest(".project-body");
        const room = window.innerHeight - button.getBoundingClientRect().bottom;
        body?.scrollBy({ top: 207 - room, behavior: "instant" });
      });
      await expect(control).toBeInViewport({ ratio: 0.99 });
      const room = await control.evaluate(
        (button) => window.innerHeight - button.getBoundingClientRect().bottom,
      );
      expect(room).toBeGreaterThan(200);
      expect(room).toBeLessThan(215);
    };
    const list = page.getByRole("listbox", { name: "Целевая ветка" });
    const search = page.getByRole("searchbox", { name: "Поиск ветки" });
    const popupIsAbove = async () => {
      const field = await picker.boundingBox();
      const rows = await list.boundingBox();
      return !!field && !!rows && rows.y + rows.height <= field.y;
    };
    await leaveRoomBelow(picker);
    const before = await scrollTop();
    const cardFields = page.locator(".merge-policy").getByRole("combobox");
    const assertFieldAlignment = async () => {
      const bounds = await cardFields.evaluateAll((fields) =>
        fields.map((field) => {
          const { width, right } = field.getBoundingClientRect();
          return { width, right };
        }),
      );
      expect(bounds).toHaveLength(4);
      for (const field of bounds) {
        expect(field.width).toBeCloseTo(bounds[0]!.width, 0);
        expect(field.right).toBeCloseTo(bounds[0]!.right, 0);
      }
    };
    await assertFieldAlignment();
    await picker.click();
    await expect(search).toBeInViewport();
    expect(await scrollTop(), "opening leaves the form in place").toBe(before);
    await expect
      .poll(popupIsAbove, { message: "popup is above before the first answer" })
      .toBe(true);
    await expect(list.getByRole("option")).toHaveCount(1);
    await page.waitForFunction(
      () => typeof Reflect.get(window, "ADE_BRANCH_READ") === "function",
    );
    await page.evaluate(() => {
      const answer: unknown = Reflect.get(window, "ADE_BRANCH_READ");
      if (typeof answer === "function") answer();
    });
    await expect(list.getByRole("option")).toHaveCount(12);
    await expect(picker).toContainText("main · origin");
    await assertFieldAlignment();
    expect(await scrollTop(), "loading leaves the form in place").toBe(before);
    await expect
      .poll(popupIsAbove, { message: "popup takes the upper side" })
      .toBe(true);
    await expectThreeWholeOptions(list);
    expect(await scrollTop()).toBe(before);

    await page.setViewportSize({ width: 1400, height: 900 });
    await expect.poll(popupIsAbove).toBe(true);
    await expectThreeWholeOptions(list);
    await expect
      .poll(async () => {
        const field = await picker.boundingBox();
        const popupRight = await list.evaluate(
          (element) => element.parentElement?.getBoundingClientRect().right,
        );
        return popupRight !== undefined && field
          ? popupRight - (field.x + field.width)
          : Number.NaN;
      })
      .toBeCloseTo(0, 0);
    expect(await scrollTop()).toBe(before);
    await picker.press("Escape");

    const checks = page.getByRole("combobox", { name: "Какие проверки нужны" });
    await leaveRoomBelow(checks);
    const checksBefore = await scrollTop();
    await checks.click();
    const checksList = page.getByRole("listbox", {
      name: "Какие проверки нужны",
    });
    await expect(checksList).toBeInViewport();
    const checksField = await checks.boundingBox();
    const checkRows = await checksList.boundingBox();
    expect(checkRows?.y).toBeGreaterThanOrEqual(
      (checksField?.y ?? 0) + (checksField?.height ?? 0),
    );
    expect(await scrollTop()).toBe(checksBefore);
  },
);

const targetList = (page: Page) =>
  page.getByRole("listbox", { name: "Целевая ветка" });
const branchSearch = (page: Page) =>
  page.getByRole("searchbox", { name: "Поиск ветки" });

async function holdBranchRead(page: Page, key: string) {
  await page.evaluate((key) => {
    const hold = Reflect.get(window, "ADE_BRANCH_HOLD") as (
      key: string,
    ) => void;
    hold(key);
  }, key);
}

async function waitForBranchRead(page: Page, key: string) {
  await page.waitForFunction((key) => {
    const held = Reflect.get(window, "ADE_BRANCH_READ_HELD") as (
      key: string,
    ) => boolean;
    return held(key);
  }, key);
}

async function answerBranchRead(page: Page, key: string) {
  await page.evaluate(async (key) => {
    const answer = Reflect.get(window, "ADE_BRANCH_ANSWER_HELD") as (
      key: string,
    ) => void;
    answer(key);
    await new Promise<void>((resolve) =>
      requestAnimationFrame(() => resolve()),
    );
    await new Promise<void>((resolve) =>
      requestAnimationFrame(() => resolve()),
    );
  }, key);
}

test(
  "reopening after a completed search starts the phone list at its catalogue",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const picker = await openTarget(page, {
      revision: 1,
      cut: false,
      remotes: [],
      branches: [
        branch("main", "origin"),
        branch("earlier-branch", null),
        ...Array.from({ length: 20 }, (_, index) =>
          branch(`release-${String(index)}`, null),
        ),
        ...Array.from({ length: 200 }, (_, index) =>
          branch(`topic-${String(index)}`, null),
        ),
        branch("release-found-by-search", "origin"),
      ],
    });
    const list = targetList(page);
    const search = branchSearch(page);
    await expect(
      list.getByRole("option", { name: "earlier-branch" }),
    ).toBeInViewport();
    await holdBranchRead(page, "release");
    await search.fill("release");
    await waitForBranchRead(page, "release");
    await answerBranchRead(page, "release");
    await expect(
      list.getByRole("option", { name: /release-found-by-search/ }),
    ).toBeVisible();
    await expect(
      list.getByRole("option", { name: "earlier-branch" }),
    ).toHaveCount(0);
    await search.press("Escape");
    await holdBranchRead(page, "open");
    await picker.click();
    await waitForBranchRead(page, "open");
    await expect(search).toHaveValue("");
    await expect(
      list.getByRole("option", { name: "earlier-branch" }),
    ).toBeInViewport({ ratio: 0.99 });
    await answerBranchRead(page, "open");
    await expect(
      list.getByRole("option", { name: "earlier-branch" }),
    ).toBeInViewport({ ratio: 0.99 });
  },
);

test(
  "a search reply for old text does not replace the current rows",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    await openTarget(page, {
      revision: 1,
      cut: false,
      remotes: [],
      branches: [
        branch("main", "origin"),
        branch("release", null),
        ...Array.from({ length: 200 }, (_, index) =>
          branch(`topic-${String(index)}`, null),
        ),
        branch("stable", null),
      ],
    });
    const list = targetList(page);
    const search = branchSearch(page);
    const stable = list.getByRole("option", { name: "stable", exact: true });
    await expect(
      list.getByRole("option", { name: /main.*origin/ }),
    ).toBeVisible();
    await expect(stable).toHaveCount(0);
    await holdBranchRead(page, "release");
    await holdBranchRead(page, "stable");
    await search.fill("release");
    await waitForBranchRead(page, "release");
    await search.fill("stable");
    await waitForBranchRead(page, "stable");
    await answerBranchRead(page, "stable");
    await expect(stable).toBeVisible();
    await answerBranchRead(page, "release");
    await expect(
      stable,
      "late reply leaves the current result visible",
    ).toBeVisible();
    await expect(
      list.getByRole("option", { name: "release", exact: true }),
    ).toHaveCount(0);
  },
);

test(
  "the first typed letter sends a branch search",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    await openTarget(page, {
      revision: 1,
      cut: false,
      remotes: [],
      branches: [branch("main", "origin"), branch("release", null)],
    });
    await expect(
      targetList(page).getByRole("option", { name: "release" }),
    ).toBeVisible();
    const search = branchSearch(page);
    await search.focus();
    await search.press("r");
    await expect(search).toHaveValue("r");
    await expect
      .poll(async () =>
        (await controlRequests(page))
          .filter(
            ({ op, args }) => op === "project.branches" && args.search === "r",
          )
          .map(({ args }) => args.refresh),
      )
      .toEqual(["none"]);
  },
);

test(
  "the gone target notice survives a search reply and Escape",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    const picker = await openTarget(
      page,
      {
        revision: 1,
        cut: false,
        remotes: [],
        branches: [
          branch("removed", "origin", true, true),
          ...Array.from({ length: 199 }, (_, index) =>
            branch(`topic-${String(index)}`, null),
          ),
          branch("main-from-search", null),
        ],
      },
      { branch: "removed", remote: "origin" },
    );
    const notice = picker
      .locator("../..")
      .locator("p", { hasText: "На origin этой ветки больше нет" });
    await expect(notice).toBeVisible();
    const search = branchSearch(page);
    await search.fill("main");
    await expect(
      targetList(page).getByRole("option", { name: "main-from-search" }),
    ).toBeVisible();
    await expect(
      targetList(page).getByRole("option", { selected: true }),
    ).toHaveAttribute("title", "removed · origin");
    await search.press("Escape");
    await expect(notice).toBeVisible();
  },
);

test(
  "the branch list shows local rows before a remote update arrives",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    const local: Result<"project.branches"> = {
      revision: 1,
      cut: false,
      branches: [branch("main", null)],
      remotes: [
        {
          name: "origin",
          asked_at: 1,
          checking: true,
          cut: false,
          answered: null,
        },
      ],
    };
    await openTarget(page, local, { branch: "main", remote: null });
    const list = targetList(page);
    await expect(
      list.getByRole("option", { name: "main", exact: true }),
    ).toBeVisible();
    await expect
      .poll(async () =>
        (await controlRequests(page))
          .filter(({ op }) => op === "project.branches")
          .map(({ args }) => args.refresh),
      )
      .toEqual(["open"]);
    const remote = list.getByRole("option", { name: /remote-only.*origin/ });
    await expect(remote).toHaveCount(0);
    await page.evaluate(
      ({ reading, projectId }) => {
        const update = Reflect.get(window, "ADE_BRANCH_UPDATE") as (
          r: typeof reading,
          id: string,
        ) => void;
        update(reading, projectId);
      },
      {
        projectId: teamId,
        reading: {
          ...local,
          revision: 2,
          branches: [...local.branches, branch("remote-only", "origin", false)],
          remotes: [
            {
              name: "origin",
              asked_at: 1,
              checking: false,
              cut: false,
              answered: true,
            },
          ],
        },
      },
    );
    await expect(remote).toBeVisible();
    await expect(remote).toContainText("Загрузится при выборе");
    expect(
      (await controlRequests(page))
        .filter(({ op }) => op === "project.branches")
        .map(({ args }) => args.refresh),
    ).toEqual(["open", "none"]);
  },
);

test(
  "refresh keeps the focused search and remote warnings in the open list",
  {
    annotation: [
      {
        type: "why-engines",
        description:
          "WebKit and Chromium give pressed buttons different mouse focus.",
      },
    ],
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 800, height: 600 });
    const picker = await openTarget(page, {
      revision: 1,
      cut: false,
      branches: [
        branch("main", "origin"),
        ...Array.from({ length: 15 }, (_, index) =>
          branch(`topic-${String(index)}`, null),
        ),
      ],
      remotes: [
        {
          name: "silent",
          asked_at: 1,
          checking: false,
          cut: false,
          answered: false,
        },
        {
          name: "origin",
          asked_at: 1,
          checking: false,
          cut: true,
          answered: true,
        },
        {
          name: "backup",
          asked_at: 1,
          checking: false,
          cut: false,
          answered: false,
        },
      ],
    });
    const list = targetList(page);
    const search = branchSearch(page);
    const silent = page.getByText(
      "silent не ответил, показаны ветки с этого компьютера",
      { exact: true },
    );
    const partial = page.getByText("origin: получены не все ветки", {
      exact: true,
    });
    await expect(silent).toBeInViewport();
    await expect(partial).toBeInViewport();
    const overflow = list.getByText(
      "backup не ответил, показаны ветки с этого компьютера",
      { exact: true },
    );
    await expect(overflow).toBeVisible();
    await list.evaluate((element) => {
      element.scrollTop = 0;
    });
    await expect(overflow).toBeInViewport();
    expect((await overflow.boundingBox())!.y).toBeLessThan(
      (await list.getByRole("option").first().boundingBox())!.y,
    );
    await expect(silent).toBeInViewport();
    await expect(partial).toBeInViewport();
    await search.focus();
    await page.getByRole("button", { name: "Обновить", exact: true }).click();
    await expect(picker).toHaveAttribute("aria-expanded", "true");
    await expect(search).toBeFocused();
    await expect
      .poll(
        async () =>
          (await controlRequests(page)).filter(
            ({ op, args }) =>
              op === "project.branches" && args.refresh === "force",
          ).length,
      )
      .toBe(1);
    await list.hover();
    await expect(overflow).toBeInViewport();
    await page.mouse.wheel(0, 1_000);
    await expect
      .poll(() => list.evaluate((element) => element.scrollTop))
      .toBeGreaterThan(0);
    await expect(overflow).not.toBeInViewport();
    await expect(
      silent,
      "silent warning remains pinned after scrolling",
    ).toBeInViewport();
    await expect(partial).toBeInViewport();
    await search.fill("branch-that-does-not-exist");
    await search.press("Enter");
    await expect(
      page.getByText("Ветка не найдена", { exact: true }),
    ).toBeInViewport();
    await expect(silent).toBeInViewport();
    await expect(partial).toBeInViewport();
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "project.branch.prepare",
      ),
    ).toHaveLength(0);
  },
);

test(
  "long branch names retain distinct endings in phone rows and in the field",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const stem = `long/${"common-branch-name-".repeat(18)}`;
    const local = [`${stem}first-tail`, `${stem}second-tail`];
    const picker = await openTarget(page, {
      revision: 1,
      cut: false,
      remotes: [],
      branches: [
        branch("main", "origin"),
        ...local.map((name) => branch(name, null)),
      ],
    });
    const list = targetList(page);
    for (const name of local) {
      const row = list.getByRole("option", { name, exact: true });
      await expect(row).toHaveAttribute("title", name);
      const label = row.locator(".branch-label > [aria-hidden=true]");
      const ending = name.slice(stem.length);
      await expect(label).toHaveText(new RegExp(`…\\s*.+${ending}$`, "s"));
      expect((await label.textContent())?.split("\n")).toHaveLength(2);
    }
    for (const name of local) {
      await list.getByRole("option", { name, exact: true }).click();
      await expect
        .poll(
          async () =>
            (await controlRequests(page))
              .filter(({ op }) => op === "task.policy.set")
              .at(-1)?.args.policy,
        )
        .toMatchObject({ target: { branch: name, remote: null } });
      const label = picker.locator(".branch-label");
      await expect(label).toHaveAttribute("title", name);
      await expect(label.locator("[aria-hidden=true]")).toHaveText(
        new RegExp(`…[^\\n]+${name.slice(stem.length)}$`),
      );
      await picker.click();
    }
    const writes = (await controlRequests(page)).filter(
      ({ op }) => op === "task.policy.set",
    );
    expect(writes.map(({ args }) => args.policy)).toMatchObject(
      local.map((name) => ({ target: { branch: name, remote: null } })),
    );
  },
);

test(
  "a pushed hand-in offers remote targets only",
  {
    tag: ["@chromium", "@nightly-webkit"],
  },
  async ({ page }) => {
    const { waiting, approvals } = nothingWaits();
    await addControlCore(page, {
      available: true,
      waiting,
      approvals,
      sessions: [],
      consents: [],
      branchPicker: {
        reading: {
          revision: 1,
          cut: false,
          remotes: [],
          branches: [
            branch("main", "origin"),
            branch("only-here", null),
            branch("also-remote", "origin"),
          ],
        },
        policy: { ...policy, handin: { ...policy.handin, pushed: true } },
      },
    });
    await page.goto(`/?project=${teamId}&tab=settings`);
    await page.getByRole("combobox", { name: "Целевая ветка" }).click();
    const list = targetList(page);
    await expect(
      list.getByRole("option", { name: /also-remote.*origin/ }),
    ).toBeVisible();
    await expect(list.getByRole("option", { name: "only-here" })).toHaveCount(
      0,
    );
  },
);

async function addFormsCatalogue(page: Page) {
  const { waiting, approvals } = nothingWaits();
  await addControlCore(page, {
    available: true,
    waiting,
    approvals,
    sessions: [],
    consents: [],
    branchPicker: {
      reading: {
        revision: 1,
        cut: false,
        remotes: [],
        branches: [
          branch("main", null),
          branch("release", "origin"),
          branch("release", "gitlab"),
          ...Array.from({ length: 14 }, (_, index) =>
            branch(`topic-${String(index)}`, "origin"),
          ),
        ],
      },
      policy,
    },
  });
}

async function expectPopupInside(
  page: Page,
  field: Locator,
  list: Locator,
  width: number,
  height: number,
) {
  const headingSelector =
    width >= 1024 ? ".project-head" : ".project-head-main";
  let geometry: unknown;
  await expect
    .poll(async () => {
      const box = await list.locator("..").boundingBox();
      const row = await field.evaluate((element) => {
        const rect = element
          .closest(".settings-row, .core-form")
          ?.getBoundingClientRect();
        return rect && { left: rect.left, right: rect.right };
      });
      // On a phone the list is a sheet over the whole page.
      const heading =
        width === 390
          ? null
          : await page.locator(headingSelector).boundingBox();
      geometry = { width, box, heading, row };
      if (!box || (width !== 390 && !row)) return false;
      const left = width !== 390 && row ? Math.max(0, row.left) : 0;
      const right = width !== 390 && row ? Math.min(width, row.right) : width;
      return (
        box.x >= left - 1 &&
        box.y >= 0 &&
        (width === 390 ||
          (!!heading && box.y >= heading.y + heading.height - 1)) &&
        box.x + box.width <= right + 1 &&
        (width === 390 || box.width <= 28 * 16 + 1) &&
        box.y + box.height <= height + 1
      );
    })
    .toBe(true)
    .catch((error: unknown) => {
      console.error("Branch picker geometry", geometry);
      throw error;
    });
}
test(
  "new worktree keeps the branch picker in bounds and sends the prepared ref",
  {
    annotation: [
      {
        type: "why-widths",
        description:
          "The phone sheet has different bounds from the compact and wider desktop popups.",
      },
      {
        type: "why-engines",
        description:
          "Chromium and WebKit lay out the shared popup differently when it takes its width from the form.",
      },
    ],
  },
  async ({ page }, info) => {
    await addFormsCatalogue(page);
    const frame = (name: string, width: number, height: number) =>
      shot(page, {
        path: info.outputPath(`${name}-${String(width)}x${String(height)}.png`),
        animations: "disabled",
      });
    for (const [width, height] of [
      [390, 844],
      [800, 600],
      [1024, 768],
    ] as const) {
      await page.setViewportSize({ width, height });
      await page.goto(`/?project=${teamId}&tab=worktree`);
      await page
        .getByRole("button", { name: "Новый worktree", exact: true })
        .click();
      const form = page.getByRole("form", { name: "Новый worktree" });
      const picker = form.getByRole("combobox", { name: "От ветки" });
      const list = form.getByRole("listbox", { name: "От ветки" });
      await picker.click();
      const release = list.getByRole("option", { name: /release.*gitlab/ });
      await expect(release).toBeVisible();
      await expectPopupInside(page, picker, list, width, height);
      if (width !== 1024) await frame("worktree-branches-open", width, height);
      if (width === 1024) {
        await release.click();
        await expect(picker).toContainText("release · gitlab");
        await form
          .getByRole("textbox", { name: "Папка задачи" })
          .fill("branch-picker");
        await form
          .getByRole("button", { name: "Создать", exact: true })
          .click();
        await expect
          .poll(
            async () =>
              (await controlRequests(page)).find(
                ({ op }) => op === "worktree.create",
              )?.args,
          )
          .toMatchObject({
            project_id: teamId,
            base: { ref: "refs/remotes/gitlab/release" },
          });
      }
    }
  },
);

test(
  "strictness keeps the branch picker in bounds and can re-add an override",
  {
    annotation: [
      {
        type: "why-widths",
        description:
          "The phone sheet has different bounds from the compact and wider desktop popups.",
      },
      {
        type: "why-engines",
        description:
          "Chromium and WebKit lay out the shared popup differently when it takes its width from the form.",
      },
    ],
  },
  async ({ page }, info) => {
    await addFormsCatalogue(page);
    const frame = (name: string, width: number, height: number) =>
      shot(page, {
        path: info.outputPath(`${name}-${String(width)}x${String(height)}.png`),
        animations: "disabled",
      });
    for (const [width, height] of [
      [390, 844],
      [800, 600],
      [1024, 768],
    ] as const) {
      await page.setViewportSize({ width, height });
      await page.goto(`/?project=${teamId}`);
      const strictness = page.getByRole("region", { name: "Строгость" });
      await strictness
        .getByRole("button", { name: "Строгость" })
        .click({ position: { x: 24, y: 24 } });
      const start = strictness.getByRole("button", {
        name: "+ Своя строгость для ветки",
      });
      await start.click();
      const add = strictness.getByRole("combobox", {
        name: "Ветка со своей строгостью",
      });
      const branches = strictness.getByRole("listbox", {
        name: "Ветка со своей строгостью",
      });
      const pick = branches.getByRole("option", { name: /release.*gitlab/ });
      await add.click();
      await expect(pick).toBeVisible();
      await expectPopupInside(page, add, branches, width, height);
      if (width !== 1024)
        await frame("strictness-branches-open", width, height);
      if (width === 1024) {
        await pick.click();
        const step = strictness.getByRole("combobox", {
          name: "release",
          exact: true,
        });
        await step.click();
        await page.getByRole("option", { name: /^Быстро/ }).click();
        await expect
          .poll(
            async () =>
              (await controlRequests(page)).find(
                ({ op }) => op === "strictness.set",
              )?.args,
          )
          .toEqual({ project_id: teamId, branch: "release", step: "fast" });
        await step.click();
        await page.getByRole("option", { name: /^Как у проекта/ }).click();
        await expect(start).toBeFocused();
        await expect(step).toHaveCount(0);
        await expect(add).toHaveCount(0);
        await start.click();
        await expect(add).toBeFocused();
        await add.click();
        await pick.click();
        await expect(step).toBeVisible();
      }
    }
  },
);

test(
  "strictness opens the empty add field without selecting the first branch",
  {
    tag: "@webkit",
  },
  async ({ page }) => {
    const { waiting, approvals } = nothingWaits();
    await addControlCore(page, {
      available: true,
      waiting,
      approvals,
      sessions: [],
      consents: [],
      branchPicker: {
        reading: {
          revision: 1,
          cut: false,
          remotes: [],
          branches: [branch("main", null)],
        },
        policy,
      },
    });
    await page.setViewportSize({ width: 800, height: 600 });
    await page.goto(`/?project=${teamId}`);
    const region = page.getByRole("region", { name: "Строгость" });
    await region
      .getByRole("button", { name: "Строгость" })
      .click({ position: { x: 24, y: 24 } });
    const label = "Ветка со своей строгостью";
    const field = region.getByRole("combobox", { name: label });
    const list = region.getByRole("listbox", { name: label });
    const start = region.getByRole("button", {
      name: "+ Своя строгость для ветки",
    });
    await expect(field).toHaveCount(0);
    await start.press("Enter");
    await expect(field).toBeFocused();
    await expect(field.locator(".dropdown-value")).toHaveText("Выберите");
    await expect(field).toHaveAccessibleDescription(/ Выберите$/);
    await field.focus();
    await page.keyboard.down("Enter");
    await expect(list.getByRole("option", { name: "main" })).toBeVisible();
    await expect(field.locator(".dropdown-value")).toHaveText("Выберите");
    await expect(list.getByRole("option", { selected: true })).toHaveCount(0);
    await page.keyboard.down("Enter");
    await page.keyboard.up("Enter");
    await expect(field).toHaveAttribute("aria-expanded", "true");
    await expect(list.getByRole("option", { selected: true })).toHaveCount(0);
    await expect(list.getByRole("option", { name: "Выберите" })).toHaveCount(0);
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "project.branch.prepare",
      ),
    ).toHaveLength(0);
    await field.press("Escape");
    await expect(field).toHaveAttribute("aria-expanded", "false");
    await expect(field.locator(".dropdown-value")).toHaveText("Выберите");
    await field.press("Escape");
    await expect(field).toHaveCount(0);
    await expect(start).toBeFocused();
    await start.click();
    await region.getByRole("button", { name: "Отмена", exact: true }).click();
    await expect(field).toHaveCount(0);
    await expect(start).toBeFocused();
    await start.click();
    await field.press("Enter");
    await expect(list.getByRole("option", { name: "main" })).toBeVisible();
    await field.press("Enter");
    await expect(
      region.getByRole("combobox", { name: "main", exact: true }),
    ).toBeVisible();
  },
);

test(
  "new worktree without a default branch keeps its unpicked field empty",
  {
    tag: "@webkit",
  },
  async ({ page }) => {
    const { waiting, approvals } = nothingWaits();
    await addControlCore(page, {
      available: true,
      waiting: {
        ...waiting,
        projects: [{ ...teamProject, default_branch: null }],
      },
      approvals,
      sessions: [],
      consents: [],
      branchPicker: {
        reading: {
          revision: 1,
          cut: false,
          remotes: [],
          branches: [branch("available", null)],
        },
        policy,
      },
    });
    await page.setViewportSize({ width: 800, height: 600 });
    await page.goto(`/?project=${teamId}&tab=worktree`);
    await page
      .getByRole("button", { name: "Новый worktree", exact: true })
      .click();
    const form = page.getByRole("form", { name: "Новый worktree" });
    const field = form.getByRole("combobox", { name: "От ветки" });
    await expect(field.locator(".dropdown-value")).toHaveText("Выберите");
    await expect(field).toHaveAccessibleDescription("Выберите");
    await field.click();
    const list = form.getByRole("listbox", { name: "От ветки" });
    await expect(list.getByRole("option", { name: "available" })).toBeVisible();
    await expect(field.locator(".dropdown-value")).toHaveText("Выберите");
    await expect(list.getByRole("option", { selected: true })).toHaveCount(0);
    await page
      .getByRole("heading", { name: "Платёжный шлюз", exact: true })
      .click();
    await expect(field).toHaveAttribute("aria-expanded", "false");
    await expect(field.locator(".dropdown-value")).toHaveText("Выберите");
    await form
      .getByRole("textbox", { name: "Папка задачи" })
      .fill("branch-required");
    await form.getByRole("button", { name: "Создать", exact: true }).click();
    await expect(form.getByRole("alert")).toHaveText("Выберите ветку");
    await expect(field).toBeFocused();
  },
);

test(
  "new worktree uses the project branch before a choice is made",
  {
    tag: "@chromium",
  },
  async ({ page }) => {
    const { waiting, approvals } = nothingWaits();
    await addControlCore(page, {
      available: true,
      waiting: {
        ...waiting,
        projects: [{ ...teamProject, default_branch: "main" }],
      },
      approvals,
      sessions: [],
      consents: [],
      branchPicker: {
        reading: {
          revision: 1,
          cut: false,
          remotes: [],
          branches: [branch("main", null), branch("another", null)],
        },
        policy,
      },
    });
    await page.setViewportSize({ width: 800, height: 600 });
    await page.goto(`/?project=${teamId}&tab=worktree`);
    await page
      .getByRole("button", { name: "Новый worktree", exact: true })
      .click();
    const form = page.getByRole("form", { name: "Новый worktree" });
    const field = form.getByRole("combobox", { name: "От ветки" });
    await expect(field).toContainText("main");
    await expect(field).toHaveAttribute("aria-expanded", "false");
    await form
      .getByRole("textbox", { name: "Папка задачи" })
      .fill("default-base");
    await form.getByRole("button", { name: "Создать", exact: true }).click();
    await expect
      .poll(
        async () =>
          (await controlRequests(page)).find(
            ({ op }) => op === "worktree.create",
          )?.args,
      )
      .toMatchObject({ project_id: teamId, base: { ref: "main" } });
    await expect(form.getByRole("alert")).toHaveCount(0);

    await field.click();
    const list = form.getByRole("listbox", { name: "От ветки" });
    await expect(
      list.getByRole("option", { name: "main", selected: true }),
    ).toBeVisible();
    await expect(list.getByRole("option", { name: "another" })).toHaveAttribute(
      "aria-selected",
      "false",
    );
  },
);

test.describe("the branch list on a touch screen", () => {
  test.use({ hasTouch: true });

  test(
    "a finger scrolls the branch rows while search stays in view",
    {
      // CDP generates touch gestures in Chromium.
      tag: "@chromium",
      annotation: {
        type: "why-widths",
        description:
          "Touch scroll in the phone sheet and the compact desktop popup.",
      },
    },
    async ({ page }) => {
      const cdp = await page.context().newCDPSession(page);
      await page.setViewportSize({ width: 390, height: 844 });
      const picker = await openTarget(page, {
        revision: 0,
        branches: Array.from({ length: 20 }, (_, index) =>
          branch(`topic-${String(index).padStart(3, "0")}`, null),
        ),
        remotes: [],
        cut: false,
      });
      for (const [width, height] of reviewSizes.slice(0, 2)) {
        if (width === 800) {
          await picker.press("Escape");
          await page.setViewportSize({ width, height });
          await picker.click();
        }
        const list = page.getByRole("listbox", { name: "Целевая ветка" });
        const search = page.getByRole("searchbox", { name: "Поиск ветки" });
        const first = list.getByRole("option", { name: "topic-000" });
        await expect(first).toBeInViewport();
        const box = await list.boundingBox();
        if (!box) throw new Error("The branch list has no box");
        const x = Math.round(box.x + box.width / 2);
        const start = Math.round(box.y + 0.8 * box.height);
        const distance = Math.round(box.height * 0.65);
        await cdp.send("Input.dispatchTouchEvent", {
          type: "touchStart",
          touchPoints: [{ x, y: start }],
        });
        for (let step = 1; step <= 4; step++) {
          await cdp.send("Input.dispatchTouchEvent", {
            type: "touchMove",
            touchPoints: [{ x, y: start - Math.round((step / 4) * distance) }],
          });
        }
        await cdp.send("Input.dispatchTouchEvent", {
          type: "touchEnd",
          touchPoints: [],
        });
        await expect
          .poll(() => list.evaluate((element) => element.scrollTop))
          .toBeGreaterThan(0);
        await expect(search).toBeInViewport();
      }
    },
  );
});

test(
  "a deleted local target and a vanished local choice say branch not found",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await openTarget(
      page,
      {
        revision: 0,
        branches: [
          branch("main", null),
          branch("removed", null, false, true),
          branch("recently-deleted", null),
        ],
        remotes: [],
        cut: false,
      },
      { branch: "removed", remote: null },
    );
    const list = page.getByRole("listbox", { name: "Целевая ветка" });
    const saved = list.getByRole("option", { selected: true });
    await expect(saved).toContainText("Ветка не найдена");
    await expect(saved).toHaveAttribute("aria-disabled", "true");
    await list.getByRole("option", { name: "recently-deleted" }).click();
    await expect(
      page.getByRole("alert").filter({ hasText: "Ветка не найдена" }),
    ).toBeVisible();
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "task.policy.set",
      ),
    ).toHaveLength(0);
  },
);

test(
  "a branch response capped at two hundred points to search",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await openTarget(page, {
      revision: 0,
      branches: Array.from({ length: 205 }, (_, index) =>
        branch(`topic-${String(index).padStart(3, "0")}`, null),
      ),
      remotes: [],
      cut: true,
    });
    const note = page.getByText(
      "Показаны не все ветки. Найдите нужную поиском.",
    );
    await expect(note).toBeVisible();
    await page
      .getByRole("searchbox", { name: "Поиск ветки" })
      .fill("topic-204");
    await expect(page.getByRole("option", { name: "topic-204" })).toBeVisible();
    await expect(note).toHaveCount(0);
  },
);

test(
  "a partial remote answer names that remote without suggesting search",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    await openTarget(page, {
      revision: 0,
      branches: [branch("main", "origin"), branch("release", "gitlab")],
      remotes: [
        {
          name: "gitlab",
          asked_at: Date.now(),
          answered: true,
          checking: false,
          cut: false,
        },
        {
          name: "origin",
          asked_at: Date.now(),
          answered: true,
          checking: false,
          cut: true,
        },
      ],
      cut: false,
    });
    await expect(page.getByText("origin: получены не все ветки")).toBeVisible();
    await expect(
      page.getByText("Показаны не все ветки. Найдите нужную поиском."),
    ).toHaveCount(0);
    await expect(
      page.getByRole("option", { name: /release.*gitlab/ }),
    ).toBeVisible();
  },
);

test(
  "a core without project_branches keeps the target input",
  { tag: ["@chromium", "@nightly-webkit"] },
  async ({ page }) => {
    const { waiting, approvals } = nothingWaits();
    await addControlCore(page, {
      available: true,
      waiting,
      approvals,
      sessions: [],
      consents: [],
      branchPicker: {
        offered: false,
        reading: { revision: 0, branches: [], remotes: [], cut: false },
        policy,
      },
    });
    await page.goto(`/?project=${teamId}&tab=settings`);
    await expect(
      page.getByRole("textbox", { name: "Целевая ветка" }),
    ).toHaveValue("main");
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "project.branch.prepare",
      ),
    ).toHaveLength(0);
  },
);
