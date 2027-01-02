// ADE-609 (docs/contracts/accounts.md 5.3): adehq stopped an agent while the only other account
// keeps its reserve. The agent's tab names that account and the time of the next try, the row in
// «Обзор» has the time, and neither blames the limit after a stop at a bound of the plan; the
// project's card does not either. The core is the bridge of `control-core.ts`: no real core, client
// or account.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type {
  Common_AccountGateStop,
  Common_AccountMoveSkip,
  Common_Terminal,
} from "../src/ipc/wire.generated";
import { shot } from "./support/core-build";
import {
  addControlCore,
  mainAccount,
  nightAccount,
  publishTerminal,
  roles,
  spareAccount,
  teamId,
  terminals,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { today } from "./support/next-try";
import { drawnCards } from "./support/project-cards";
import { nothingWaits } from "./support/waiting-core";

const time = "10:25";

const labels = {
  ru: {
    worker: "Разработчик",
    tab: `Аккаунт «Claude, ночной» бережёт запас, adehq попробует перенести на него агента после ${time}.`,
    skipped: `Claude, ночной · Лимит этого аккаунта на исходе, остаток сохранён до ${time}.`,
    unread:
      "Claude, ночной · Не удалось узнать, сколько лимита осталось у этого аккаунта.",
    again: `adehq попробует снова после ${time}`,
    noneFree: `Нет свободного аккаунта, adehq попробует снова после ${time}.`,
    nowhere: "Нет подходящего аккаунта для автоматического переноса.",
    spare: "Claude, резервный · У этого аккаунта нет запаса по лимиту.",
    own: "Лимит аккаунта «Claude, основной» исчерпан, сброс в 13:00.",
    ceiling: /^Потолок 90\s% достигнут/,
    limit: {
      row: "лимит исчерпан",
      tab: "Лимит исчерпан. ",
      card: "лимит исчерпан",
    },
    bound: {
      row: "достигнут потолок подписки",
      tab: "",
      card: "агент остановлен",
    },
  },
  en: {
    worker: "Developer",
    tab: `Account “Claude, ночной” is keeping its reserve; adehq will try to move the agent there after ${time}.`,
    skipped: `Claude, ночной · This account is close to its limit, and the rest is kept until ${time}.`,
    unread:
      "Claude, ночной · Could not tell how much limit this account has left.",
    again: `adehq will try again after ${time}`,
    noneFree: `No free account, adehq will try again after ${time}.`,
    nowhere: "No eligible account for an automatic move.",
    spare: "Claude, резервный · This account has no limit left.",
    own: "Account “Claude, основной” reached its limit. It resets at 13:00.",
    ceiling: /90%/,
    limit: {
      row: "limit reached",
      tab: "Limit reached. ",
      card: "limit reached",
    },
    bound: {
      row: "subscription ceiling reached",
      tab: "",
      card: "agent stopped",
    },
  },
} as const;

type Language = keyof typeof labels;

/** What the tab says at the end of that hour (ADE-1020). */
const unknown = {
  ru: "adehq не продолжит сам: лимиты аккаунта «Claude, ночной» неизвестны. Запустите агента сами.",
  en: "adehq will not go on by itself: the limits of “Claude, ночной” are unknown. Start the agent yourself.",
} as const;

const blockId = "01a254bc-f780-7011-8011-5eed00000609";
const stopped = new Date(today.now.getTime() - 5 * 60_000).toISOString();

/** A reset of the bound that has passed: its line leaves the tab then. */
const reset = "2026-12-24T09:58:00.000Z";

const gates: Record<"limit" | "bound", Common_AccountGateStop> = {
  limit: {
    gate: "vendor_limit",
    limit_percent: 100,
    percent: 100,
    window: "five_hour",
    resets_at: "2026-12-24T13:00:00.000Z",
  },
  bound: {
    gate: "ceiling",
    limit_percent: 90,
    percent: 92,
    window: "five_hour",
    resets_at: "2026-12-24T13:00:00.000Z",
  },
};

/** The worker that adehq stopped at `gate`, and the other account as the core skipped it. */
function waitingTab(
  language: Language,
  gate: Common_AccountGateStop,
  skip: Omit<Common_AccountMoveSkip, "account_id">,
): Common_Terminal {
  const title = labels[language].worker;
  const source = terminals.find((item) => item.id === workerTerminal)!;
  return {
    ...source,
    title,
    title_user: title,
    state: "exited",
    exit: {
      status: { kind: "unix_code", code: 0 },
      reason: "closed",
      forced: false,
      at: stopped,
    },
    agent: {
      ...source.agent!,
      state: "ended",
      state_since: stopped,
      gate_stop: gate,
    },
    waits: { id: blockId, reason: "move_blocked", since: stopped },
    account_move_blocked: {
      block_id: blockId,
      terminal_id: workerTerminal,
      role_id: workerRole,
      client: "claude_code",
      from_account_id: mainAccount,
      evidence: {
        signal: "slowed",
        detail:
          "The account that could take this agent keeps the rest of its limit",
        reading: null,
      },
      skipped: [{ account_id: nightAccount, ...skip }],
      created_at: stopped,
    },
  };
}

async function open(page: Page, language: Language, tab: Common_Terminal) {
  await page.clock.setFixedTime(today.now);
  await page.addInitScript((value) => {
    localStorage.setItem("ade.ui.language.v1", value);
  }, language);
  const role = roles.find((item) => item.id === workerRole)!;
  const { waiting, approvals } = nothingWaits();
  await addControlCore(page, {
    available: true,
    approvals,
    sessions: [],
    consents: [],
    waiting: { ...waiting, terminals: [tab] },
    terminals: [tab],
    roles: [
      {
        ...role,
        title: labels[language].worker,
        state: "ended",
        // It has worked, so nothing about its launch stands in the tab.
        control: {
          ...role.control!,
          started_by: { kind: "owner" },
          launch: null,
        },
      },
    ],
  });
  await page.goto("/?section=overview");
  await expect(page.locator("html")).toHaveAttribute("lang", language);
}

/** The line shows all of this text: no row cuts it. */
async function expectShown(line: Locator, words: string) {
  await expect(line).toBeInViewport({ ratio: 1 });
  expect(
    await line.evaluate((element, text) => {
      const walker = document.createTreeWalker(element, NodeFilter.SHOW_TEXT);
      const seen = element.getBoundingClientRect();
      while (walker.nextNode()) {
        const node = walker.currentNode;
        const from = (node.textContent ?? "").lastIndexOf(text);
        if (from < 0) continue;
        const range = document.createRange();
        range.setStart(node, from);
        range.setEnd(node, from + text.length);
        return [...range.getClientRects()].every(
          ({ top, bottom }) => top >= seen.top - 1 && bottom <= seen.bottom + 1,
        );
      }
      return false;
    }, words),
  ).toBe(true);
}

test.describe("an agent whose other account keeps its reserve", () => {
  test.use({ timezoneId: "UTC" });

  for (const [language, width] of [
    ["ru", 390],
    ["ru", 1440],
    ["en", 390],
  ] as const) {
    const at = `${language}-${String(width)}`;
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await shot(page, {
        path: info.outputPath(`ade-609-${name}-${at}.png`),
        animations: "disabled",
      });
    };

    for (const stop of ["limit", "bound"] as const)
      test(`its tab and its row say when adehq tries again after a stop at the ${stop}, ${at}`, async ({
        page,
      }, info) => {
        const text = labels[language];
        const tab = (
          skip: Omit<Common_AccountMoveSkip, "account_id">,
          gate = gates[stop],
        ) => waitingTab(language, gate, skip);
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 950,
        });
        await open(
          page,
          language,
          tab({ reason: "slowed", until: today.next }),
        );
        const title = page
          .locator(`[data-waiting="${workerTerminal}"]`)
          .locator(".waiting-title");
        const row = `${text.worker}: ${text[stop].row}, ${text.again}`;
        await expect(title).toHaveText(row);
        // The sentence ends with the time, and the row cuts none of it, on a phone either.
        await expectShown(title, time);
        await frame(page, info, `list-${stop}`);

        await page.goto(
          `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
        );
        const notice = page
          .locator("div.role-tab-notice")
          .filter({ hasText: "adehq" });
        await expect(notice.locator("p")).toHaveText(text.tab);
        await expect(notice.locator("li")).toHaveCount(0);
        if (stop === "bound") {
          const gateLine = page.locator(".role-tab-gate").first();
          if (width === 390) {
            const warning = page.locator(".role-tab-header .role-warning");
            await expect(warning).toBeVisible();
            await expect(warning).toHaveText(text.ceiling);
            await expect(gateLine).toBeHidden();
            await warning.click();
            await expect(gateLine).toBeVisible();
            await expect(gateLine).toHaveText(text.ceiling);
            await page.locator(".role-details > .more-menu-toggle").click();
          } else {
            await expect(gateLine).toHaveText(text.ceiling);
          }
        }
        await notice.scrollIntoViewIfNeeded();
        await expectShown(notice.locator("p"), time);
        await frame(page, info, `tab-${stop}`);

        // The try found the account unread: the next one has its own time.
        const own = page.locator("div.role-tab-notice p");
        const unread = {
          reason: "reading_unknown",
          until: today.next,
        } as const;
        const bound = stop === "bound";
        await publishTerminal(page, tab(unread));
        // The line of the bound above has the reason already.
        await expect(own).toHaveText(text.noneFree);
        await expect(page.locator("div.role-tab-notice li")).toHaveText(
          text.unread,
        );
        if (bound && at === "ru-390") {
          await own.scrollIntoViewIfNeeded();
          await expectShown(own, time);
          await frame(page, info, "tab-unread");
        }
        // Automatic moves are switched off: no time, and nothing is promised.
        const nowhere = `${text.worker}: ${text[stop].row}. ${text.nowhere}`;
        await publishTerminal(page, tab({ reason: "slowed" }));
        await expect(own).toHaveText(text.nowhere);
        // The bound has reset and its line has gone, so the reason stands here.
        if (bound) {
          const over = { ...gates.bound, resets_at: reset };
          const line = page
            .locator(".role-tab-gate")
            .filter({ hasText: text.ceiling });
          await expect(line).toHaveCount(1);
          await publishTerminal(page, tab({ reason: "slowed" }, over));
          await expect(line).toHaveCount(0);
          await expect(own).toHaveText(nowhere);
          await publishTerminal(page, tab(unread, over));
          await expect(own).toHaveText(row);
        }

        // The project's card has the short word whole.
        await page.goto("/");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        await page.evaluate(() => document.fonts.ready.then(() => undefined));
        await expect
          .poll(async () =>
            (await drawnCards(page.locator("#projects .project-item"))).flatMap(
              ({ words, cut }) => (words === text[stop].card ? [cut] : []),
            ),
          )
          .toEqual([[]]);
      });

    // ADE-549: what one line of the tab has said, the next one does not repeat.
    test(`its tab says the cause once and the waiting account once, ${at}`, async ({
      page,
    }, info) => {
      const text = labels[language];
      const tab = (gate: Common_AccountGateStop): Common_Terminal => {
        const one = waitingTab(language, gate, {
          reason: "slowed",
          until: today.next,
        });
        const move = one.account_move_blocked!;
        const spare: Common_AccountMoveSkip = {
          account_id: spareAccount,
          reason: "reading_full",
        };
        return {
          ...one,
          account_move_blocked: { ...move, skipped: [...move.skipped, spare] },
        };
      };
      await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
      await open(page, language, tab(gates.limit));
      await page.goto(
        `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
      );
      const notice = page.locator("div.role-tab-notice");
      const gateLine = page.locator(".role-tab-gate");
      if (width === 390) {
        const warning = page.locator(".role-tab-header .role-warning");
        await expect(warning).toBeVisible();
        await expect(gateLine).toBeHidden();
        await warning.click();
        await expect(gateLine).toBeVisible();
        await page.locator(".role-details > .more-menu-toggle").click();
      }
      await expect(gateLine).toHaveCount(1);
      await expect(notice.locator("p")).toHaveText(text.tab);
      await expect(notice.locator("li")).toHaveText([text.spare]);
      await notice.scrollIntoViewIfNeeded();
      await frame(page, info, "549-limit");

      // The limit has reset, its line has gone, and the reason stands here.
      await publishTerminal(page, tab({ ...gates.limit, resets_at: reset }));
      await expect(gateLine).toHaveCount(0);
      await expect(notice.locator("p")).toHaveText(text.limit.tab + text.tab);
      await expect(notice.locator("li")).toHaveText([text.spare]);

      // A limit that the session met by itself has another line above.
      const stop = tab(gates.limit);
      const { gate_stop: _, ...agent } = stop.agent!;
      await publishTerminal(page, {
        ...stop,
        state: "running",
        exit: null,
        agent: {
          ...agent,
          state: "at_limit",
          limit: {
            kind: "usage_limit",
            resets_at: gates.limit.resets_at,
            source: "forwarder",
          },
        },
        account_move_blocked: {
          ...stop.account_move_blocked!,
          evidence: {
            signal: "claude_usage_limit_line",
            detail: "Limit reached",
            reading: null,
          },
        },
      });
      await expect(page.locator(".role-tab-limit p")).toHaveText(text.own);
      // The badge names the limit, and the facts do not say it again.
      const header = page.locator(".role-tab-header");
      if (width === 390) {
        const visibleState = header.locator(".role-tab-state:visible");
        await expect(visibleState).toHaveCount(1);
        await expect(visibleState).toHaveAttribute("data-state", "at_limit");
        await expect(
          header.locator(".role-details .more-menu-list"),
        ).toHaveAttribute("hidden", "");
      } else {
        await expect(
          header.locator('.role-tab-state[data-state="at_limit"]'),
        ).toBeVisible();
      }
      await expect(header.locator(".role-tab-facts dd").first()).toBeVisible();
      await expect(
        header.locator(".role-tab-facts dd", {
          hasText: /^(Достигнут|Reached)$/,
        }),
      ).toHaveCount(0);
      await expect(notice.locator("p")).toHaveText(text.tab);
      await expect(notice.locator("li")).toHaveText([text.spare]);
      await notice.scrollIntoViewIfNeeded();
      await frame(page, info, "549-own-limit");
    });

    // ADE-1020: nobody learned the limits of that account within an hour after its reserve.
    test(`its tab says that the limits are unknown and who starts it, ${at}`, async ({
      page,
    }, info) => {
      const text = labels[language];
      const since = new Date(today.now.getTime() - 60 * 60_000).toISOString();
      const unread = {
        reason: "reading_unknown",
        unread_since: since,
      } as const;
      await page.setViewportSize({ width, height: width === 390 ? 844 : 950 });
      await open(
        page,
        language,
        waitingTab(language, gates.limit, { ...unread, until: today.next }),
      );
      await page.goto(
        `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
      );
      const notice = page.locator("div.role-tab-notice");
      await expect(notice.locator("p")).toHaveText(text.noneFree);
      await expect(notice.locator("li")).toHaveText([text.unread]);

      await publishTerminal(page, waitingTab(language, gates.limit, unread));
      await expect(notice.locator("p")).toHaveText(unknown[language]);
      await expect(notice.locator("li")).toHaveCount(0);
      await notice.scrollIntoViewIfNeeded();
      await expectShown(notice.locator("p"), unknown[language]);
      await frame(page, info, "1020-unknown");
    });
  }
});
