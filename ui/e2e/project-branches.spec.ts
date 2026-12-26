import { expect, test, type Page } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import { shot } from "./support/core-build";
import {
  addControlCore,
  controlRequests,
  teamId,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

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

test(
  "branch picker keeps the target through a refused fetch and saves the chosen remote",
  {
    tag: "@webkit",
    annotation: {
      type: "why-widths",
      description:
        "Behaviour is tested at 800x600. The same case captures the phone sheet and the wide desktop popup for the PM.",
    },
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
            branch("release", "origin"),
            branch("release", "gitlab", false),
            branch("refused", "gitlab", false),
            branch(long, "gitlab"),
            ...Array.from({ length: 14 }, (_, index) =>
              branch(`topic-${String(index).padStart(3, "0")}`, "origin"),
            ),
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
    await expect(picker).toContainText("removed · origin");
    await picker.click();
    await expect(list.getByRole("option").first()).toContainText("main");
    await expect(list.getByRole("option", { selected: true })).toContainText(
      "На origin этой ветки больше нет",
    );
    await expect(
      page.getByText(/silent не ответил, показаны ветки с этого компьютера/),
    ).toBeVisible();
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

    await search.fill("");
    for (const [width, height] of reviewSizes) {
      await page.setViewportSize({ width, height });
      await expect(
        list.getByRole("option", { name: new RegExp(long) }),
      ).toBeVisible();
      await frame(
        `branches-offline-and-gone-${String(width)}x${String(height)}`,
      );
    }
    await page.setViewportSize({ width: 800, height: 600 });
    await list.getByRole("option", { name: /refused.*gitlab/ }).click();
    await expect(
      page
        .getByRole("status")
        .filter({ hasText: "Загружаем ветку refused с gitlab" }),
    ).toBeVisible();
    for (const [width, height] of reviewSizes) {
      await page.setViewportSize({ width, height });
      await frame(`fetch-working-${String(width)}x${String(height)}`);
    }
    await page.evaluate(() => {
      const finish: unknown = Reflect.get(window, "ADE_BRANCH_FINISH");
      if (typeof finish === "function") finish();
    });
    await expect(
      page.getByRole("alert").filter({
        hasText: "Ветка refused не загружена: gitlab требует вход",
      }),
    ).toBeVisible();
    await expect(picker).toContainText("removed · origin");
    expect(
      (await controlRequests(page)).filter(
        ({ op }) => op === "task.policy.set",
      ),
    ).toHaveLength(0);
    for (const [width, height] of reviewSizes) {
      await page.setViewportSize({ width, height });
      await frame(`fetch-refused-${String(width)}x${String(height)}`);
    }

    await page.setViewportSize({ width: 800, height: 600 });
    await picker.click();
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

async function openTarget(
  page: Page,
  reading: Result<"project.branches">,
  target = policy.target,
) {
  const { waiting, approvals } = nothingWaits();
  await addControlCore(page, {
    available: true,
    waiting,
    approvals,
    sessions: [],
    consents: [],
    branchPicker: { reading, policy: { ...policy, target } },
  });
  await page.goto(`/?project=${teamId}&tab=settings`);
  const picker = page.getByRole("combobox", { name: "Целевая ветка" });
  await picker.click();
  return picker;
}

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
