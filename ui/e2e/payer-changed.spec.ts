// ADE-1066: another payer came during an agent's work. The list of what waits says it once, and the
// row opens the agent's tab, where the person decides.
import { expect, test } from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import {
  addControlCore,
  agentTerminal,
  ago,
  publishTerminal,
  singleId,
  teamId,
  terminals,
  workerTerminal,
} from "./support/control-core";
import { en } from "../src/i18n/en";
import { ru } from "../src/i18n/ru";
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
const silence = {
  ru: {
    tab: "Claude Code не отвечает, кто вошёл в аккаунт. adehq спросит снова. Письма и события для агента ждут.",
    many: "Агенты ждут: 2",
    card: "неизвестно, кто вошёл в аккаунт",
    subscription: /не по подписке/,
  },
  en: {
    tab: "Claude Code does not say who is signed in. adehq will ask again. Letters and events for the agent are waiting.",
    many: "Agents waiting: 2",
    card: "not known who is signed in",
    subscription: /not be on the subscription/,
  },
} as const;

for (const width of [390, 1200] as const)
  for (const language of ["ru", "en"] as const) {
    const text = silence[language];
    const copy = language === "ru" ? ru : en;
    test(
      `a silent client has one row for its account beside the row of a limit, ${width} ${language}`,
      {
        tag: "@chromium",
        annotation: {
          type: "why-languages",
          description: "each language has a title and a reason of its own",
        },
      },
      async ({ page }, info) => {
        await page.setViewportSize({ width, height: 844 });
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
          silent(single, 49),
          limited,
        ];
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
        const frame = (kind: string) =>
          shot(page, {
            animations: "disabled",
            path: info.outputPath(`silence-${kind}-${language}-${width}.png`),
          });

        await page.goto(`/?project=${teamId}`);
        const card = page
          .locator(".ov-agent-wait")
          .filter({ hasText: text.tab });
        await expect(
          card.locator(".ov-row-main"),
          "the line of the tab, in the project",
        ).toHaveText(text.tab);
        await frame("project");
        await page.goto(`/?project=${singleId}`);
        await expect(
          page.locator(".ov-agent-waiting .ov-row-main"),
          "the line of the tab, for the single agent",
        ).toHaveText(text.tab);
        if (width === 1200) {
          const line = page.locator(".ov-agent-waiting .ov-row-main");
          const whole = await line.evaluate(
            (shown) => shown.scrollWidth <= shown.clientWidth,
          );
          expect
            .soft(whole, "the single agent's sentence is not cut")
            .toBe(true);
        }
        await frame("single-agent");

        await page.goto("/?section=overview");
        const rows = page.locator("[data-waiting]");
        const row = (id: string) => page.locator(`[data-waiting="${id}"]`);
        const title = (id: string) => row(id).locator(".waiting-title");
        const action = copy.overview.waiting.openTerminal;
        await expect(rows, "one row for each account and reason").toHaveCount(
          2,
        );
        await expect(title(workerTerminal)).toHaveText(text.many);
        await expect(row(workerTerminal).locator(".waiting-where")).toHaveText(
          `${copy.waiting.payerSilent("Claude Code", "Claude, основной")} · ${action}`,
        );
        await expect(title(limitTerminal)).toHaveText(
          "Проверка, Платёжный шлюз",
        );
        await expect(row(limitTerminal).locator(".waiting-where")).toHaveText(
          `${copy.waiting.undatedLimit.advice("Claude Code")} · ${action}`,
        );
        await expect(
          page.locator(".project-now-why").filter({ hasText: text.card }),
          "the short word of both projects",
        ).toHaveCount(2);
        await expect(page.locator("body")).not.toContainText(text.subscription);
        if (width === 390) {
          const wide = (id: string) =>
            row(id)
              .locator(".waiting-where")
              .evaluate((shown) => shown.getBoundingClientRect().width);
          expect(
            await wide(limitTerminal),
            "the words of the limit are as wide as those of the silence",
          ).toBe(await wide(workerTerminal));
        }
        await frame("group");

        await publishTerminal(page, worker);
        await expect(title(agentTerminal)).toHaveText("Агент, Сайт");
        await expect(rows).toHaveCount(2);
        await frame("one");

        await publishTerminal(page, single);
        await expect(rows, "the row goes with the answer").toHaveCount(1);
        await expect(title(limitTerminal)).toHaveText(
          "Проверка, Платёжный шлюз",
        );
      },
    );
  }
