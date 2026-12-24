// ADE-489: adehq does not choose an account on hold. A start on one that the
// person named says until when and offers to lift the hold; an agent with no
// other account waits in its tab and in «Обзор» with the same reason. The core
// is the bridge of `control-core.ts`: no real core, client or account.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  ago,
  ahead,
  controlRequests,
  mainAccount,
  nightAccount,
  publishTerminal,
  roles,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
  type ControlSetup,
} from "./support/control-core";
import { today } from "./support/next-try";
import { nothingWaits } from "./support/waiting-core";

const labels = {
  ru: {
    agents: "Агенты",
    add: "Добавить роль",
    name: "Название роли",
    newRole: "Ревьюер",
    account: "Аккаунт",
    start: "Запустить",
    lift: "Снять паузу",
    worker: "Разработчик",
    chosen: "Claude, ночной",
    refused:
      /^Аккаунт на паузе до .*\d.*\. Снимите паузу или выберите другой аккаунт\.$/,
    blocked: /^Разработчик не может продолжить: аккаунт на паузе до .*\d.*\./,
    skipped: /^Claude, ночной · Этот аккаунт на паузе до .*\d.*\.$/,
  },
  en: {
    agents: "Agents",
    add: "Add role",
    name: "Role name",
    newRole: "Reviewer",
    account: "Account",
    start: "Start",
    lift: "Lift hold",
    worker: "Developer",
    chosen: "Claude, ночной",
    refused:
      /^The account is on hold until .*\d.*\. Lift the hold or choose another account\.$/,
    blocked:
      /^Developer cannot continue: the account is on hold until .*\d.*\./,
    skipped: /^Claude, ночной · This account is on hold until .*\d.*\.$/,
  },
} as const;

type Language = keyof typeof labels;

const blockId = "01a254bc-f780-7011-8011-5eed00000489";

/** The worker stopped at its limit, and the other account is on hold. */
function heldTab(language: Language): Common_Terminal[] {
  const title = labels[language].worker;
  const source = terminals.find((item) => item.id === workerTerminal)!;
  return [
    {
      ...source,
      title,
      title_user: title,
      state: "exited",
      exit: {
        status: { kind: "unix_code", code: 0 },
        reason: "closed",
        forced: false,
        at: ago(5),
      },
      agent: { ...source.agent!, state: "ended", state_since: ago(5) },
      waits: { id: blockId, reason: "move_blocked", since: ago(5) },
      account_move_blocked: {
        block_id: blockId,
        terminal_id: workerTerminal,
        role_id: workerRole,
        client: "claude_code",
        from_account_id: mainAccount,
        evidence: {
          signal: "claude_stop_failure_rate_limit",
          detail: "Limit reached",
          reading: null,
        },
        skipped: [
          {
            account_id: nightAccount,
            reason: "account_held",
            until: ahead(60 * 20),
          },
        ],
        created_at: ago(5),
      },
    },
  ];
}

async function open(
  page: Page,
  language: Language,
  path: string,
  setup: Partial<ControlSetup>,
) {
  await page.addInitScript((value) => {
    localStorage.setItem("ade.ui.language.v1", value);
  }, language);
  await addControlCore(page, {
    available: true,
    approvals: [],
    sessions: [],
    consents: [],
    ...setup,
  });
  await page.goto(path);
  await expect(page.locator("html")).toHaveAttribute("lang", language);
}

const liftLink = (scope: Locator, language: Language) =>
  scope.getByRole("link", { name: labels[language].lift, exact: true });

for (const language of ["ru", "en"] as const) {
  const text = labels[language];
  for (const width of [390, 1440]) {
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(
          `ade-489-${name}-${language}-${String(width)}.png`,
        ),
        animations: "disabled",
      });
    };

    test(`an account on hold: a named start and a stopped agent, ${language} ${String(width)}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
      await open(page, language, `/?project=${teamId}&tab=agents`, {
        launches: [{ held: ahead(60 * 20), account: nightAccount }],
      });
      const panel = page.getByRole("tabpanel", { name: text.agents });
      await panel.getByRole("button", { name: text.add, exact: true }).click();
      const form = panel.getByRole("form", { name: text.add });
      await form.getByRole("textbox", { name: text.name }).fill(text.newRole);
      await form
        .getByRole("combobox", { name: text.account, exact: true })
        .click();
      await page
        .getByRole("option", { name: text.chosen, exact: true })
        .click();
      await form.getByRole("button", { name: text.start, exact: true }).click();
      const refusal = panel.getByRole("alert");
      await expect(refusal.locator("p").first()).toHaveText(text.refused);
      await expect(liftLink(refusal, language)).toHaveAttribute(
        "href",
        /settings=pick_policy/,
      );
      // The person's choice stays, and nothing else was started in its place.
      const starts = (await controlRequests(page)).filter(
        (item) => item.op === "agent.start",
      );
      expect(starts).toHaveLength(1);
      expect(starts[0]).toMatchObject({ args: { account_id: nightAccount } });
      // The form brought the whole refusal into view; the case scrolls nothing.
      await expect(refusal).toBeInViewport({ ratio: 1 });
      await expect(liftLink(refusal, language)).toBeInViewport({ ratio: 1 });
      await frame(page, info, "start-refused");
    });

    test(`an agent stopped by a hold waits with the reason, ${language} ${String(width)}`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
      const held = heldTab(language);
      const role = roles.find((item) => item.id === workerRole)!;
      const { waiting, approvals } = nothingWaits();
      await open(page, language, "/?section=overview", {
        approvals,
        waiting: { ...waiting, terminals: held },
        terminals: held,
        roles: [{ ...role, title: text.worker, state: "ended" }],
      });
      const row = page.locator(`[data-waiting="${workerTerminal}"]`);
      await expect(row).toContainText(new RegExp(text.blocked.source.slice(1)));
      await frame(page, info, "waiting");

      await page.goto(
        `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
      );
      const notice = page
        .locator(".role-tab-notice")
        .filter({ has: page.locator("li") });
      await expect(notice.locator("p")).toHaveText(text.blocked);
      await expect(notice.locator("li")).toHaveText(text.skipped);
      await expect(liftLink(notice, language)).toHaveAttribute(
        "href",
        /settings=pick_policy/,
      );
      await notice.scrollIntoViewIfNeeded();
      await frame(page, info, "role-tab");
    });
  }
}

test("the line changes in the open window when the hold ends, ru 390", async ({
  page,
}, info) => {
  const said =
    "Разработчик: пауза аккаунта закончилась, запустите агента снова";
  await page.setViewportSize({ width: 390, height: 844 });
  const [held] = heldTab("ru");
  const role = roles.find((item) => item.id === workerRole)!;
  const { waiting, approvals } = nothingWaits();
  // The core tells an ended hold by the same block without the end of the hold.
  const ended: Common_Terminal = {
    ...held!,
    account_move_blocked: {
      ...held!.account_move_blocked!,
      skipped: [{ account_id: nightAccount, reason: "account_held" }],
    },
  };
  await open(page, "ru", "/?section=overview", {
    approvals,
    waiting: { ...waiting, terminals: [held!] },
    roles: [{ ...role, title: labels.ru.worker, state: "ended" }],
  });
  const row = page.locator(`[data-waiting="${workerTerminal}"]`);
  await expect(row).toContainText("аккаунт на паузе до");
  await publishTerminal(page, ended);
  await expect(row).toContainText(said);

  await page.goto(
    `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
  );
  const notice = page.locator("div.role-tab-notice");
  await expect(liftLink(notice, "ru")).toBeVisible();
  await publishTerminal(page, ended);
  await expect(notice.locator("p")).toHaveText(said);
  await expect(liftLink(notice, "ru")).toHaveCount(0);
  await expect(notice.locator("li")).toHaveCount(0);
  await notice.scrollIntoViewIfNeeded();
  await page.evaluate(() => document.fonts.ready.then(() => undefined));
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(390);
  await shot(page, {
    path: info.outputPath("ade-489-hold-ended-ru-390.png"),
    animations: "disabled",
  });
});

// ADE-560: only the overload of its model keeps this agent from the other account. The core tries
// again by itself, so there is no hold to lift; with automatic moves off the person starts it.
const overloadLabels = {
  ru: {
    blocked: `Разработчик не может продолжить: модель сейчас перегружена у поставщика. adehq попробует снова ${today.ru}.`,
    skipped: `Claude, ночной · Модель на этом аккаунте сейчас перегружена у поставщика. adehq попробует снова ${today.ru}.`,
    again: "Разработчик: запустите агента снова",
  },
  en: {
    blocked: `Developer cannot continue: the provider's model is overloaded right now. adehq will try again ${today.en}.`,
    skipped: `Claude, ночной · The provider's model for this account is overloaded right now. adehq will try again ${today.en}.`,
    again: "Developer: start the agent again",
  },
} as const;

test.describe("an agent whose model has no capacity", () => {
  test.use({ timezoneId: "UTC" });

  for (const language of ["ru", "en"] as const)
    for (const width of [390, 1440])
      test(`an agent stopped by an overloaded model waits for the next try, ${language} ${String(width)}`, async ({
        page,
      }, info) => {
        const text = overloadLabels[language];
        const [held] = heldTab(language);
        const stopped = new Date(
          today.now.getTime() - 5 * 60_000,
        ).toISOString();
        const tab = (until?: string): Common_Terminal => ({
          ...held!,
          exit: { ...held!.exit!, at: stopped },
          agent: { ...held!.agent!, state_since: stopped },
          waits: { ...held!.waits!, since: stopped },
          account_move_blocked: {
            ...held!.account_move_blocked!,
            created_at: stopped,
            skipped: [
              {
                account_id: nightAccount,
                reason: "model_overloaded",
                ...(until ? { until } : {}),
              },
            ],
          },
        });
        const waits = tab(today.next);
        const role = roles.find((item) => item.id === workerRole)!;
        const { waiting, approvals } = nothingWaits();
        const frame = async (name: string) => {
          await page.evaluate(() => document.fonts.ready.then(() => undefined));
          expect(
            await page.evaluate(() => document.documentElement.scrollWidth),
          ).toBeLessThanOrEqual(width);
          await shot(page, {
            path: info.outputPath(
              `ade-560-${name}-${language}-${String(width)}.png`,
            ),
            animations: "disabled",
          });
        };
        await page.clock.setFixedTime(today.now);
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 950,
        });
        await open(page, language, "/?section=overview", {
          approvals,
          waiting: { ...waiting, terminals: [waits] },
          terminals: [waits],
          roles: [{ ...role, title: labels[language].worker, state: "ended" }],
        });
        const row = page.locator(`[data-waiting="${workerTerminal}"]`);
        const title = row.locator(".waiting-title");
        await expect(title).toHaveText(text.blocked);
        // The sentence ends with the time, and the row cuts none of it, on a phone either.
        await expect(title).toBeInViewport({ ratio: 1 });
        expect(
          await title.evaluate((line, time) => {
            const words = line.firstChild!;
            const from = words.textContent!.lastIndexOf(time);
            const range = document.createRange();
            range.setStart(words, from);
            range.setEnd(words, from + time.length);
            const seen = line.getBoundingClientRect();
            const parts = [...range.getClientRects()];
            return (
              parts.length > 0 &&
              parts.every(
                ({ top, bottom }) =>
                  top >= seen.top - 1 && bottom <= seen.bottom + 1,
              )
            );
          }, today[language]),
        ).toBe(true);
        await frame("waiting");

        await page.goto(
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
        );
        const notice = page
          .locator("div.role-tab-notice")
          .filter({ hasText: labels[language].worker });
        await expect(notice.locator("p")).toHaveText(text.blocked);
        await expect(notice.locator("li")).toHaveText(text.skipped);
        await expect(liftLink(notice, language)).toHaveCount(0);
        await notice.scrollIntoViewIfNeeded();
        await frame("role-tab");

        await publishTerminal(page, tab());
        await expect(notice.locator("p")).toHaveText(text.again);
        await expect(notice.locator("li")).toHaveCount(0);
      });
});
