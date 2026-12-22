// ADE-439: the CI card and tab head with the worst of the latest runs of each
// workflow, which the core marks, and say when a run was cancelled, started by
// hand or left out for its age. The team's Status page names the same run.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type { Projects_ci_run } from "../src/ipc/wire.generated";
import { addControlCore, ago, teamId } from "./support/control-core";
import { shot } from "./support/core-build";

const catalogs = { ru, en };
type Language = keyof typeof catalogs;

const day = 24 * 60;
const longName =
  "Nightly compatibility checks on every supported desktop platform";
const longBranch = "release/2027-01-desktop-packages";

function run(
  number: number,
  workflow: string,
  status: Projects_ci_run["status"],
  minutes: number,
  extra: Partial<Projects_ci_run> = {},
): Projects_ci_run {
  return {
    number,
    workflow,
    branch: "main",
    head_sha: "a".repeat(40),
    status,
    started_at: ago(minutes),
    duration_seconds: status === "running" ? null : 460,
    ...extra,
  };
}

/** The run the core puts first, with the only jobs it reads. */
function headline(
  sameState: number,
  job: Projects_ci_run["status"],
): Partial<Projects_ci_run> {
  return {
    headline: { same_state: sameState },
    jobs: [
      { name: "Check", status: "passed", duration_seconds: 18 },
      { name: "Unit tests", status: job, duration_seconds: 83 },
    ],
  };
}

type Case = {
  name: string;
  runs: Projects_ci_run[];
  /** Run numbers of the list on the tab, newest first. */
  history: string[];
};

const cases: Case[] = [
  {
    name: "green-night-after-red-gate",
    runs: [
      run(1688, "ADE gate", "failed", 300, headline(0, "failed")),
      run(12, "Nightly", "passed", 60),
      run(238, "rpm", "passed", 301),
    ],
    history: ["#12", "#1688", "#238"],
  },
  {
    name: "running-after-red",
    runs: [
      run(1688, "ADE gate", "failed", 300, headline(0, "failed")),
      run(239, "rpm", "running", 10),
      run(172, "macos-app", "passed", 301),
    ],
    history: ["#239", "#1688", "#172"],
  },
  {
    name: "cancelled",
    runs: [
      run(31, longName, "cancelled", 90, headline(1, "cancelled")),
      run(1689, "ADE gate", "passed", 30),
      run(240, "rpm", "cancelled", 95),
      run(3, "Removed checks", "failed", 30 * day, { old: true }),
    ],
    history: ["#1689", "#31", "#240", "#3"],
  },
  {
    name: "only-manual",
    runs: [
      run(8, "Package qualification", "passed", 40, {
        manual: true,
        ...headline(0, "passed"),
      }),
      run(7, "Package qualification", "failed", 2 * day, { manual: true }),
    ],
    history: ["#8", "#7"],
  },
  {
    name: "long-branch",
    runs: [
      run(12345, "CI", "running", 10, {
        branch: longBranch,
        ...headline(0, "running"),
      }),
    ],
    history: ["#12345"],
  },
];

async function open(
  page: Page,
  language: Language,
  width: number,
  runs: Projects_ci_run[],
  address = "",
) {
  await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
  await page.addInitScript(
    (value) => localStorage.setItem("ade.ui.language.v1", value),
    language,
  );
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ownerPages: true,
    ci: { state: "ready", runs },
  });
  await page.goto(`/?project=${teamId}${address}`);
  if (width >= 1024) await expect(page.locator("#projects")).toBeVisible();
  if (width >= 1200) await expect(page.locator(".sections")).toBeVisible();
}

/** `name` is the frame's view, case and language. */
async function capture(page: Page, info: TestInfo, name: string) {
  const width = page.viewportSize()?.width ?? 0;
  await page.evaluate(() => document.fonts.ready);
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(width);
  await shot(page, {
    path: info.outputPath(`ade-439-${name}-${width}.png`),
    animations: "disabled",
    fullPage: true,
  });
}

for (const language of ["ru", "en"] as const) {
  const text = catalogs[language].overview;
  for (const width of [390, 1024, 1200, 1440]) {
    for (const { name, runs, history } of cases) {
      test(`CI headline, ${name}, ${language} ${width}`, async ({
        page,
      }, info) => {
        const [first] = runs;
        if (!first?.headline) throw new Error("the case has no headline");
        const same = first.headline.same_state;
        await open(page, language, width, runs);

        const card = page.getByRole("region", { name: "CI", exact: true });
        await expect(card.locator(".ov-ci-title")).toContainText(
          `${first.branch} #${first.number}`,
        );
        await expect(card.locator(".ov-badge")).toHaveText(
          text.ci.status[first.status],
        );
        const state = card.locator(".ov-ci-state");
        await expect(state).toHaveText(text.ci.state[first.status]);
        // The badge alone says that a run is going.
        const running = first.status === "running";
        await expect(state).toBeVisible({ visible: !running });
        const workflow = card.locator(".ov-ci-summary");
        await expect(workflow).toHaveText(first.workflow);
        await expect(workflow).toHaveAttribute("title", first.workflow);
        const more = card.locator(".ov-ci-same");
        await expect(more).toHaveCount(same ? 1 : 0);
        if (same) {
          await expect(more).toContainText(text.ci.more(same));
          await expect(more).toHaveAttribute("title", text.ci.sameState(same));
        }
        const meta = card.locator(".ov-ci-meta");
        if (first.manual) await expect(meta).toContainText(text.ci.manual);
        else await expect(meta).not.toContainText(text.ci.manual);
        await card.scrollIntoViewIfNeeded();
        await capture(page, info, `overview-${name}-${language}`);

        // The workflow's name gives way, then a long branch; the run's number,
        // the state and the count stay whole and end before the chevron.
        const room = await card.boundingBox();
        const chevron = await card
          .locator(".ov-ci-headline .chevron")
          .boundingBox();
        if (!room || !chevron) throw new Error("the card is not drawn");
        const pair = card.locator(".ov-ci-title .ov-ci-branch");
        await expect(pair).toHaveAttribute("title", first.branch);
        const branch = pair.locator(".ov-ci-name");
        const number = pair.locator(".ov-ci-number");
        const whole = [
          number,
          ...(running ? [] : [state]),
          ...(same ? [more] : []),
        ];
        for (const label of [pair, branch, workflow, ...whole]) {
          const box = await label.boundingBox();
          if (!box) throw new Error("a label is not drawn");
          expect(box.x).toBeGreaterThanOrEqual(room.x);
          expect(box.x + box.width).toBeLessThanOrEqual(chevron.x);
        }
        const cut = (label: Locator) =>
          label.evaluate(
            (element) => element.scrollWidth - element.clientWidth,
          );
        // The pair clips, so its own overflow would hide the number's end.
        for (const label of [pair, ...whole]) {
          expect(await cut(label)).toBeLessThanOrEqual(1);
        }
        if (first.branch === longBranch) {
          expect(await cut(branch)).toBeGreaterThan(1);
          await expect(branch).toHaveCSS("text-overflow", "ellipsis");
        } else {
          expect(await cut(branch)).toBeLessThanOrEqual(1);
        }

        await card.getByRole("button", { name: "CI", exact: true }).click();
        await expect(card.locator(".ov-stage-name")).toHaveText([
          "Check",
          "Unit tests",
        ]);

        await page.goto(`/?project=${teamId}&tab=ci`);
        const latest = page.locator(".ci-latest");
        await expect(latest).toContainText(`#${first.number}`);
        await expect(latest).toContainText(first.workflow);
        await expect(latest.locator(".ov-badge")).toHaveText(
          text.ci.status[first.status],
        );
        await expect(latest.locator(".ci-step")).toHaveCount(2);
        if (same) await expect(latest).toContainText(text.ci.sameState(same));
        if (first.manual) await expect(latest).toContainText(text.ci.manual);
        await expect(page.locator(".ci-run-number")).toHaveText(history);
        const rows = page.locator(".ci-run");
        await expect(rows.filter({ hasText: text.ci.manual })).toHaveCount(
          runs.filter((item) => item.manual).length,
        );
        await expect(rows.filter({ hasText: text.ci.old })).toHaveCount(
          runs.filter((item) => item.old).length,
        );
        await capture(page, info, `ci-tab-${name}-${language}`);
      });
    }
  }

  for (const width of [390, 1440]) {
    test(`CI without runs, ${language} ${width}`, async ({ page }, info) => {
      const empty = text.ci.empty.ready;
      await open(page, language, width, []);
      const card = page.getByRole("region", { name: "CI", exact: true });
      await expect(card).toContainText(empty.title);
      await expect(card).toContainText(empty.detail);
      await expect(card.locator(".ov-badge, .ov-ci-headline")).toHaveCount(0);
      await expect(
        card.getByRole("button", { name: "CI", exact: true }),
      ).toHaveCount(0);
      await card.scrollIntoViewIfNeeded();
      await capture(page, info, `overview-no-runs-${language}`);

      await page.goto(`/?project=${teamId}&tab=ci`);
      const tab = page.getByRole("tabpanel", { name: "CI", exact: true });
      await expect(tab).toContainText(empty.title);
      await expect(tab).toContainText(empty.detail);
      await expect(tab.locator(".ci-latest, .ci-history")).toHaveCount(0);
      await capture(page, info, `ci-tab-no-runs-${language}`);
    });
  }
}

test("the Status page names the workflow of the CI headline", async ({
  page,
}, info) => {
  // A red gate and a newer green night run.
  const runs = cases.find((item) => item.name === "green-night-after-red-gate");
  await open(page, "ru", 390, runs?.runs ?? [], "&tab=agents&team=status");
  const card = page.locator(".owner-pages-status-grid > section").filter({
    has: page.getByRole("heading", { name: ru.ownerPages.ci, exact: true }),
  });
  await expect(card.locator("p")).toHaveText([
    "ADE gate",
    ru.overview.ci.status.failed,
  ]);
  await capture(page, info, "status-green-night-after-red-gate-ru");
});
