// ADE-851: the header and the projects list name the branch the project's folder
// is on, never the repository's default branch in its place. The core is the
// bridge of `control-core.ts`: no real core, repository, client or account. The
// frames at the other widths are for the PM.
import { expect, test, type TestInfo, type Page } from "@playwright/test";
import type { Common_Worktree } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  teamId,
  teamProject,
} from "./support/control-core";
import { addLateAnswers, publishEvent } from "./support/late-answer";

const project = { ...teamProject, default_branch: "production" };

const folder: Common_Worktree = {
  id: "01a254bc-f780-7006-8006-5eed00000851",
  project_id: teamId,
  path: project.path,
  canonical_path: project.canonical_path,
  location: "main",
  origin: "discovered",
  task: null,
  branch: "feat/x",
  head: "9a9b4721c3d5e7f9a1b3c5d7e9f1a3b5c7d9e1f3",
  base_commit: null,
  state: "ready",
  locked: null,
  prunable: null,
  path_issue: null,
  holders: [],
  created_at: ago(60),
  updated_at: ago(2),
};

async function frame(page: Page, info: TestInfo, name: string) {
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  await shot(page, {
    path: info.outputPath(`ade-851-${name}.png`),
    animations: "disabled",
  });
}

test(
  "the header and the list name the branch the folder is on",
  {
    tag: "@nightly-webkit",
    annotation: {
      type: "why-engines",
      description: "a person reads these words: WebKit runs it at night",
    },
  },
  async ({ page }, info) => {
    await page.setViewportSize({ width: 1440, height: 900 });
    await addLateAnswers(page);
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      terminals: [],
    });
    await page.goto(`/?project=${teamId}`);
    await expect(page.locator("[data-ui-ready]")).toBeVisible();

    let ev = 100;
    const publish = (name: string, data: object) =>
      publishEvent(page, name, ev++, data);
    const header = page.locator(".project-head-kind");
    const listed = page.locator(
      `.project-item[data-project-id="${teamId}"] .project-item-branch`,
    );
    // `toHaveText` also reads words that the card does not draw.
    const drawn = () =>
      listed.evaluate((words) => {
        const line = words.closest(".project-item-line")!;
        return {
          onCard:
            words.getClientRects().length > 0 &&
            words.getBoundingClientRect().bottom <=
              line.getBoundingClientRect().bottom + 0.5,
          whole: words.scrollWidth <= words.clientWidth,
        };
      });
    const whole = { onCard: true, whole: true };
    const shortened = { onCard: true, whole: false };
    // The list stands beside the page down to 800; on a phone it is behind
    // «Все проекты».
    const list = page.getByRole("list", { name: "Список проектов" });
    const back = page
      .getByRole("article")
      .getByRole("button", { name: "Все проекты", exact: true });
    /**
     * One state in the smallest window and on a phone, then back to 1440.
     * `card`: how the card draws its words, `null` where it has none.
     */
    const narrow = async (
      state: string,
      words: string,
      card: typeof whole | null = whole,
    ) => {
      const onCard = async () => {
        if (!card) return expect(listed).toBeHidden();
        await expect(listed).toBeVisible();
        await expect.poll(drawn).toEqual(card);
      };
      await page.setViewportSize({ width: 800, height: 600 });
      await expect(header).toContainText(words);
      await onCard();
      await frame(page, info, `${state}-800`);
      await page.setViewportSize({ width: 390, height: 844 });
      await expect(header).toContainText(words);
      await frame(page, info, `${state}-header-390`);
      await expect(list.or(back).first()).toBeVisible();
      if (!(await list.isVisible())) await back.click();
      await expect(list).toBeVisible();
      await onCard();
      await frame(page, info, `${state}-list-390`);
      // A press on the card, not the browser's back: a reload would lose the rows.
      await page.locator(`.project-item[data-project-id="${teamId}"]`).click();
      await page.setViewportSize({ width: 1440, height: 900 });
    };

    await publish("project.updated", { project });
    // The fake core sends a row for every project: without it the folder is not read.
    await publish("worktree.removed", {
      worktree_id: `01a254bc-f780-7851-8851-${teamId.slice(-12)}`,
    });
    await expect(header).toContainText("ветка не прочитана");
    await expect(listed).toHaveText("ветка не прочитана");
    await expect.poll(drawn).toEqual(whole);
    await frame(page, info, "unread-1440");
    await narrow("unread", "ветка не прочитана");

    await publish("worktree.added", { worktree: folder });
    await expect(header).toContainText("ветка feat/x");
    await expect(listed).toHaveText("feat/x");
    await expect(header).not.toContainText("production");

    // As the core publishes it after a `git switch` outside ADE.
    await publish("worktree.updated", {
      worktree: { ...folder, branch: "fix/y" },
    });
    await expect(header).toContainText("ветка fix/y");
    await expect(listed).toHaveText("fix/y");

    for (const [width, height] of [
      [1440, 900],
      [1200, 800],
      [1024, 768],
    ] as const) {
      await page.setViewportSize({ width, height });
      await frame(page, info, `branch-${String(width)}`);
    }
    await page.setViewportSize({ width: 1440, height: 900 });
    await narrow("branch", "ветка fix/y");

    // A name that a line of its own holds is drawn whole on the card.
    const middle = "feature/retry-after-timeout";
    await publish("worktree.updated", {
      worktree: { ...folder, branch: middle },
    });
    await expect(listed).toHaveText(middle);
    await expect.poll(drawn).toEqual(whole);
    await frame(page, info, "name-1440");

    // A longer one than the line is shortened there, and whole in its tooltip
    // and to a screen reader.
    const long =
      "feature/ABC-1234-retry-the-payment-after-a-timeout-of-the-gateway";
    await publish("worktree.updated", {
      worktree: { ...folder, branch: long },
    });
    await expect(listed).toHaveText(long);
    await expect(listed).toHaveAttribute("title", long);
    await expect.poll(drawn).toEqual(shortened);
    const card = page.locator(`.project-item[data-project-id="${teamId}"]`);
    expect(await card.ariaSnapshot()).toContain(long);
    await frame(page, info, "long-1440");
    await narrow("long", `ветка ${long}`, shortened);

    const detached = { ...folder, branch: null };
    await publish("worktree.updated", {
      worktree: { ...detached, head: null },
    });
    await expect(listed).toHaveText("отдельный коммит");
    await publish("worktree.updated", { worktree: detached });
    await expect(header).toContainText("отдельный коммит 9a9b472");
    // The card says it shorter than the header; its tooltip says it in full.
    await expect(listed).toHaveText("коммит 9a9b472");
    await expect(listed).toHaveAttribute("title", "отдельный коммит 9a9b472");
    await expect(page.locator(".project-head-kind")).toHaveAttribute(
      "title",
      /отдельный коммит 9a9b472$/,
    );
    await expect.poll(drawn).toEqual(whole);
    await frame(page, info, "detached-1440");
    await narrow("detached", "отдельный коммит 9a9b472");

    // From one detached commit to another.
    await publish("worktree.updated", {
      worktree: { ...detached, head: "1c2d3e4".padEnd(40, "0") },
    });
    await expect(header).toContainText("отдельный коммит 1c2d3e4");
    await expect(listed).toHaveText("коммит 1c2d3e4");

    await publish("project.updated", {
      project: { ...project, state: "missing" },
    });
    // «Папка не найдена» says it: no second sentence beside it.
    await expect(header).toContainText("Папка не найдена");
    await expect(header).not.toContainText("папки нет");
    await expect(listed).toBeHidden();
    await expect(card).toContainText("Папка не найдена");
    await expect(card).not.toContainText("папки нет");
    // Nor a « · » with nothing before it, seen or read.
    await expect(card.locator(".project-item-line")).toHaveText(
      "агент не запущен",
    );
    await frame(page, info, "gone-1440");
    await narrow("gone", "Папка не найдена", null);
    await expect(header).not.toContainText("папки нет");
  },
);
