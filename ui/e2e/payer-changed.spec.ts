// ADE-1066: another payer came during an agent's work. The list of what waits says it once, and the
// row opens the agent's tab, where the person decides.
import { expect, test } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  accounts,
  addControlCore,
  agentTerminal,
  ago,
  leadRole,
  publishTerminal,
  singleId,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { shot } from "./support/core-build";
import { nothingWaits } from "./support/waiting-core";

const words = {
  ru: {
    title: /: работа может идти не по подписке, решите, продолжать ли$/,
    why: "В настройках указан ключ API, работа может оплачиваться по нему, а не по подписке. Письма и события для агента ждут.",
    said: /В настройках указан ключ API/g,
  },
  en: {
    title: /: work may not be on the subscription, decide whether to go on$/,
    why: "The settings name an API key: work may be billed to it, not to the subscription. Letters and events for the agent are waiting.",
    said: /The settings name an API key/g,
  },
} as const;

for (const language of ["ru", "en"] as const) {
  const text = words[language];
  test(
    `the list says once that another payer came, and opens the tab, ${language}`,
    {
      tag: "@chromium",
      annotation: {
        type: "why-languages",
        description: "each language has a title and a reason of its own",
      },
    },
    async ({ page }, info) => {
      await page.setViewportSize({ width: 390, height: 844 });
      const change = {
        id: "payer:1:1",
        since: ago(12),
        paid_elsewhere: { kind: "key", path: "/home/me/.claude/settings.json" },
      } as const;
      const source = terminals.find(({ id }) => id === workerTerminal)!;
      const tab: Common_Terminal = {
        ...source,
        agent: {
          ...source.agent!,
          state: "waiting_input",
          session: { ...source.agent!.session, verification: "verified" },
        },
        unread_mail: true,
        unread_mail_count: 2,
        letters_held: change,
        waits: { ...change, reason: "payer_changed" },
      };
      const setup = nothingWaits();
      setup.waiting.terminals = [tab];
      await page.addInitScript(
        (chosen) => localStorage.setItem("ade.ui.language.v1", chosen),
        language,
      );
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        ...setup,
        unreadWait: "unread_wait_routing",
        lettersHeld: true,
      });

      await page.goto(`/?project=${teamId}`);
      const own = page.locator(".ov-agent-wait");
      await expect(own).toContainText(text.why);
      expect(
        (await own.innerText()).match(text.said),
        "why, in the project",
      ).toHaveLength(1);

      await page.goto("/?section=overview");
      const row = page.locator(`[data-waiting="${workerTerminal}"]`);
      await expect(row, "rows of the agent").toHaveCount(1);
      await expect(row.locator(".waiting-title")).toHaveText(text.title);
      await expect(row.locator(".waiting-where")).toContainText(text.why);
      expect(
        (await row.innerText()).match(text.said),
        "why, in the list",
      ).toHaveLength(1);
      for (const width of [390, 1200]) {
        await page.setViewportSize({ width, height: 844 });
        await expect(row.locator(".waiting-title")).toBeVisible();
        await shot(page, {
          // What the wider window shows anew fades in.
          animations: "disabled",
          path: info.outputPath(`payer-changed-${language}-${width}.png`),
        });
      }
      await row.getByRole("button").click();
      await expect(page.locator("[data-letters-held] p")).toHaveText(text.why);
    },
  );
}

const limitTerminal = "01a254bc-f780-7002-8002-5eed000000e1";
const secondWorkerTerminal = "01a254bc-f780-7002-8002-5eed000000e3";
const accountLabel = "Claude Main";

const silence = {
  ru: {
    tab: "Claude Code не отвечает, кто вошёл в аккаунт. adehq спросит снова. Письма и события для агента ждут.",
    row: `Claude Code полчаса не отвечает, кто вошёл в «${accountLabel}». Письма ждут, adehq спросит ещё. Можно продолжить и без ответа, во вкладке агента.`,
    limitAdvice:
      "Лимит Claude Code исчерпан, время сброса неизвестно. Письма ждут, adehq проверяет сам. Можно продолжить и раньше, во вкладке агента.",
    openTerminal: "Открыть терминал",
    two: "Агенты ждут: 2",
    three: "Агенты ждут: 3",
    card: "неизвестно, кто вошёл в аккаунт",
    subscription: /не по подписке/,
    signedOutNobody:
      "В аккаунт Claude Code никто не вошёл. Письма и события для агента ждут, пока вы не войдёте.",
  },
  en: {
    tab: "Claude Code does not say who is signed in. adehq will ask again. Letters and events for the agent are waiting.",
    row: `Claude Code has not said for half an hour who is signed in to “${accountLabel}”. Letters are waiting, and adehq will ask again. You can also go on without an answer, in the agent's tab.`,
    limitAdvice:
      "The Claude Code limit is used up and its reset time is unknown. Letters are waiting, and adehq keeps checking. You can also go on earlier, in the agent's tab.",
    openTerminal: "Open terminal",
    two: "Agents waiting: 2",
    three: "Agents waiting: 3",
    card: "not known who is signed in",
    subscription: /not be on the subscription/,
    signedOutNobody:
      "Nobody is signed in to the Claude Code account. Letters and events for the agent wait until you sign in.",
  },
} as const;

for (const width of [390, 1440] as const)
  for (const language of ["ru", "en"] as const) {
    const text = silence[language];
    test(
      `a silent client has one row for its account beside the row of a limit, ${width} ${language}`,
      {
        tag: "@webkit",
        annotation: [
          {
            type: "why-widths",
            description:
              "390 checks full-width narrow rows and phone frames; 1440 checks desktop layout, single-agent line fit and PM frames",
          },
          {
            type: "why-languages",
            description:
              "each language has its own grouped title, silence text and project card wording",
          },
        ],
      },
      async ({ page }, info) => {
        await page.setViewportSize({
          width,
          height: width === 390 ? 844 : 900,
        });
        const [worker, single] = [workerTerminal, agentTerminal].map((id) => {
          const source = terminals.find((terminal) => terminal.id === id)!;
          return {
            ...source,
            agent: {
              ...source.agent!,
              state: "waiting_input",
              session: { ...source.agent!.session, verification: "verified" },
            },
          } satisfies Common_Terminal;
        }) as [Common_Terminal, Common_Terminal];
        const secondWorker: Common_Terminal = {
          ...worker,
          id: secondWorkerTerminal,
          title: "Лид",
          title_user: "Лид",
          agent: { ...worker.agent!, role_id: leadRole },
        };
        const silent = (tab: Common_Terminal, minutes: number) => {
          const line = { id: "payer_unanswered:1:7", since: ago(minutes) };
          return {
            ...tab,
            letters_held: line,
            waits: { ...line, reason: "payer_changed" },
          } satisfies Common_Terminal;
        };
        const limited: Common_Terminal = {
          ...worker,
          id: limitTerminal,
          title: "Проверка",
          title_user: "Проверка",
          agent: {
            ...worker.agent!,
            role_id: "01a254bc-f780-7003-8003-5eed000000e2",
            state: "at_limit",
            state_since: ago(40),
          },
          waits: {
            id: "limit_undated:1:1000",
            reason: "limit",
            since: ago(40),
          },
        };
        const setup = nothingWaits();
        setup.waiting.terminals = [
          silent(worker, 50),
          silent(secondWorker, 48),
          silent(single, 49),
          limited,
        ];
        await page.addInitScript(
          (chosen) => localStorage.setItem("ade.ui.language.v1", chosen),
          language,
        );
        await addControlCore(page, {
          available: true,
          accounts: accounts.map((account, index) =>
            index === 0 ? { ...account, label: accountLabel } : account,
          ),
          sessions: [],
          consents: [],
          ...setup,
          unreadWait: "unread_wait_routing",
          lettersHeld: true,
        });
        const frame = (kind: string) =>
          shot(page, {
            animations: "disabled",
            path: info.outputPath(`silence-${kind}-${language}-${width}.png`),
          });

        await page.goto(`/?project=${teamId}&tab=overview`);
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        const projectCard = page.locator("section.ov-waiting:visible");
        const projectRows = projectCard.locator(".ov-agent-wait");
        await expect(
          projectRows,
          "one grouped silence row beside the undated limit row in the project card",
        ).toHaveCount(2);
        await expect(projectCard.locator(".ov-head .count")).toHaveText("2");
        const silenceCard = projectRows.filter({ hasText: text.two });
        await expect(silenceCard).toHaveAttribute("data-account-wait", "");
        await expect(silenceCard.locator(".ov-row-main strong")).toHaveText(
          text.two,
        );
        await expect(silenceCard.locator(".ov-row-main span")).toHaveText(
          text.row,
        );
        await expect(page.locator("body")).not.toContainText(text.subscription);
        await frame("project");

        await page.goto(`/?project=${singleId}`);
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        const singleLine = page.locator(".ov-agent-waiting .ov-row-main");
        await expect(
          singleLine,
          "the line of the tab, for the single agent",
        ).toHaveText(text.tab);
        if (width === 1440) {
          const whole = await singleLine.evaluate(async (shown) => {
            await document.fonts.ready;
            return shown.scrollWidth <= shown.clientWidth;
          });
          expect
            .soft(whole, "the single agent's sentence is not cut")
            .toBe(true);
        }
        await expect(page.locator("body")).not.toContainText(text.subscription);
        await frame("single-agent");

        await page.goto("/?section=overview");
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        const rows = page.locator("[data-waiting]");
        const row = (id: string) => page.locator(`[data-waiting="${id}"]`);
        const title = (id: string) => row(id).locator(".waiting-title");
        await expect(rows, "one row for each account and reason").toHaveCount(
          2,
        );
        await expect(title(workerTerminal)).toHaveText(text.three);
        await expect(row(workerTerminal).locator(".waiting-where")).toHaveText(
          `${text.row} · ${text.openTerminal}`,
        );
        await expect(title(limitTerminal)).toHaveText(
          "Проверка, Платёжный шлюз",
        );
        await expect(row(limitTerminal).locator(".waiting-where")).toHaveText(
          `${text.limitAdvice} · ${text.openTerminal}`,
        );
        await expect(
          page.locator(".project-now-why").filter({ hasText: text.card }),
          "the short word of both projects",
        ).toHaveCount(2);
        await expect(page.locator("body")).not.toContainText(text.subscription);
        if (width === 390) {
          for (const [id, label] of [
            [workerTerminal, "the silence row"],
            [limitTerminal, "the undated limit row"],
          ] as const) {
            await expect(row(id), `${label} is full width`).toHaveAttribute(
              "data-wide",
              "",
            );
            const [whereRight, chevronRight] = await row(id).evaluate(
              (item) => {
                const where = item
                  .querySelector(".waiting-where")!
                  .getBoundingClientRect();
                const chevron = item
                  .querySelector(".chevron")!
                  .getBoundingClientRect();
                return [where.right, chevron.right] as const;
              },
            );
            expect(
              whereRight,
              `${label} spans across the timestamp column at 390`,
            ).toBeGreaterThanOrEqual(chevronRight - 2);
          }
          const wide = (id: string) =>
            row(id)
              .locator(".waiting-where")
              .evaluate((shown) => shown.getBoundingClientRect().width);
          expect(
            await wide(limitTerminal),
            "the words of the limit are as wide as those of the silence",
          ).toBeCloseTo(await wide(workerTerminal), 0);
        }
        await frame("group");

        await publishTerminal(page, worker);
        await expect(title(agentTerminal)).toHaveText(text.two);
        await frame("two");
        await publishTerminal(page, secondWorker);
        await expect(title(agentTerminal)).toHaveText("Агент, Сайт");
        await expect(rows).toHaveCount(2);
        await frame("one");

        await publishTerminal(page, single);
        await expect(rows, "the row goes with the answer").toHaveCount(1);
        await expect(title(limitTerminal)).toHaveText(
          "Проверка, Платёжный шлюз",
        );

        const knownChange = {
          id: "payer:1:1",
          since: ago(12),
          paid_elsewhere: {
            kind: "key",
            path: "/home/me/.claude/settings.json",
          },
        } as const;
        const knownPayer: Common_Terminal = {
          ...worker,
          letters_held: knownChange,
          waits: { ...knownChange, reason: "payer_changed" },
        };
        const signedOutLine = {
          id: "payer_unanswered:1:7:nobody",
          since: ago(50),
          signed_out: "nobody" as const,
        };
        const signedOutTab: Common_Terminal = {
          ...worker,
          letters_held: signedOutLine,
          waits: {
            id: signedOutLine.id,
            since: signedOutLine.since,
            reason: "payer_changed",
          },
        };
        const clearedLimit: Common_Terminal = {
          ...limited,
          agent: { ...limited.agent!, state: "waiting_input" },
          waits: undefined,
        };

        await publishTerminal(page, knownPayer);
        await expect(rows).toHaveCount(2);
        await expect(row(workerTerminal).locator(".waiting-title")).toHaveText(
          words[language].title,
        );
        await expect(
          row(workerTerminal).locator(".waiting-where"),
        ).toContainText(words[language].why);
        await expect(title(limitTerminal)).toHaveText(
          "Проверка, Платёжный шлюз",
        );
        if (width === 390) {
          await expect(row(workerTerminal)).toHaveAttribute("data-wide", "");
          await expect(row(limitTerminal)).toHaveAttribute("data-wide", "");
        }
        await frame("known-payer-limit-overview");

        await publishTerminal(page, clearedLimit);
        await publishTerminal(page, signedOutTab);
        await expect(rows).toHaveCount(1);
        await expect(
          row(workerTerminal).locator(".waiting-where"),
        ).toContainText(text.signedOutNobody);
        if (width === 390)
          await expect(row(workerTerminal)).toHaveAttribute("data-wide", "");
        await frame("signed-out-overview");

        await page.goto(`/?project=${teamId}&tab=overview`);
        await expect(page.locator("[data-ui-ready]")).toBeVisible();
        await publishTerminal(page, secondWorker);
        await publishTerminal(page, single);
        await publishTerminal(page, knownPayer);
        await expect(projectRows).toHaveCount(2);
        await expect(projectCard).toContainText(words[language].why);
        await expect(projectCard).toContainText(text.limitAdvice);
        await frame("known-payer-limit-project");

        await publishTerminal(page, clearedLimit);
        await publishTerminal(page, signedOutTab);
        await expect(projectRows).toHaveCount(1);
        await expect(projectCard.locator("[data-account-wait]")).toHaveCount(0);
        await expect(projectCard).toContainText(text.signedOutNobody);
        await frame("signed-out-project");
      },
    );
  }

test(
  "a signed-out account is never grouped or called silent in Overview or project card",
  { tag: "@webkit" },
  async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const source = terminals.find(({ id }) => id === workerTerminal)!;
    const base: Common_Terminal = {
      ...source,
      agent: {
        ...source.agent!,
        state: "waiting_input",
        session: { ...source.agent!.session, verification: "verified" },
      },
    };
    const nobodyLine = {
      id: "payer_unanswered:1:7:nobody",
      since: ago(50),
      signed_out: "nobody" as const,
    };
    const expiredLine = {
      id: "payer_unanswered:1:8:expired",
      since: ago(48),
      signed_out: "expired" as const,
    };
    const first: Common_Terminal = {
      ...base,
      letters_held: nobodyLine,
      waits: {
        id: nobodyLine.id,
        since: nobodyLine.since,
        reason: "payer_changed",
      },
    };
    const second: Common_Terminal = {
      ...base,
      id: secondWorkerTerminal,
      title: "Лид",
      title_user: "Лид",
      agent: { ...base.agent!, role_id: leadRole },
      letters_held: expiredLine,
      waits: {
        id: expiredLine.id,
        since: expiredLine.since,
        reason: "payer_changed",
      },
    };
    const setup = nothingWaits();
    setup.waiting.terminals = [first, second];
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    await addControlCore(page, {
      available: true,
      sessions: [],
      consents: [],
      ...setup,
      unreadWait: "unread_wait_routing",
      lettersHeld: true,
    });

    await page.goto(`/?project=${teamId}&tab=overview`);
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    const projectRows = page.locator(
      "section.ov-waiting:visible .ov-agent-wait",
    );
    await expect(projectRows, "signed-out tabs are not grouped").toHaveCount(2);
    await expect(
      page.locator("section.ov-waiting:visible [data-account-wait]"),
    ).toHaveCount(0);
    await expect(page.locator("body")).not.toContainText("Agents waiting: 2");
    await expect(page.locator("body")).not.toContainText(
      "has not said for half an hour",
    );
    await expect(page.locator("body")).toContainText(
      "Nobody is signed in to the Claude Code account.",
    );
    await expect(page.locator("body")).toContainText(
      "The sign-in to the Claude Code account has expired.",
    );

    await page.goto("/?section=overview");
    await expect(page.locator("[data-ui-ready]")).toBeVisible();
    const rows = page.locator("[data-waiting]");
    await expect(rows, "signed-out tabs keep separate rows").toHaveCount(2);
    await expect(page.locator("body")).not.toContainText("Agents waiting: 2");
    await expect(page.locator("body")).not.toContainText(
      "has not said for half an hour",
    );
    await expect(page.locator("body")).not.toContainText(
      "not known who is signed in",
    );
    for (const id of [workerTerminal, secondWorkerTerminal]) {
      const row = page.locator(`[data-waiting="${id}"]`);
      await expect(row, "signed-out row is full width at 390").toHaveAttribute(
        "data-wide",
        "",
      );
      const [whereRight, chevronRight] = await row.evaluate((item) => {
        const where = item
          .querySelector(".waiting-where")!
          .getBoundingClientRect();
        const chevron = item.querySelector(".chevron")!.getBoundingClientRect();
        return [where.right, chevron.right] as const;
      });
      expect(whereRight).toBeGreaterThanOrEqual(chevronRight - 2);
    }
  },
);
