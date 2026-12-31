// ADE-484: the limit has reset and the agent stands (docs/contracts/recovery.md).
// The row in «Обзор» opens the tab, whose header offers a restart with adehq's
// line where the client can take one.
import {
  expect,
  test,
  type Locator,
  type Page,
  type TestInfo,
} from "@playwright/test";
import type { Common_Terminal } from "../src/ipc/wire.generated";
import { expectColumns } from "./support/columns";
import { shot } from "./support/core-build";
import {
  addControlCore,
  agentTerminal,
  ago,
  controlRequests,
  publishTerminal,
  roles,
  singleId,
  teamId,
  terminals,
  unverified,
  workerRole,
  workerTerminal,
} from "./support/control-core";
import { heldEnterProof, repeatEnterOn } from "./support/held-enter";
import { nothingWaits } from "./support/waiting-core";

const labels = {
  ru: {
    row: "Разработчик 2: лимит сброшен, напишите агенту",
    card: "main · Claude Code лимит сброшен, нужно сообщение",
    single: "Лимит сброшен, напишите агенту",
    line: "Лимит аккаунта «Claude, основной» сброшен, но агент ещё не продолжил. Напишите ему или нажмите «Перезапустить и продолжить».",
    write:
      "Лимит аккаунта «Claude, основной» сброшен, но агент ещё не продолжил. Напишите ему.",
    button: "Перезапустить и продолжить",
    price:
      "Сессия останется той же. Неотправленный черновик, сообщения в очереди и фоновые команды агента пропадут.",
    yes: "Да, перезапустить и продолжить",
    meanwhile:
      "Пока вопрос был открыт, агента перезапустили. Ничего не отправлено.",
    over: "Агент уже не ждёт, перезапуск не нужен.",
    state: "Лимит сброшен",
    used: "Лимит исчерпан",
    openTab: "Открыть вкладку",
    unconfirmed: "Запуск не подтверждён",
  },
  en: {
    row: "Разработчик 2: limit reset, write to the agent",
    card: "main · Claude Code limit reset, needs a message",
    single: "Limit reset, write to the agent",
    line: "The limit of account “Claude, основной” has reset, but the agent has not gone on yet. Write to it or press “Restart and go on”.",
    write:
      "The limit of account “Claude, основной” has reset, but the agent has not gone on yet. Write to it.",
    button: "Restart and go on",
    price:
      "The session stays the same. An unsent draft, queued messages and the agent's background commands will be lost.",
    yes: "Yes, restart and go on",
    meanwhile:
      "The agent was restarted while the question was open. Nothing was sent.",
    over: "The agent is no longer waiting, no restart is needed.",
    openTab: "Open the tab",
  },
};

const waitId = "limit_reset:1:1796720400000";

type Launch = NonNullable<
  NonNullable<(typeof roles)[number]["control"]>["launch"]
>;

/** The roles, each started one with this launch. */
const launchedAs = (launch: Launch, client = roles[0]!.client): typeof roles =>
  roles.map((role) =>
    role.control?.launch
      ? {
          ...role,
          client,
          control: {
            ...role.control,
            launch,
            started_by: { kind: "owner" as const },
          },
        }
      : role,
  );

/** The report of the turn that ended at the limit confirms the start. */
const confirmed = launchedAs({
  generation: 1,
  state: "brief_running",
  evidence: "StopFailure",
  spawned_at: ago(100),
  at: ago(90),
});

/** The tab of `id`, which stands after its limit has reset. */
function stands(
  id = workerTerminal,
  own: Partial<NonNullable<Common_Terminal["agent"]>> = {},
  resumable = true,
): Common_Terminal {
  const source = terminals.find((item) => item.id === id)!;
  return {
    ...source,
    waits: { id: waitId, reason: "limit_reset", since: ago(90) },
    agent: {
      ...source.agent!,
      state: "at_limit",
      state_since: ago(90),
      session: {
        ...source.agent!.session,
        verification: "verified",
        resumable,
      },
      ...own,
    },
  };
}

test(
  "ADE-1010 Restart and go on requires a new Enter",
  heldEnterProof,
  async ({ page }) => {
    const terminal = { ...stands(), state: "exited" } as const;
    await addControlCore(page, {
      available: true,
      approvals: [],
      sessions: [],
      consents: [],
      terminals: [terminal],
      launches: ["started"],
      roles: confirmed,
    });
    await page.addInitScript(() =>
      localStorage.setItem("ade.ui.language.v1", "en"),
    );
    await page.goto(
      `/?project=${terminal.project_id}&tab=terminals&terminal=${terminal.id}`,
    );
    const press = page
      .locator(".role-tab-limit")
      .getByRole("button", { name: labels.en.button, exact: true });
    const restarts = async () =>
      (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");
    await repeatEnterOn(page, press);
    expect(await restarts(), "a repeated Enter sent Restart and go on").toEqual(
      [],
    );
    await press.press("Enter");
    await expect.poll(restarts).toMatchObject([{ args: { go_on: waitId } }]);
  },
);

/** How far the button's border stands out from what is around it: 1 is not at all. */
function borderContrast(button: Locator): Promise<number> {
  return button.evaluate((element) => {
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 1;
    const context = canvas.getContext("2d", { willReadFrequently: true })!;
    const luminance = () => {
      const [r, g, b] = [...context.getImageData(0, 0, 1, 1).data].map(
        (channel) => {
          const part = channel / 255;
          return part <= 0.04045
            ? part / 12.92
            : ((part + 0.055) / 1.055) ** 2.4;
        },
      );
      return 0.2126 * r! + 0.7152 * g! + 0.0722 * b!;
    };
    const paint = (color: string) => {
      context.fillStyle = color;
      context.fillRect(0, 0, 1, 1);
    };
    const behind: Element[] = [];
    for (let at = element.parentElement; at; at = at.parentElement)
      behind.unshift(at);
    for (const one of behind) paint(getComputedStyle(one).backgroundColor);
    const around = luminance();
    paint(getComputedStyle(element).borderTopColor);
    const border = luminance();
    return (
      (Math.max(around, border) + 0.05) / (Math.min(around, border) + 0.05)
    );
  });
}

for (const width of [390, 1024, 1200, 1440] as const)
  for (const language of ["ru", "en"] as const) {
    const text = labels[language];
    const at = `${language}-${String(width)}`;

    const open = async (
      page: Page,
      url: string,
      tabs: Common_Terminal[],
      launches: ("started" | "wait_over")[] = [],
      own: { roles?: typeof roles } = {},
    ) => {
      await page.setViewportSize({ width, height: width === 390 ? 844 : 900 });
      const setup = nothingWaits();
      setup.waiting.terminals = tabs;
      await addControlCore(page, {
        available: true,
        sessions: [],
        consents: [],
        launches,
        roles: confirmed,
        ...own,
        ...setup,
      });
      await page.addInitScript(
        (value) => localStorage.setItem("ade.ui.language.v1", value),
        language,
      );
      await page.goto(url);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
    };
    const frame = async (page: Page, info: TestInfo, name: string) => {
      await page.evaluate(() => document.fonts.ready.then(() => undefined));
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
      await expectColumns(page);
      await shot(page, {
        path: info.outputPath(`ade-484-${name}-${at}.png`),
        animations: "disabled",
        fullPage: true,
      });
    };
    const header = (page: Page) => page.locator(".role-tab-header");
    const offer = (page: Page) => header(page).locator(".role-tab-limit");
    /** From the row in «Обзор» to the tab, as the person goes. */
    const openTab = async (page: Page) => {
      await page
        .locator(`[data-waiting="${workerTerminal}"]`)
        .getByRole("button")
        .click();
      await expect(
        page.locator('.terminal-tab[aria-selected="true"]'),
      ).toHaveAttribute("data-terminal", workerTerminal);
    };
    const restarts = async (page: Page) =>
      (await controlRequests(page)).filter(({ op }) => op === "agent.relaunch");

    test(`a reset limit waits in every list, ${at}`, async ({ page }, info) => {
      await open(page, "/?section=overview", [stands()]);
      await expect(
        page.locator(`[data-waiting="${workerTerminal}"] .waiting-title`),
      ).toHaveText(text.row);
      await frame(page, info, "overview");

      await open(page, "/", [stands()]);
      await expect(
        page.locator(
          `.project-item[data-project-id="${teamId}"] .project-item-line`,
        ),
      ).toHaveText(text.card);
      await frame(page, info, "projects");

      await open(page, `/?project=${singleId}`, [stands(agentTerminal)]);
      await expect(
        page.locator(".project-panel-overview .ov-agent-waiting .ov-row-main"),
      ).toHaveText(text.single);
      await frame(page, info, "single");
    });

    if (width === 390 || width === 1440)
      test(
        `ADE-1211 the limit ended with an unconfirmed payer, ${at}`,
        { tag: "@webkit" },
        async ({ page }, info) => {
          const ru = language === "ru";
          const reason = ru
            ? "Не удалось подтвердить, что работа спишется с подписки. adehq сам агента не запускает. Запустите его сами."
            : "Could not confirm that this work is paid by the subscription. adehq does not start the agent itself. Start it yourself.";
          for (const room of [false, true]) {
            const status = ru
              ? room
                ? "лимит снова свободен"
                : "лимит сброшен"
              : room
                ? "limit has room again"
                : "limit reset";
            const label = ru
              ? room
                ? "Лимит снова свободен, запустите агента"
                : "Лимит сброшен, запустите агента"
              : room
                ? "The limit has room again, start the agent"
                : "Limit reset, start the agent";
            const account = ru
              ? `Лимит аккаунта «Claude, основной» ${room ? "снова свободен" : "сброшен"}.`
              : `The limit of account “Claude, основной” ${room ? "has room again" : "has reset"}.`;
            const waits = {
              ...stands().waits!,
              obstacle: "metered" as const,
              paid_elsewhere: { kind: "way" } as const,
              ...(room && { by_room: true as const }),
            };
            const tab = { ...stands(), waits };
            const name = room ? "room" : "reset";
            await open(page, "/?section=overview", [tab]);
            const row = page.locator(`[data-waiting="${workerTerminal}"]`);
            await expect(row.locator(".waiting-title")).toHaveText(
              `Разработчик 2: ${status}`,
            );
            await expect(row).toContainText(reason);
            await expect(
              page
                .locator(".project-now-why")
                .filter({
                  hasText: `${status}, ${ru ? "ждёт вас" : "waiting for you"}`,
                }),
            ).toBeVisible();
            await frame(page, info, `payer-${name}-overview`);
            await openTab(page);
            await expect(offer(page).locator("p")).toHaveText(
              `${account} ${reason}`,
            );
            await expect(
              offer(page).getByRole("button", { name: text.button }),
            ).toBeVisible();
            await frame(page, info, `payer-${name}-tab`);
            await open(page, `/?project=${singleId}`, [
              { ...stands(agentTerminal), waits },
            ]);
            await expect(
              page.locator(
                ".project-panel-overview .ov-agent-waiting .ov-row-main",
              ),
            ).toHaveText(label);
            await frame(page, info, `payer-${name}-single`);
          }
        },
      );

    // What neither a width nor a language changes runs once.
    if (language === "ru" && width === 390)
      test(
        `every place names the role's state the same, ${at}`,
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          // The worker is the project's PM here, so its overview has the PM card.
          const own = {
            roles: confirmed.map((role) =>
              role.id === workerRole
                ? { ...role, control: { ...role.control!, set: "pm" as const } }
                : role,
            ),
          };
          for (const [url, place] of [
            [
              `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
              ".project-panel-terminals .role-tab-state",
            ],
            [
              `/?project=${teamId}&tab=agents`,
              ".project-body .agent-row-state",
            ],
            [`/?project=${teamId}`, ".project-panel-overview .ov-pm-state"],
            ["/?section=agents", ".global-roster .agent-row-state"],
          ] as const) {
            await open(page, url, [stands()], [], own);
            const state = page.locator(place).filter({ visible: true }).first();
            await expect(state).toContainText(labels.ru.state);
            await expect(state).not.toContainText(labels.ru.used);
          }
          await open(page, `/?project=${singleId}`, [stands(agentTerminal)]);
          await expect(
            page.locator(".project-panel-overview .role-tab-state"),
          ).toHaveText(labels.ru.state);
        },
      );

    /** The two places that say a launch is not confirmed, with the role's state. */
    const saying = [
      [
        `/?project=${teamId}&tab=terminals&terminal=${workerTerminal}`,
        ".project-panel-terminals .role-tab-state",
      ],
      [
        `/?project=${teamId}&tab=agents`,
        `.project-body [data-role-key="${roles.find(({ id }) => id === workerRole)!.key}"] .agent-row-state`,
      ],
    ] as const;
    const notice = (page: Page) =>
      page.locator('[data-launch="unverified"]').filter({ visible: true });

    if (language === "ru" && width === 390)
      test(
        `an agent at its limit has started, ${at}`,
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          // The Claude Code launch reached the report deadline before it showed a limit.
          const own = { roles: launchedAs(unverified) };
          const reset = stands();
          const { waits: _, ...limited } = reset;
          const works = {
            ...limited,
            agent: { ...limited.agent!, state: "running" as const },
          };
          for (const [url, place] of saying) {
            await open(page, url, [works], [], own);
            const state = page.locator(place).filter({ visible: true }).first();
            await expect(notice(page)).toHaveCount(1);
            await publishTerminal(page, limited);
            await expect(state).toContainText(labels.ru.used);
            await expect(notice(page)).toHaveCount(0);
            await publishTerminal(page, reset);
            await expect(state).toContainText(labels.ru.state);
            await expect(notice(page)).toHaveCount(0);
          }
        },
      );

    if (language === "ru" && width === 390)
      test(
        `without a limit the launch is still not confirmed, ${at}`,
        { tag: "@nightly-webkit" },
        async ({ page }) => {
          const silent = terminals.find((item) => item.id === workerTerminal)!;
          const own = { roles: launchedAs(unverified) };
          for (const [url] of saying) {
            await open(page, url, [silent], [], own);
            await expect(notice(page)).toHaveCount(1);
            await expect(notice(page)).toContainText(labels.ru.unconfirmed);
          }
        },
      );

    test(`the restart is a button without the pointer on it, ${at}`, async ({
      page,
    }) => {
      const silent = terminals.find((item) => item.id === workerTerminal)!;
      await open(page, saying[1][0], [silent], [], {
        roles: launchedAs(unverified),
      });
      // The launch notice can open the terminal from the roster.
      const other = await borderContrast(
        notice(page).getByRole("button", { name: text.openTab }),
      );
      await page.goto(saying[0][0]);
      await expect(page.locator("[data-ui-ready]")).toBeVisible();
      await publishTerminal(page, stands());
      const button = offer(page).getByRole("button", { name: text.button });
      expect(await borderContrast(button)).toBeGreaterThanOrEqual(other);
    });

    test(`the header restarts the session once, ${at}`, async ({
      page,
    }, info) => {
      await open(page, "/?section=overview", [stands()], ["started"]);
      await openTab(page);
      await expect(offer(page).locator("p")).toHaveText(text.line);
      const button = offer(page).getByRole("button", { name: text.button });
      // The words of the button stay whole.
      expect(
        await button.evaluate((one) => one.scrollWidth <= one.clientWidth),
      ).toBe(true);
      await frame(page, info, "offer");
      await button.click();
      const question = header(page).locator(".core-confirm");
      await expect(question.locator("p")).toHaveText(text.price);
      const yes = question.getByRole("button", { name: text.yes });
      await expect(yes).toBeFocused();
      // Whoever hears the button only hears what is lost.
      await expect(yes).toHaveAccessibleDescription(text.price);
      await frame(page, info, "price");
      expect(await restarts(page)).toHaveLength(0);
      await yes.dblclick();
      await expect(offer(page)).toHaveCount(0);
      expect(await restarts(page)).toEqual([
        {
          op: "agent.relaunch",
          args: {
            role_id: workerRole,
            expect_generation: 1,
            session: "resume",
            go_on: waitId,
          },
        },
      ]);
    });

    test(`a press that came too late changes nothing, ${at}`, async ({
      page,
    }, info) => {
      await open(page, "/?section=overview", [stands()], ["wait_over"]);
      await openTab(page);
      const button = offer(page).getByRole("button", { name: text.button });
      const yes = header(page).getByRole("button", { name: text.yes });
      // Another window restarted the agent while the question was open.
      await button.click();
      await publishTerminal(page, { ...stands(), generation: 2 });
      await yes.click();
      await expect(header(page)).toContainText(text.meanwhile);
      expect(await restarts(page)).toHaveLength(0);
      // The agent went on by itself: the core refuses, and the page says so.
      await button.click();
      await yes.click();
      // The hidden panel of the agents holds the same words.
      const refusal = page
        .locator(".project-panel-terminals")
        .getByRole("alert")
        .filter({ hasText: text.over });
      await expect(refusal).toHaveCount(1);
      await expect(refusal).toBeVisible();
      expect(await restarts(page)).toHaveLength(1);
      // Right under the strip whose button was pressed, and in view at once.
      await expect(refusal).toBeInViewport({ ratio: 1 });
      const strip = (await offer(page).boundingBox())!;
      const below = (await refusal.boundingBox())!.y - (strip.y + strip.height);
      expect(below).toBeGreaterThanOrEqual(0);
      expect(below).toBeLessThanOrEqual(16);
      await frame(page, info, "late");
      // The page hears that the agent works: the strip goes, the answer stays.
      const { waits: _, ...works } = stands(workerTerminal, {
        state: "running",
      });
      await publishTerminal(page, { ...works, generation: 2 });
      await expect(offer(page)).toHaveCount(0);
      await expect(refusal).toBeVisible();
    });

    test(`a refusal over the tabs keeps its lines together, ${at}`, async ({
      page,
    }) => {
      // The fixture's core stops no agent.
      await open(page, "/?section=overview", [stands()]);
      await openTab(page);
      await header(page).locator(".role-tab-lead").getByRole("button").click();
      await header(page).locator(".core-confirm button.danger").click();
      const refusal = page.locator(".project-terminals > .core-error");
      await expect(refusal).toBeVisible();
      const [height, lines] = await refusal.evaluate((element) => {
        const boxes = [...element.children].map((line) =>
          line.getBoundingClientRect(),
        );
        return [
          element.getBoundingClientRect().height,
          boxes.reduce((sum, box) => sum + box.height, 0),
        ];
      });
      // Its own lines and the small gap between them.
      expect(height! - lines!).toBeLessThanOrEqual(8);
    });

    test(`an agent without the button is written to, ${at}`, async ({
      page,
    }, info) => {
      await open(page, "/?section=overview", [
        stands(workerTerminal, { client: "antigravity" }),
      ]);
      await openTab(page);
      await expect(offer(page).locator("p")).toHaveText(text.write);
      await expect(offer(page).getByRole("button")).toHaveCount(0);
      await frame(page, info, "write");
      await publishTerminal(
        page,
        stands(workerTerminal, { notes: ["managed_dialogue"] }),
      );
      // The words are the same as before, so wait for the page to take the tab.
      await expect(
        page.locator(".project-panel-terminals .role-view[data-managed]"),
      ).toHaveCount(1);
      await expect(offer(page).locator("p")).toHaveText(text.write);
      await expect(offer(page).getByRole("button")).toHaveCount(0);
    });

    test(`a session that cannot be resumed is written to, ${at}`, async ({
      page,
    }, info) => {
      await open(page, "/?section=overview", [
        stands(workerTerminal, { client: "codex" }, false),
      ]);
      await openTab(page);
      await expect(offer(page).locator("p")).toHaveText(text.write);
      await expect(offer(page).getByRole("button")).toHaveCount(0);
      await frame(page, info, "not-resumable");
      // The offer comes with the session.
      await publishTerminal(page, stands(workerTerminal, { client: "codex" }));
      await expect(offer(page).locator("p")).toHaveText(text.line);
      await expect(
        offer(page).getByRole("button", { name: text.button }),
      ).toBeVisible();
    });
  }
