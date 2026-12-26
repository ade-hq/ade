import { expect, test, type Locator, type Page } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import { shot } from "./support/core-build";
import {
  addControlCore,
  controlRequests,
  teamId,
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

test(
  "branch picker keeps the target through a refused fetch and saves the chosen remote",
  {
    annotation: [
      {
        type: "why-widths",
        description:
          "The phone sheet and compact desktop popup scroll in different viewport layouts. The desktop frame is for review.",
      },
      {
        type: "why-engines",
        description:
          "The same viewport must show three whole options in Chromium and WebKit, which render the popup's rows and scroll them differently.",
      },
    ],
  },
  async ({ page }, info) => {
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
    await page.setViewportSize({ width: 800, height: 600 });
    await page.goto(`/?project=${teamId}&tab=settings`);
    const picker = page.getByRole("combobox", { name: "Целевая ветка" });
    const list = page.getByRole("listbox", { name: "Целевая ветка" });
    const search = page.getByRole("searchbox", { name: "Поиск ветки" });
    const frame = (name: string) =>
      shot(page, {
        path: info.outputPath(`${name}.png`),
        animations: "disabled",
      });
    const openAt = async (width: number, height: number) => {
      if ((await picker.getAttribute("aria-expanded")) === "true")
        await picker.press("Escape");
      await page.setViewportSize({ width, height });
      await picker.click();
      await expect(search).toBeInViewport();
      await expect(picker).toContainText("removed · origin");
    };
    const offline = page.getByText(
      /silent не ответил, показаны ветки с этого компьютера/,
    );
    const refused = list.getByRole("option", { name: /refused.*gitlab/ });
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

    for (const [width, height] of reviewSizes) {
      await openAt(width, height);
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
        }
      }
      await frame(`branches-open-${String(width)}x${String(height)}`);

      await list.hover();
      await page.mouse.wheel(0, 2_000);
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
    }
    await openAt(800, 600);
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

    await page.setViewportSize({ width: 800, height: 600 });
    await openAt(800, 600);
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

    await page.goto(`/?project=${teamId}`);
    const strictness = page.getByRole("region", { name: "Строгость" });
    await strictness
      .getByRole("button", { name: "Строгость" })
      .click({ position: { x: 24, y: 24 } });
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
    const field = await picker.boundingBox();
    const popupRight = await list.evaluate(
      (element) => element.parentElement?.getBoundingClientRect().right,
    );
    expect(popupRight).toBeCloseTo((field?.x ?? 0) + (field?.width ?? 0), 0);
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
