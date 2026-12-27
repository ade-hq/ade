// ADE-1004: what the person sees of an agent that waits, after adehq was opened again, until its
// client has said who pays. Which line stands when is in the core's cases. The core is the bridge of
// `control-core.ts`.
import { expect, test, type Page } from "@playwright/test";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
import type {
  Common_Terminal,
  Session_RestoreEntry,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  controlRequests,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import { nothingWaits } from "./support/waiting-core";

const catalogs = { ru, en };
const views = [{ width: 390, language: "ru" as "ru" | "en" }];

const source = terminals.find((item) => item.id === workerTerminal)!;
const stopped: Common_Terminal = {
  ...source,
  state: "exited",
  survivors: "none",
  exit: {
    status: { kind: "unix_code", code: 0 },
    reason: "closed",
    forced: false,
    at: ago(10),
  },
  agent: {
    ...source.agent!,
    state: "ended",
    state_since: ago(10),
    session: {
      ...source.agent!.session,
      verification: "verified",
      resumable: true,
    },
    notes: [],
  },
};

const line = (
  state: "checking_payer" | "payer_silent" | "payer_hidden" | "unavailable",
): Session_RestoreEntry => ({
  role_id: workerRole,
  project_id: teamId,
  terminal_id: workerTerminal,
  generation: stopped.generation,
  title: stopped.title,
  client: stopped.agent!.client,
  account_label: null,
  state,
  ...(state === "unavailable" ? { reason: "key" as const } : {}),
});

/**
 * The session of the third one is gone, so its button starts a new one and says no more than that. The
 * last one waits for nobody: a key pays on its account.
 */
const agents = [
  { state: "checking_payer", resumable: true },
  { state: "payer_silent", resumable: true },
  { state: "payer_silent", resumable: false },
  { state: "unavailable", resumable: true },
] as const;

for (const { width, language } of views)
  for (const { state, resumable } of agents)
    test(
      `the row of an agent that waits leads to its button, ${state}${resumable ? "" : ", no session"}`,
      { tag: "@webkit" },
      async ({ page }, info) => {
        const { windowClose: words, actions } = catalogs[language];
        const says =
          state === "checking_payer"
            ? words.checkingPayer
            : state === "payer_silent"
              ? words.payerSilent("Claude Code")
              : words.keyPays;
        const frame = (place: string) =>
          shot(page, {
            path: info.outputPath(
              `ade-1004-${state}${resumable ? "" : "-new"}-${place}-${language}-${String(width)}.png`,
            ),
            animations: "disabled",
          });
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        await page.addInitScript(
          (value) => localStorage.setItem("ade.ui.language.v1", value),
          language,
        );
        const setup = nothingWaits();
        setup.waiting.terminals = [
          resumable
            ? stopped
            : {
                ...stopped,
                agent: {
                  ...stopped.agent!,
                  session: {
                    ...stopped.agent!.session,
                    verification: "unverified",
                    resumable: false,
                  },
                },
              },
        ];
        await addControlCore(page, {
          available: true,
          sessions: [],
          consents: [],
          roles: roles.map((role) =>
            role.id === workerRole
              ? {
                  ...role,
                  state: "ended" as const,
                  control: { ...role.control!, launch: null },
                }
              : role,
          ),
          restoreSummary: [line(state)],
          ...setup,
        });
        await page.goto("/?section=overview");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        await page.evaluate(() => document.fonts.ready.then(() => undefined));

        const row = page
          .locator(".section-page .restore-summary")
          .getByRole("link")
          .filter({ hasText: says });
        await expect(row).toBeVisible();
        await frame("row");

        await row.click();
        const tab = page.locator(".project-panel-terminals");
        await expect(
          tab.locator(".restore-tab-note").getByText(says, { exact: true }),
        ).toBeVisible();
        const anyway = resumable ? words.continueAnyway : words.startAnyway;
        const button = tab.getByRole("button", {
          name: state === "checking_payer" ? actions.labels.roleResume : anyway,
          exact: true,
        });
        await expect(button).toBeEnabled();
        await expect(button).toBeInViewport({ ratio: 1 });
        await frame("tab");
      },
    );

/** The row of the stopped agent in the summary, at 390 px in Russian. */
async function opensTheSummary(
  page: Page,
  row: Session_RestoreEntry,
  launches?: ControlSetup["launches"],
) {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.addInitScript(() =>
    localStorage.setItem("ade.ui.language.v1", "ru"),
  );
  const setup = nothingWaits();
  setup.waiting.terminals = [stopped];
  await addControlCore(page, {
    available: true,
    sessions: [],
    consents: [],
    launches,
    roles: roles.map((role) =>
      role.id === workerRole
        ? {
            ...role,
            state: "ended" as const,
            control: { ...role.control!, launch: null },
          }
        : role,
    ),
    restoreSummary: [row],
    ...setup,
  });
  await page.goto("/?section=overview");
  return page.locator(".section-page .restore-summary").getByRole("link");
}

/** The tab of that agent, opened from its row. */
async function opensTheTab(
  page: Page,
  row: Session_RestoreEntry,
  says: string,
  launches: ControlSetup["launches"],
) {
  const link = await opensTheSummary(page, row, launches);
  await link.filter({ hasText: says }).click();
  const tab = page.locator(".project-panel-terminals");
  return {
    words: tab.locator(".restore-tab-note p"),
    anyway: tab.getByRole("button", {
      name: ru.windowClose.continueAnyway,
      exact: true,
    }),
  };
}

/** What each press told the core that the person had read. */
const wordsRead = async (page: Page) =>
  (await controlRequests(page))
    .filter(({ op }) => op === "agent.relaunch")
    .map(({ args }) => ({ role: args.role_id, read: args.payer_seen }));

/** As long as the path of a project's own settings in a worktree gets. */
const hidingFile = {
  kind: "address" as const,
  path: "/home/user/project/.worktrees/payment-gateway/dev-pay-1204-refund-history-2026/.claude/settings.local.json",
};

/** Event: a file or a variable hides who pays. The summary names it, whole, before any tab is opened. */
for (const [what, named] of [
  ["file", hidingFile],
  ["variable", { kind: "address" as const, variable: "ANTHROPIC_BASE_URL" }],
] as const)
  test(
    `the summary names the ${what} that hides who pays`,
    { tag: "@chromium" },
    async ({ page }, info) => {
      const link = await opensTheSummary(page, {
        ...line("payer_hidden"),
        account_label: "Personal",
        paid_elsewhere: named,
      });
      const hint = link.locator(".settings-link-hint");
      await expect(hint).toHaveText([ru.waiting.payer.unknown(named)]);
      await expect(hint).toContainText(
        "path" in named ? named.path : named.variable,
      );
      await expect(link).toBeInViewport({ ratio: 1 });
      // The words stay in their row, however long the path is.
      expect(
        await hint.evaluate((element) => {
          const words = document.createRange();
          words.selectNodeContents(element);
          const row = element.closest("a")!.getBoundingClientRect();
          return words.getBoundingClientRect().right <= row.right;
        }),
      ).toBe(true);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      await shot(page, {
        path: info.outputPath(`ade-1004-payer_hidden-${what}-row-ru-390.png`),
        animations: "disabled",
      });
    },
  );

/** Event: the project's settings hide who pays, and the person starts the agent all the same. */
test(
  "a hidden payer is named with its file, and the press says that it was read",
  { tag: "@chromium" },
  async ({ page }, info) => {
    const says = ru.waiting.payer.unknown(hidingFile);
    const { words, anyway } = await opensTheTab(
      page,
      {
        ...line("payer_hidden"),
        account_label: "Personal",
        paid_elsewhere: hidingFile,
      },
      says,
      ["started"],
    );
    await expect(words).toHaveText([says]);
    await expect(anyway).toBeInViewport({ ratio: 1 });
    // The press is consent to these words, so all of them are in sight with the button.
    await expect(words).toBeInViewport({ ratio: 1 });
    await expect(
      page.getByText(ru.terminal.role.stoppedAt(stopped.exit!.at), {
        exact: true,
      }),
    ).toBeInViewport({ ratio: 1 });
    await shot(page, {
      path: info.outputPath("ade-1004-payer_hidden-tab-ru-390.png"),
      animations: "disabled",
    });
    await anyway.click();
    await expect
      .poll(() => wordsRead(page))
      .toEqual([{ role: workerRole, read: "unknown" }]);
  },
);

/** Event: nothing says how much of the account's limits is left. The press can still be refused for that. */
test(
  "the button of an agent with unknown limits promises no start",
  { tag: "@chromium" },
  async ({ page }, info) => {
    const says = ru.windowClose.limitsUnknown("Personal");
    const { words, anyway } = await opensTheTab(
      page,
      {
        ...line("unavailable"),
        account_label: "Personal",
        reason: "limits_unknown",
      },
      says,
      ["started"],
    );
    await expect(words).toHaveText([says]);
    const goesOn = page
      .locator(".project-panel-terminals")
      .getByRole("button", {
        name: ru.windowClose.continueAgent,
        exact: true,
      });
    await expect(goesOn).toBeInViewport({ ratio: 1 });
    await expect(anyway).toHaveCount(0);
    await shot(page, {
      path: info.outputPath("ade-1004-limits_unknown-tab-ru-390.png"),
      animations: "disabled",
    });
  },
);

/**
 * Event: the row says that the client is silent, the person presses all the same, and by then the client
 * has named a key. Nothing starts, and the row says why at once, with the button for the next press.
 */
test(
  "a press refused for a key turns the row into the words about the key",
  { tag: "@chromium" },
  async ({ page }, info) => {
    const says = ru.windowClose.payerSilent("Claude Code");
    const { words, anyway } = await opensTheTab(
      page,
      line("payer_silent"),
      says,
      ["key_pays", "started"],
    );
    await expect(words).toHaveText([says]);
    await anyway.click();
    await expect(words).toHaveText([ru.windowClose.keyPays]);
    await expect(anyway).toBeEnabled();
    await expect(anyway).toBeInViewport({ ratio: 1 });
    await shot(page, {
      path: info.outputPath("ade-1004-key-after-press-tab-ru-390.png"),
      animations: "disabled",
    });
    await anyway.click();
    await expect
      .poll(() => wordsRead(page))
      .toEqual([
        { role: workerRole, read: "silent" },
        { role: workerRole, read: "key" },
      ]);
  },
);
