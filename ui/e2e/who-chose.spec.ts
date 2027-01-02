// ADE-557 (docs/contracts/pick.md, "Who chose the account of a running agent"): the agent's tab
// says in the row of its account that the person chose it, and says nothing when the plan or
// another agent did. A stopped agent has only the line about its next start. The core is the
// bridge of `control-core.ts`: no real core, client or account.
import { expect, test, type Page, type TestInfo } from "@playwright/test";
import type { Result } from "../src/ipc/wire";
import type {
  Common_AccountMove,
  Common_AccountPlanBinding,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  endMove,
  heldRoleLists,
  mainAccount,
  nightAccount,
  planQuestions,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import {
  addLateAnswers,
  answerIsLate,
  releaseAnswers,
} from "./support/late-answer";
import { today } from "./support/next-try";
import { nothingWaits } from "./support/waiting-core";

/** The same words as in `ui/src/i18n`, so that a change there is seen here. */
const labels = {
  ru: {
    worker: "Разработчик",
    now: "Сейчас",
    chosen: "Claude, ночной · выбрали вы",
    mark: "выбрали вы",
    next: "Продолжится на «Claude, ночной», этот аккаунт выбрали вы",
    back: "Перенос не удался, сессия вернулась на прежний аккаунт.",
    dialogue: "Диалог",
  },
  en: {
    worker: "Developer",
    now: "Current",
    chosen: "Claude, ночной · you chose it",
    mark: "you chose it",
    next: "Continues on “Claude, ночной”, the account you chose",
    back: "The move failed and the session is back on the previous account.",
    dialogue: "Dialogue",
  },
} as const;
type Language = keyof typeof labels;
type Preview = Result<"account.plan.preview">;

const client = "claude_code";

/** `by`: who chose the account of the agent that runs; `null`: it does not run. */
function preview(by: Common_AccountPlanBinding["chosen_by"] | null): Preview {
  const person = by === "person" || by === null;
  return {
    active:
      by === null
        ? null
        : { account_id: nightAccount, client, ...(by && { chosen_by: by }) },
    // The core never names the agent's own account next. Nothing runs without one, so the next
    // start is a new one then.
    next: {
      account_id: by === null ? nightAccount : mainAccount,
      client,
      model: "claude-opus-5-5",
      transition: by === null ? "start" : "resume",
    },
    choice: person
      ? {
          account_id: nightAccount,
          client,
          applies: true,
          reason: null,
          retry_at: null,
        }
      : null,
    outcome: null,
    limits: [],
    skipped: [],
    reason: null,
    retry_at: null,
    auto_move: true,
  };
}

/** The worker with a proven session on the night account. */
function worker(language: Language, running: boolean): Common_Terminal {
  const source = terminals.find((item) => item.id === workerTerminal)!;
  const { worker: title } = labels[language];
  return {
    ...source,
    title,
    title_user: title,
    accounts: [{ client, account_id: nightAccount, resolved_by: "explicit" }],
    ...(running
      ? {}
      : {
          state: "exited",
          exit: {
            status: { kind: "unix_code", code: 0 },
            reason: "closed",
            forced: false,
            at: ago(1),
          },
        }),
    agent: {
      ...source.agent!,
      state: running ? "waiting_input" : "ended",
      session: {
        ...source.agent!.session,
        verification: "verified",
        resumable: true,
      },
    },
  };
}

/** A move by hand from the night account that went back to it. */
const returned: Common_AccountMove = {
  move_id: "01a254bc-f780-7012-8012-5eed00000557",
  terminal_id: workerTerminal,
  role_id: workerRole,
  client,
  from_account_id: nightAccount,
  to_account_id: mainAccount,
  trigger: "manual",
  evidence: null,
  vendor_session_id: "7d1908e8-0f34-4ec7-9435-f6c3e4ccb37a",
  state: "failed",
  outcome: "rolled_back",
  lost: [],
  failure: null,
  created_at: ago(1),
  updated_at: ago(0),
};

async function open(
  page: Page,
  language: Language,
  shown: Preview,
  holdRoleList = false,
) {
  await page.addInitScript((value) => {
    localStorage.setItem("ade.ui.language.v1", value);
  }, language);
  const role = roles.find((item) => item.id === workerRole)!;
  const { waiting, approvals } = nothingWaits();
  const running = shown.active !== null;
  await addControlCore(page, {
    available: true,
    holdRoleList,
    approvals,
    sessions: [],
    consents: [],
    waiting: { ...waiting, terminals: [worker(language, running)] },
    roles: [
      {
        ...role,
        title: labels[language].worker,
        state: running ? "running" : "ended",
        // It has worked, so nothing about its launch stands in the tab.
        control: {
          ...role.control!,
          started_by: { kind: "owner" },
          launch: null,
        },
      },
    ],
    planPreviews: { [workerRole]: shown },
    endedMove: {
      move: returned,
      preview: {
        ...shown,
        outcome: {
          id: returned.move_id,
          from_account_id: nightAccount,
          to_account_id: mainAccount,
          transition: "resume",
          done: false,
          share_percent: null,
          failure: "rolled_back",
        },
      },
    },
  });
  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
    { waitUntil: holdRoleList ? "domcontentloaded" : "load" },
  );
  await expect(page.locator("html")).toHaveAttribute("lang", language);
}

const current = (page: Page, language: Language) =>
  page
    .locator(".account-plan-status p")
    .filter({ hasText: labels[language].now });

/** The header has asked the plan its own question, which is of no session. */
const planAsked = (page: Page) =>
  expect
    .poll(async () =>
      (await planQuestions(page)).some(
        ({ role_id, session }) => role_id === workerRole && !session,
      ),
    )
    .toBe(true);

for (const language of ["ru", "en"] as const)
  for (const width of [390, 1440]) {
    const at = `${language}-${String(width)}`;
    const text = labels[language];
    const height = width === 390 ? 844 : 950;
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await expectColumns(page);
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`ade-557-${name}-${at}.png`),
        animations: "disabled",
      });
    };

    test(`a running agent's account has the person's mark, ${at}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height });
      await open(page, language, preview("person"));
      const row = current(page, language);
      await expect(row).toContainText(text.chosen);
      await expect(row).toBeInViewport({ ratio: 1 });
      // A running agent has no line about its next start.
      await expect(page.locator("[data-launch-account]")).toHaveCount(0);
      await frame(page, info, "running");
    });

    test(`a stopped agent says it once, of the next start, ${at}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height });
      await open(page, language, preview(null));
      const line = page.locator("[data-launch-account]");
      await expect(line).toHaveText(text.next);
      await expect(line).toBeInViewport({ ratio: 1 });
      await planAsked(page);
      await expect(page.locator(".account-plan-status")).toBeAttached();
      await frame(page, info, "stopped");
      // The plan would take the same account, and the line above has said that.
      await expect(page.locator(".account-plan-status p")).toHaveCount(0);
    });

    if (width === 390)
      test(`ADE-1253 late role details and fonts leave Start in place and the whole account line in view, ${at}`, async ({
        page,
      }, info) => {
        // Short enough for the compact phone header to still trigger the opening scroll.
        await page.setViewportSize({ width, height: 460 });
        // The initial plan read keeps the card provisional. The role list
        // supplies the control line, and Inter can wrap the output button.
        await addLateAnswers(page, "account.plan.get");
        let releaseFonts!: () => void;
        const fonts = new Promise<void>((resolve) => (releaseFonts = resolve));
        await page.route("**/fonts/inter-*.woff2", async (route) => {
          await fonts;
          await route.continue();
        });
        await open(page, language, preview(null), true);
        await answerIsLate(page);
        await expect.poll(() => heldRoleLists(page)).toBeGreaterThan(0);
        const card = page.locator(".stopped-role");
        const start = card.locator(".role-tab-action > button");
        const line = card.locator("[data-launch-account]");
        const header = page.locator(".role-tab-header");
        const control = header.locator(".role-control");
        await expect(line).toHaveAttribute(
          "data-launch-account",
          "provisional",
        );
        // The opening scroll runs once, in the first frame after entry.
        await page.evaluate(async () => {
          await new Promise<void>((done) =>
            requestAnimationFrame(() => requestAnimationFrame(() => done())),
          );
        });
        await expect
          .poll(() => page.evaluate(() => window.scrollY))
          .toBeGreaterThan(0);
        await expect(control).toHaveCount(0);
        await expect(
          card.locator(".dialogue-mode-buttons button"),
        ).toBeVisible();
        const position = () =>
          start.evaluate((button) => {
            const { x, y } = button.getBoundingClientRect();
            return { x, y };
          });
        const before = await position();

        releaseFonts();
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        expect(await heldRoleLists(page, true)).toBeGreaterThan(0);
        await expect(control).toHaveCount(1);
        await expect(control).toBeHidden();
        await releaseAnswers(page);
        await expect(line).toHaveText(text.next);
        await frame(page, info, "after-opening");
        expect
          .soft(await position(), "Start after the role list and fonts")
          .toEqual(before);
        await expect(line).toBeInViewport({ ratio: 1 });
        const details = header.getByRole("button", {
          name:
            language === "ru" ? /^Об агенте(?:$|,)/ : /^About the agent(?:$|,)/,
        });
        await details.click();
        await expect(control).toBeVisible();
        await details.click();
      });
  }

/** A stopped agent whose person chose the night account, while the plan would take the main one. */
const chosenElsewhere = (reason: string | null): Preview => {
  const shown = preview(null);
  return {
    ...shown,
    next: { ...shown.next!, account_id: mainAccount },
    choice: { ...shown.choice!, reason },
  };
};

test(
  "a stopped agent names the chosen account alone when the plan would take another",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 950 });
    await open(page, "ru", chosenElsewhere(null));
    await expect(page.locator("[data-launch-account]")).toHaveText(
      labels.ru.next,
    );
    await planAsked(page);
    const status = page.locator(".account-plan-status");
    await expect(status).toBeAttached();
    await expect(status.locator("p")).toHaveCount(0);
    await expect(page.locator(".role-tab-header")).not.toContainText(
      "Claude, основной",
    );
  },
);

test(
  "a stopped agent whose chosen account cannot start has the plan's row too",
  { tag: "@nightly-webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 1440, height: 950 });
    await open(page, "ru", chosenElsewhere("vendor_limit_reached"));
    await expect(page.locator("[data-launch-account]")).toContainText(
      "Вы выбрали «Claude, ночной», но лимит подписки исчерпан.",
    );
    const row = page.locator(".account-plan-status p");
    await expect(row).toHaveCount(1);
    await expect(row).toContainText("Следующий");
    await expect(row).toContainText("Claude, основной · Claude Opus 5.5");
    await expect(row).toContainText("Начнёт новую сессию");
  },
);

for (const by of ["plan", undefined] as const)
  test(
    `an account of ${by ? "the plan" : "another agent's request"} has no mark`,
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await page.setViewportSize({ width: 1440, height: 950 });
      await open(page, "ru", preview(by));
      const row = current(page, "ru");
      await expect(row).toContainText("Claude, ночной");
      await expect(row).not.toContainText(labels.ru.mark);
    },
  );

for (const width of [390, 1440])
  test(`a move that went back is told once, in a window that did not start it, ${String(width)}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
    await open(page, "ru", preview("person"));
    await expect(current(page, "ru")).toContainText(labels.ru.chosen);
    const line = page.getByText(labels.ru.back, { exact: true });
    await expect(line).toHaveCount(0);
    // Only the event tells of the end: the tab stands as it was.
    await endMove(page);
    const header = page.locator(".role-tab-header[data-folded]");
    await expect(header.getByText(labels.ru.back)).toBeVisible();
    await expect(line).toHaveCount(1);
    // The dialogue stands beside the terminal, or takes its place on a phone.
    const dialogue = page.locator(".role-view-dialogue");
    if (width === 390) {
      await expect(dialogue).toBeHidden();
      await page
        .locator(".role-views")
        .getByRole("button", { name: labels.ru.dialogue, exact: true })
        .click();
    }
    await expect(dialogue).toBeVisible();
    await expect(line).toHaveCount(1);
    await expect(header.getByText(labels.ru.back)).toBeInViewport({ ratio: 1 });
    await shot(page, {
      path: info.outputPath(`ade-557-went-back-ru-${String(width)}.png`),
      animations: "disabled",
    });
  });

// ADE-519 (pick.md, "What the agent's tab says"): the plan started the agent past an account near
// its limit, and the header says which one and until when.
const elsewhere = {
  ru: "Агент работает на «Claude, ночной»: аккаунт «Claude, основной» замедлен до 10:25.",
  en: "The agent runs on “Claude, ночной”: account “Claude, основной” is slowed down until 10:25.",
};

function pastSlowed(until: string): Preview {
  const shown = preview("plan");
  const slowed_from = {
    account_id: mainAccount,
    reason: "no_room",
    window: "five_hour",
    used_percent: 98,
    until,
  } as const;
  // The slowed account is the only other one, so the agent has nowhere to go until then.
  return {
    ...shown,
    active: { ...shown.active!, slowed_from },
    next: null,
    reason: "no_room",
    retry_at: until,
    slowed_from,
  };
}

test.describe("an agent that the plan started past a slowed account", () => {
  test.use({ timezoneId: "UTC" });

  for (const language of ["ru", "en"] as const)
    for (const width of [390, 1440])
      test(`has the reason in its header, ${language} ${String(width)}`, async ({
        page,
      }, info) => {
        await page.clock.setFixedTime(today.now);
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 950,
        });
        await open(page, language, pastSlowed(today.next));
        const line = page.getByText(elsewhere[language], { exact: true });
        await expect(line).toHaveCount(1);
        await expect(line).toBeInViewport({ ratio: 1 });
        // It works on, so the plan's row about no other account does not stand beside the line.
        await expect(page.locator(".account-plan-status p")).toHaveCount(1);
        // The plan chose the account, so the person has no mark there.
        await expect(current(page, language)).not.toContainText(
          labels[language].mark,
        );
        expect(
          await page.evaluate(() => document.documentElement.scrollWidth),
        ).toBeLessThanOrEqual(width);
        await shot(page, {
          path: info.outputPath(
            `ade-519-elsewhere-${language}-${String(width)}.png`,
          ),
          animations: "disabled",
        });
      });

  test(
    "loses the reason when its time has passed",
    { tag: "@nightly-webkit" },
    async ({ page }) => {
      await page.clock.install({ time: today.now });
      await page.setViewportSize({ width: 1440, height: 950 });
      const soon = new Date(today.now.getTime() + 60_000).toISOString();
      await open(page, "ru", pastSlowed(soon));
      const line = page
        .locator("p.role-tab-notice")
        .filter({ hasText: "замедлен до 10:01" });
      await expect(line).toBeVisible();
      await page.clock.fastForward(61_000);
      await expect(line).toHaveCount(0);
      await expect(current(page, "ru")).toContainText("Claude, ночной");
    },
  );
});
